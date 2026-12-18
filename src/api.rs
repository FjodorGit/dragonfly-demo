//! Read-only HTTP API behind the interface. Calls no model.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::path::Path;

use anyhow::{Context, Result};
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use domain::headline::Pick;
use domain::overview::Sentence;
use domain::verdict::{Point, RawVerdict};
use serde::{Serialize, Serializer};
use serde_json::json;
use tower_http::services::{ServeDir, ServeFile};

use crate::store::Store;
use crate::store::primer::{BusinessNote, Named, Report};

/// Events offered to the front page, which groups them.
const ACTIVITY: i64 = 300;

pub async fn serve(store: Store, listen: SocketAddr, web: &Path) -> Result<()> {
    let mut app = Router::new()
        .route("/api/companies", get(companies))
        .route("/api/companies/{company}", get(primer))
        .route("/api/status", get(status))
        .route("/api/{*rest}", get(|| async { StatusCode::NOT_FOUND }))
        .with_state(store);
    let index = web.join("index.html");
    if index.is_file() {
        app = app.fallback_service(ServeDir::new(web).fallback(ServeFile::new(index)));
    } else {
        eprintln!("no interface in {}; serving the API only", web.display());
    }
    let listener = tokio::net::TcpListener::bind(listen)
        .await
        .with_context(|| format!("cannot listen on {listen}"))?;
    eprintln!("http://{}", listener.local_addr()?);
    axum::serve(listener, app).await?;
    Ok(())
}

/// Whether a run is going now, polled by the interface.
async fn status(State(store): State<Store>) -> Result<impl IntoResponse, Failure> {
    Ok(Json(store.run_status().await?))
}

struct Failure(anyhow::Error);

impl<E: Into<anyhow::Error>> From<E> for Failure {
    fn from(e: E) -> Failure {
        Failure(e.into())
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        tracing::error!("{:#}", self.0);
        StatusCode::INTERNAL_SERVER_ERROR.into_response()
    }
}

async fn companies(State(store): State<Store>) -> Result<impl IntoResponse, Failure> {
    Ok(Json(store.company_links().await?))
}

