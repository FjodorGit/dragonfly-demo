//! The `fetch` job: for the highest-ranked stories without a document, try their best leads
//! in turn until one yields readable text. Google News redirects wait for resolving.

use std::collections::{BTreeMap, HashMap};

use anyhow::{Context, Result};
use chrono::Utc;
use domain::fetch::{
    Access, Candidate, Outcome, RULE_VERSION, Response, StoryLeads, classify, plan,
};
use futures::StreamExt;
use url::Url;

use crate::sources::web::{Extracted, Web, article_text, filing_text};
use crate::store::fetch::{FetchMember, FetchedDocument, NewAttempt};
use crate::store::{CompanyId, Store};

/// Hosts are paced one by one, so stories run side by side.
const CONCURRENCY: usize = 8;
/// A post or thread needs less text than an article to be worth keeping.
const MIN_POST_CHARS: usize = 40;

#[derive(Debug, Default)]
pub struct Summary {
    pub stories: usize,
    pub documents: usize,
    pub completed: usize,
    pub outcomes: BTreeMap<Outcome, usize>,
    /// Stories whose leads are all Google News redirects.
    pub need_resolving: usize,
}

/// Fetches the company's cut-off 10-Ks and 10-Qs again and extends their text; returns how
/// many were completed.
async fn complete_filings(store: &Store, web: &Web, company: CompanyId) -> Result<usize> {
    let mut done = 0;
    for (id, url) in store.truncated_filings(company).await? {
        let Ok(u) = Url::parse(&url) else { continue };
        let fetched = web.fetch(&u).await;
        if fetched.status != Some(200) || fetched.error.is_some() {
            tracing::warn!(document = id, status = ?fetched.status, "filing not refetched");
            continue;
        }
        let text = tokio::task::spawn_blocking(move || filing_text(&fetched.body).text).await?;
        if store.extend_document(id, &text).await? {
            done += 1;
        } else {
            tracing::warn!(
                document = id,
                chars = text.len(),
                "refetched filing does not extend the stored text"
            );
        }
    }
    Ok(done)
}

pub async fn fetch(store: &Store, web: &Web, company: CompanyId, limit: usize) -> Result<Summary> {
    let _lock = store
        .try_lock("fetch")
        .await?
        .context("another fetch is running")?;
    let members = store.fetch_members(company).await?;

    let (stories, by_lead) = candidates(&members);
    let planned = plan(&stories, limit);
    let mut summary = Summary {
        stories: planned.len(),
        need_resolving: stories
            .iter()
            .filter(|s| domain::resolve::waiting(s))
            .count(),
        ..Summary::default()
    };
    let results: Vec<Vec<Outcome>> = futures::stream::iter(planned)
        .map(|(story, leads)| {
            let by_lead = &by_lead;
            async move {
                let mut outcomes = Vec::new();
                for lead in leads {
                    let m = by_lead[&lead];
                    let outcome = fetch_one(store, web, company, story, m).await?;
                    outcomes.push(outcome);
                    if outcome == Outcome::Ok {
                        break;
                    }
                }
                anyhow::Ok(outcomes)
            }
        })
        .buffer_unordered(CONCURRENCY)
        .collect::<Vec<_>>()
        .await
        .into_iter()
        .collect::<Result<_>>()?;

    for outcomes in results {
        for o in &outcomes {
            *summary.outcomes.entry(*o).or_default() += 1;
        }
        if outcomes.contains(&Outcome::Ok) {
            summary.documents += 1;
        }
    }
    summary.completed = complete_filings(store, web, company).await?;
    Ok(summary)
}

pub(crate) fn candidates(members: &[FetchMember]) -> (Vec<StoryLeads>, HashMap<i64, &FetchMember>) {
    let stories = members
        .chunk_by(|a, b| a.story == b.story)
        .map(|group| StoryLeads {
            story: group[0].story,
            members: group.iter().filter_map(candidate).collect(),
        })
        .collect();
    (stories, members.iter().map(|m| (m.lead, m)).collect())
}

