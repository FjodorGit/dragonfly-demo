//! The `sources` step: demote sites that keep refusing us and restore those that read again,
//! follow the sources whose documents keep helping answer the questions and quiet those that
//! stopped, and poll the feeds of those followed. Rules in `domain::sources`.

use anyhow::Result;
use chrono::Utc;
use domain::sources::{Standing, follow, retry_at};
use domain::tier::Tier;

use crate::sources::feed::Feeds;
use crate::store::sources::NewEvent;
use crate::store::{CompanyId, Store};

/// A site without a feed is looked at again after this long.
const FEED_RECHECK: chrono::Duration = chrono::Duration::days(30);

#[derive(Debug, Default)]
pub struct Summary {
    pub demoted: Vec<String>,
    pub restored: Vec<String>,
    pub followed: Vec<String>,
    pub quiet: Vec<String>,
    pub feeds_found: Vec<String>,
    pub polling_started: u64,
    pub polling_stopped: u64,
}

pub async fn update(store: &Store, feeds: &Feeds, company: CompanyId) -> Result<Summary> {
    let now = Utc::now();
    let mut summary = Summary::default();

    for h in store.site_health().await? {
        let due = h
            .last_refusal
            .and_then(|l| retry_at(h.refusals, h.refused_days, l));
        let demoted = h.state.as_deref() == Some("demoted");
        let (state, reason) = match due {
            Some(at) if !demoted || h.retry_at != Some(at) => (
                "demoted",
                format!(
                    "{} refusals ({}) since its last readable page; next try {}",
                    h.refusals,
                    h.outcomes.join(", "),
                    at.date_naive()
                ),
            ),
            None if demoted => ("healthy", "a page was readable again".to_string()),
            _ => continue,
        };
        store
            .add_source_event(&NewEvent {
                source: h.source,
                company: None,
                state,
                reason: &reason,
                retry_at: due.filter(|_| state == "demoted"),
            })
            .await?;
        if state == "demoted" {
            summary.demoted.push(h.site);
        } else {
            summary.restored.push(h.site);
        }
    }

    for u in store.source_use(company).await? {
        let current = u.state.as_deref().and_then(Standing::parse).zip(u.since);
        let Some((standing, reason)) = follow(
            &u.site,
            u.tier.as_deref().and_then(Tier::parse),
            current,
            &u.useful,
            now,
        ) else {
            continue;
        };
        store
            .add_source_event(&NewEvent {
                source: u.source,
                company: Some(company),
                state: standing.as_str(),
                reason: &reason,
                retry_at: None,
            })
            .await?;
        match standing {
            Standing::Followed => summary.followed.push(u.site),
            Standing::Quiet => summary.quiet.push(u.site),
        }
    }

    for s in store.followed_sources(company).await? {
        let looked =
            s.feed_url.is_some() || s.feed_checked_at.is_some_and(|t| now - t < FEED_RECHECK);
        if looked {
            continue;
        }
        let feed = feeds.discover(&s.site).await;
        store
            .set_feed(s.source, feed.as_ref().map(|u| u.as_str()))
            .await?;
        if feed.is_some() {
            summary.feeds_found.push(s.site);
        }
    }
    (summary.polling_started, summary.polling_stopped) = store.sync_feed_queries(company).await?;
    Ok(summary)
}