/// `company` is an id, ticker or name.
async fn primer(
    State(store): State<Store>,
    UrlPath(company): UrlPath<String>,
) -> Result<Response, Failure> {
    let found = store.find_companies(&company).await?;
    let [c] = found.as_slice() else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    let figures: Vec<Pick> = match store.figures(c.id).await? {
        Some(v) => serde_json::from_value(v)?,
        None => Vec::new(),
    };
    let mut cited: BTreeSet<i64> = figures.iter().map(|p| p.claim_id).collect();
    let spans = store
        .spans(&cited.iter().copied().collect::<Vec<_>>())
        .await?;
    cited.extend(spans.iter().flat_map(|s| s.claims.iter().copied()));
    let figures: Vec<serde_json::Value> = figures
        .iter()
        .map(|p| {
            let span = spans.iter().find(|s| s.claim_id == p.claim_id);
            json!({
                "claim_id": p.claim_id,
                "caption": p.caption,
                "why": p.why,
                "span": span.map(|s| json!({ "low": s.low, "high": s.high, "claims": s.claims })),
            })
        })
        .collect();
    let sentences: Vec<Sentence> = match store.overview(c.id).await? {
        Some(v) => serde_json::from_value(v)?,
        None => Vec::new(),
    };
    cited.extend(
        sentences
            .iter()
            .flat_map(|s| &s.source_ids)
            .filter_map(|id| id.strip_prefix('c')?.parse::<i64>().ok()),
    );
    let mut verdicts = Vec::new();
    for mut q in store.question_verdicts(c.id).await? {
        let verdict: Option<RawVerdict> =
            q.verdict.take().map(serde_json::from_value).transpose()?;
        if let Some(v) = &verdict {
            cited.extend(v.points().flat_map(|(_, p)| &p.claim_ids));
        }
        verdicts.push((q, verdict));
    }
    let linked = store.question_facts(c.id).await?;
    let wanted: BTreeSet<i64> = linked.iter().map(|(_, fact)| *fact).collect();
    let cited: Vec<i64> = cited.into_iter().collect();
    let reports = store
        .reports(&wanted.into_iter().collect::<Vec<_>>(), &cited)
        .await?;
    let facts = facts(&reports);
    let claims: BTreeMap<i64, &Report> = reports.iter().map(|r| (r.id, r)).collect();

    let subquestions = store.subquestions(c.id).await?;
    let mut questions = Vec::new();
    for (q, verdict) in verdicts {
        let mut ids: BTreeSet<i64> = linked
            .iter()
            .filter(|(question, _)| *question == q.id)
            .map(|(_, fact)| *fact)
            .collect();
        if let Some(v) = &verdict {
            let cited = v.points().flat_map(|(_, p)| &p.claim_ids);
            ids.extend(cited.filter_map(|id| claims.get(id).map(|r| r.fact)));
        }
        let sites: BTreeSet<&str> = ids
            .iter()
            .filter_map(|id| facts.get(id))
            .flat_map(|f| f.sites.iter().copied())
            .collect();
        let parts = subquestions.iter().filter(|s| s.question_id == q.id);
        let answer = verdict.map(|v| {
            let (passages, unanswered) = passages(&v, parts.map(|s| (s.id, s.text.as_str())));
            json!({
                "at": q.answered_at,
                "partial": q.status.as_deref() == Some("partial"),
                "conclusion": v.conclusion,
                "passages": passages,
                "unanswered": unanswered,
                "gaps": v.gaps,
            })
        });
        questions.push(json!({
            "id": q.id,
            "text": q.text,
            "proposed": q.origin == "model",
            "reason": q.reason,
            "facts": most_reported(&ids, &facts),
            "sites": sites.len(),
            "answer": answer,
        }));
    }
    let business = store.business(c.id).await?;
    let notes = store.business_notes(c.id).await?;
    let overview = overview(&sentences, &claims, &business, &notes);
    Ok(Json(json!({
        "name": c.name,
        "overview": overview,
        "reading": store.reading(c.id).await?,
        "checked": store.last_checked().await?,
        "activity": store.activity(c.id, ACTIVITY).await?,
        "business": business,
        "notes": notes,
        "figures": figures,
        "questions": questions,
        "facts": facts,
        "claims": claims,
    }))
    .into_response())
}

/// Each sentence with the claims and filings it rests on. A sentence whose sources are gone, a
/// claim withdrawn or a note replaced by a newer report, is left out.
fn overview(
    sentences: &[Sentence],
    claims: &BTreeMap<i64, &Report>,
    business: &[Named],
    notes: &[BusinessNote],
) -> Vec<serde_json::Value> {
    let mut out = Vec::new();
    'sentence: for s in sentences {
        let mut claim_ids = Vec::new();
        let mut filings: Vec<serde_json::Value> = Vec::new();
        for source in &s.source_ids {
            let (kind, id) = source.split_at(1);
            let Ok(id) = id.parse::<i64>() else {
                continue 'sentence;
            };
            let filing = match kind {
                "c" if claims.contains_key(&id) => {
                    claim_ids.push(id);
                    continue;
                }
                "n" => notes
                    .iter()
                    .find(|n| n.id == id)
                    .map(|n| (Some(n.url.as_str()), &n.form, n.published)),
                "e" => business
                    .iter()
                    .find(|n| n.id == id)
                    .map(|n| (n.url.as_deref(), &n.form, n.published)),
                _ => None,
            };
            let Some((url, form, published)) = filing else {
                continue 'sentence;
            };
            if let Some(url) = url
                && !filings.iter().any(|f| f["url"] == url)
            {
                filings.push(json!({ "url": url, "form": form, "published": published }));
            }
        }
        out.push(json!({ "text": s.text, "claim_ids": claim_ids, "filings": filings }));
    }
    out
}