/// Health is judged from the site's refusals as they stand, not from the last sources step.
fn candidate(m: &FetchMember) -> Option<Candidate> {
    let url = Url::parse(&m.fetch_url).ok()?;
    Some(Candidate {
        lead: m.lead,
        access: Access::of(&url, m.filing_accession.is_some(), m.inline),
        site: m.site.clone(),
        published_at: m.published_at,
        followed: m.followed.clone(),
        attempted: m.attempted,
        health: domain::sources::health(m.refusals, m.refused_days, m.last_refusal, Utc::now()),
    })
}

/// Fetches one lead and stores the attempt, and the document when the text is good.
async fn fetch_one(
    store: &Store,
    web: &Web,
    company: CompanyId,
    story: i64,
    m: &FetchMember,
) -> Result<Outcome> {
    let started_at = Utc::now();
    let url = Url::parse(&m.fetch_url).context("stored lead URL")?;
    let access = Access::of(&url, m.filing_accession.is_some(), m.inline);
    let filing = m.filing_accession.as_deref().zip(m.filing_form.as_deref());
    let mut attempt = NewAttempt {
        lead: m.lead,
        story,
        site: m.site.as_deref(),
        url: &m.fetch_url,
        final_url: None,
        outcome: Outcome::Error,
        reason: "",
        http_status: None,
        content_type: None,
        text_chars: None,
        body: None,
        rule_version: RULE_VERSION,
        started_at,
    };

    if access == Access::Inline {
        let text = [m.title.as_deref(), m.snippet.as_deref()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("\n\n");
        let ok = text.chars().count() >= MIN_POST_CHARS;
        attempt.outcome = if ok { Outcome::Ok } else { Outcome::NotArticle };
        attempt.reason = if ok {
            "post text from the entry point"
        } else {
            "post too short"
        };
        attempt.text_chars = Some(text.chars().count());
        let doc = FetchedDocument {
            kind: "post",
            title: m.title.as_deref(),
            text: &text,
        };
        store
            .save_fetch(
                company,
                &m.url,
                &attempt,
                m.published_at,
                None,
                ok.then_some(&doc),
            )
            .await?;
        return Ok(attempt.outcome);
    }

    if !web.allowed(&url).await {
        attempt.outcome = Outcome::Robots;
        attempt.reason = "robots.txt disallows it";
        store
            .save_fetch(company, &m.url, &attempt, m.published_at, filing, None)
            .await?;
        return Ok(Outcome::Robots);
    }

    let fetched = web.fetch(&url).await;
    let (fetched, extracted) = tokio::task::spawn_blocking(move || {
        let extracted = match access {
            _ if fetched.error.is_some() => Extracted::default(),
            Access::Filing => filing_text(&fetched.body),
            _ => article_text(
                &fetched.body,
                fetched.final_url.as_deref().unwrap_or(url.as_str()),
            ),
        };
        (fetched, extracted)
    })
    .await?;
    let text_chars = extracted.text.chars().count();
    let (outcome, reason) = match &fetched.error {
        Some(e) if fetched.status.is_none_or(|s| (200..300).contains(&s)) => {
            (Outcome::Error, e.clone())
        }
        _ => classify(&Response {
            status: fetched.status,
            content_type: fetched.content_type.as_deref(),
            body: &fetched.body,
            text_chars,
        }),
    };
    attempt.final_url = fetched.final_url.as_deref();
    attempt.outcome = outcome;
    attempt.reason = &reason;
    attempt.http_status = fetched.status;
    attempt.content_type = fetched.content_type.as_deref();
    attempt.text_chars = Some(text_chars);
    attempt.body = Some(&fetched.body);
    let doc = FetchedDocument {
        kind: if access == Access::Filing {
            "filing"
        } else {
            "article"
        },
        title: extracted.title.as_deref().or(m.title.as_deref()),
        text: &extracted.text,
    };
    store
        .save_fetch(
            company,
            &m.url,
            &attempt,
            m.published_at,
            filing,
            (outcome == Outcome::Ok).then_some(&doc),
        )
        .await?;
    tracing::debug!(lead = m.lead, outcome = outcome.as_str(), %reason, url = %m.fetch_url, "fetched");
    Ok(outcome)
}
