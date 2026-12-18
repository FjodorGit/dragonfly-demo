//! The `ingest` job: run every active query since its cursor and store what comes back.

use std::collections::BTreeMap;

use anyhow::{Context, Result};
use chrono::{DateTime, Duration, Utc};
use domain::canonical::canonical;
use domain::lead::{EntryPoint, Query};
use futures::future::join_all;

use crate::sources::entry::EntryPoints;
use crate::store::{CompanyId, FinishedRun, KeyedLead, RunCounts, Store, StoredQuery};

/// Indexes publish late, so each run looks back a little past the cursor; duplicates are cheap.
const OVERLAP: Duration = Duration::hours(1);
const FIRST_LOOKBACK: Duration = Duration::days(30);
/// Every page is a request, and every lead is screened.
const LIMIT: usize = 500;
/// GDELT scans files rather than paging an index: a 4-hour run finds a few hundred articles
/// for a large company, ranked by how often they name it.
const GDELT_LIMIT: usize = 400;
/// Above one response, so that a full Google News search is split by day.
const GOOGLE_NEWS_LIMIT: usize = 1000;

#[derive(Debug, Default, Clone)]
pub struct EntrySummary {
    pub ok: u32,
    pub failed: u32,
    pub found: i64,
    pub new: i64,
    /// Searches that did not return everything, as `phrase: what was missed`.
    pub missed: Vec<String>,
}

pub type Summary = BTreeMap<EntryPoint, EntrySummary>;

pub async fn ingest(
    store: &Store,
    entry: &EntryPoints,
    company: Option<CompanyId>,
) -> Result<Summary> {
    let _lock = store
        .try_lock("ingest")
        .await?
        .context("another ingest is running")?;
    let abandoned = store.close_abandoned_runs().await?;
    if abandoned > 0 {
        tracing::warn!(abandoned, "closed runs left by a crashed ingest");
    }

    let mut groups: BTreeMap<EntryPoint, Vec<StoredQuery>> = BTreeMap::new();
    for q in store.active_queries(company).await? {
        groups.entry(q.entry_point).or_default().push(q);
    }
    let mut names: BTreeMap<CompanyId, Vec<String>> = BTreeMap::new();
    for q in groups.get(&EntryPoint::Feed).into_iter().flatten() {
        if let std::collections::btree_map::Entry::Vacant(e) = names.entry(q.company) {
            e.insert(store.feed_names(q.company).await?);
        }
    }
    let names = &names;

    // Entry points run concurrently; queries within one run in turn, as their pacer requires.
    let runs = groups.into_iter().map(|(entry_point, queries)| async move {
        let mut summary = EntrySummary::default();
        for q in &queries {
            run_query(
                store,
                entry,
                q,
                names.get(&q.company).map_or(&[], Vec::as_slice),
                &mut summary,
            )
            .await?;
        }
        anyhow::Ok((entry_point, summary))
    });
    join_all(runs).await.into_iter().collect()
}

/// Source failures are recorded on the run; only store failures abort.
async fn run_query(
    store: &Store,
    entry: &EntryPoints,
    q: &StoredQuery,
    names: &[String],
    summary: &mut EntrySummary,
) -> Result<()> {
    let started_at = Utc::now();
    let since = since(q.last_success_at, started_at);
    let run_id = store.start_run(q.id, Some(since), started_at).await?;
    let query = Query {
        phrase: q.phrase.clone(),
        since: Some(since),
        limit: match q.entry_point {
            EntryPoint::Gdelt => GDELT_LIMIT,
            EntryPoint::GoogleNews => GOOGLE_NEWS_LIMIT,
            _ => LIMIT,
        },
    };
    let outcome = entry.run_named(q.entry_point, &query, names).await;

    let result = match outcome.result {
        Ok(leads) => Ok(leads
            .into_iter()
            .map(|lead| KeyedLead {
                key: canonical(&lead.url),
                lead,
            })
            .collect()),
        Err(e) => Err(e.to_string()),
    };
    let failed = result.is_err();
    let RunCounts { found, new } = store
        .finish_run(FinishedRun {
            run_id,
            query_id: q.id,
            started_at,
            pages: outcome.pages,
            missed: outcome.missed.clone(),
            result,
        })
        .await?;

    if failed {
        summary.failed += 1;
    } else {
        summary.ok += 1;
    }
    if let Some(missed) = outcome.missed {
        summary.missed.push(format!("{}: {missed}", q.phrase));
    }
    summary.found += i64::from(found);
    summary.new += i64::from(new);
    Ok(())
}

fn since(cursor: Option<DateTime<Utc>>, now: DateTime<Utc>) -> DateTime<Utc> {
    cursor.map_or(now - FIRST_LOOKBACK, |c| c - OVERLAP)
}

/// True when an entry point had runs and none of them succeeded: the alert condition. A feed
/// that fails is the source's problem, not ours.
pub fn broken(summary: &Summary) -> Vec<EntryPoint> {
    summary
        .iter()
        .filter(|(e, s)| **e != EntryPoint::Feed && s.ok == 0 && s.failed > 0)
        .map(|(e, _)| *e)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_run_looks_back_then_overlaps_cursor() {
        let now = Utc::now();
        assert_eq!(since(None, now), now - FIRST_LOOKBACK);
        let cursor = now - Duration::hours(4);
        assert_eq!(since(Some(cursor), now), cursor - OVERLAP);
    }

    #[test]
    fn broken_only_when_every_run_failed() {
        let mut s = Summary::new();
        s.insert(
            EntryPoint::Gdelt,
            EntrySummary {
                failed: 2,
                ..Default::default()
            },
        );
        s.insert(
            EntryPoint::Bluesky,
            EntrySummary {
                ok: 1,
                failed: 3,
                ..Default::default()
            },
        );
        s.insert(EntryPoint::HackerNews, EntrySummary::default());
        assert_eq!(broken(&s), vec![EntryPoint::Gdelt]);
    }
}