/// A fact with every claim that reports it.
#[derive(Serialize)]
struct Fact<'a> {
    statement: &'a str,
    claim_ids: Vec<i64>,
    #[serde(serialize_with = "count")]
    sites: BTreeSet<&'a str>,
    own_report: bool,
    #[serde(skip)]
    newest: Option<DateTime<Utc>>,
}

fn count<S: Serializer>(sites: &BTreeSet<&str>, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_u64(sites.len() as u64)
}

fn facts(reports: &[Report]) -> BTreeMap<i64, Fact<'_>> {
    let mut out = BTreeMap::new();
    for r in reports {
        let fact = out.entry(r.fact).or_insert_with(|| Fact {
            statement: &r.fact_statement,
            claim_ids: Vec::new(),
            sites: BTreeSet::new(),
            own_report: false,
            newest: None,
        });
        fact.claim_ids.push(r.id);
        fact.sites.insert(&r.site);
        fact.own_report |= r.own_report;
        fact.newest = fact.newest.max(r.published);
    }
    out
}

/// Facts on the most sites first, then those the company reports itself, then the newest.
fn most_reported(ids: &BTreeSet<i64>, facts: &BTreeMap<i64, Fact>) -> Vec<i64> {
    let mut ids: Vec<i64> = ids
        .iter()
        .copied()
        .filter(|id| facts.contains_key(id))
        .collect();
    ids.sort_by_key(|id| {
        let f = &facts[id];
        Reverse((f.sites.len(), f.own_report, f.newest))
    });
    ids
}

/// The answer as passages of points, one per subquestion, and the subquestions left without one.
/// How a question was split is not shown, but a part without an answer is never left out silently.
fn passages<'a>(
    v: &'a RawVerdict,
    subquestions: impl Iterator<Item = (i64, &'a str)>,
) -> (Vec<&'a [Point]>, Vec<&'a str>) {
    let (mut passages, mut unanswered) = (Vec::new(), Vec::new());
    for (id, text) in subquestions {
        match v.answers.iter().find(|a| a.subquestion_id == id) {
            Some(a) if !a.points.is_empty() => passages.push(&a.points[..]),
            _ => unanswered.push(text),
        }
    }
    (passages, unanswered)
}

#[cfg(test)]
mod tests {
    use domain::verdict::Answer;

    use super::*;

    fn report(id: i64, fact: i64, site: &str, own_report: bool) -> Report {
        Report {
            id,
            fact,
            fact_statement: format!("f{fact}"),
            own_report,
            statement: String::new(),
            quote: String::new(),
            attributed_to: String::new(),
            value: None,
            scale: None,
            unit: None,
            site: site.into(),
            publisher: None,
            form: None,
            title: None,
            url: String::new(),
            published: None,
        }
    }

    #[test]
    fn facts_on_more_sites_come_first() {
        let reports = [
            report(1, 1, "a.com", false),
            report(2, 1, "a.com", false),
            report(3, 2, "sec.gov", true),
            report(4, 3, "a.com", false),
            report(5, 3, "b.com", false),
        ];
        let facts = facts(&reports);
        assert_eq!(facts[&1].sites.len(), 1);
        assert_eq!(facts[&1].claim_ids, [1, 2]);
        assert_eq!(most_reported(&[1, 2, 3].into(), &facts), [3, 2, 1]);
    }

    #[test]
    fn a_part_without_points_is_named() {
        let point = Point {
            text: "p".into(),
            claim_ids: vec![1],
        };
        let answer = |subquestion_id, points| Answer {
            subquestion_id,
            points,
        };
        let v = RawVerdict {
            question_id: 1,
            answers: vec![answer(1, vec![point.clone()]), answer(2, vec![])],
            conclusion: point,
            gaps: vec![],
        };
        let (passages, unanswered) = passages(&v, [(1, "A?"), (2, "B?")].into_iter());
        assert_eq!((passages.len(), unanswered), (1, vec!["B?"]));
    }
}
