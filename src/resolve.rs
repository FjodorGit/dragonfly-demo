//! The `resolve` job: find the publisher URL for stories that only Google News links lead to.

use std::collections::{BTreeMap, HashMap};

use anyhow::{Context, Result, bail};
use chrono::Utc;
use domain::fetch::{Outcome, RULE_VERSION, StoryLeads};
use domain::resolve::to_resolve;
use url::Url;

use crate::fetch::candidate;
use crate::sources::google_resolve::GoogleResolver;
use crate::sources::http::SourceError;
use crate::store::fetch::{FetchMember, NewAttempt};
use crate::store::{CompanyId, Store};

/// Links decoded by one request.
const BATCH: usize = 20;
/// This many links failing together means Google changed the page, not that the links are bad.
const BROKEN: usize = 3;

#[derive(Debug, Default)]
pub struct Summary {
    pub planned: usize,
    pub resolved: usize,
    pub failed: usize,
    pub rate_limited: bool,
}

pub async fn resolve(
    store: &Store,
    google: &GoogleResolver,
    company: CompanyId,
    max: usize,
) -> Result<Summary> {
    let _lock = store
        .try_lock("resolve")
        .await?
        .context("another resolve is running")?;
    let members = store.fetch_members(company).await?;
    let mut stories: BTreeMap<i64, StoryLeads> = BTreeMap::new();
    for m in &members {
        let Some(c) = candidate(m) else { continue };
        stories
            .entry(m.story)
            .or_insert_with(|| StoryLeads {
                story: m.story,
                members: Vec::new(),
            })
            .members
            .push(c);
    }
    let stories: Vec<StoryLeads> = stories.into_values().collect();
    let by_lead: HashMap<i64, &FetchMember> = members.iter().map(|m| (m.lead, m)).collect();
    let leads = to_resolve(&stories, max);

    let mut summary = Summary {
        planned: leads.len(),
        ..Default::default()
    };
    for leads in leads.chunks(BATCH) {
        let started_at = Utc::now();
        let links = leads
            .iter()
            .map(|l| Url::parse(&by_lead[l].fetch_url))
            .collect::<Result<Vec<_>, _>>()?;
        let batch = google.resolve(&links).await?;

        let mut resolved = 0;
        let mut failures = Vec::new();
        for (lead, result) in leads.iter().zip(batch.urls) {
            match result {
                Some(Ok(url)) => {
                    store.resolve_lead(*lead, &url).await?;
                    resolved += 1;
                }
                Some(Err(e @ SourceError::Parse { .. })) => failures.push((*lead, e.to_string())),
                Some(Err(e)) => tracing::warn!(lead, error = %e, "not resolved, will retry"),
                None => {}
            }
        }
        summary.resolved += resolved;
        if resolved == 0 && failures.len() >= BROKEN {
            bail!(
                "Google resolved none of {} links, its page has probably changed: {}",
                failures.len(),
                failures[0].1
            );
        }
        summary.failed += failures.len();
        for (lead, error) in &failures {
            let m = by_lead[lead];
            let attempt = NewAttempt {
                lead: *lead,
                story: m.story,
                site: None,
                url: &m.fetch_url,
                final_url: None,
                outcome: Outcome::Error,
                reason: error,
                http_status: None,
                content_type: None,
                text_chars: None,
                body: None,
                rule_version: RULE_VERSION,
                started_at,
            };
            store
                .save_fetch(company, &m.url, &attempt, m.published_at, None, None)
                .await?;
        }
        if batch.rate_limited {
            summary.rate_limited = true;
            break;
        }
    }
    Ok(summary)
}
