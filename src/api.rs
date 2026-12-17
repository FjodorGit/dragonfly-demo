//! Read-only HTTP API behind the interface. Calls no model.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result};
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use domain::headline::Pick;
use domain::verdict::{Point, RawVerdict};
use serde::{Serialize, Serializer};
use serde_json::json;
use tower_http::services::{ServeDir, ServeFile};

use crate::store::Store;
use crate::store::primer::Report;

pub async fn serve(store: Store, listen: SocketAddr, web: &Path) -> Result<()> {
    if !web.join("index.html").exists() {
        eprintln!("no interface in {}; serving the API only", web.display());
    }
    let files = ServeDir::new(web).fallback(ServeFile::new(web.join("index.html")));
    let app = Router::new()
        .route("/api/companies", get(companies))
        .route("/api/companies/{company}", get(primer))
        .route("/api/{*rest}", get(|| async { StatusCode::NOT_FOUND }))
        .fallback_service(files)
        .with_state(Arc::new(store));
    let listener = tokio::net::TcpListener::bind(listen)
        .await
        .with_context(|| format!("cannot listen on {listen}"))?;
    eprintln!("http://{}", listener.local_addr()?);
    axum::serve(listener, app).await?;
    Ok(())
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

async fn companies(State(store): State<Arc<Store>>) -> Result<Response, Failure> {
    Ok(Json(store.company_links().await?).into_response())
}

/// `company` is an id, ticker or name.
async fn primer(
    State(store): State<Arc<Store>>,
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
    let fact_of: HashMap<i64, i64> = reports.iter().map(|r| (r.id, r.fact)).collect();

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
            ids.extend(cited.filter_map(|id| fact_of.get(id)));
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
    let claims: BTreeMap<i64, &Report> = reports.iter().map(|r| (r.id, r)).collect();
    Ok(Json(json!({
        "name": c.name,
        "reading": store.reading(c.id).await?,
        "figures": figures,
        "questions": questions,
        "facts": facts,
        "claims": claims,
    }))
    .into_response())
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
