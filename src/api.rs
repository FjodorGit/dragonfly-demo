//! Read-only HTTP API behind the interface. Calls no model and calculates nothing.

use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result};
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use domain::headline::Pick;
use domain::verdict::RawVerdict;
use serde_json::{Value, json};
use tower_http::services::{ServeDir, ServeFile};

use crate::store::Store;
use crate::store::primer::CitedClaim;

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
    let pick: Option<Pick> = store
        .headline(c.id)
        .await?
        .map(serde_json::from_value)
        .transpose()?;
    let mut cited: BTreeSet<i64> = pick.iter().map(|p| p.claim_id).collect();
    let mut questions = Vec::new();
    for q in store.question_verdicts(c.id).await? {
        let verdict: Option<RawVerdict> = q.verdict.map(serde_json::from_value).transpose()?;
        if let Some(v) = &verdict {
            let points = std::iter::once(&v.balance)
                .chain(&v.supports)
                .chain(&v.contradicts);
            cited.extend(points.flat_map(|p| &p.claim_ids));
        }
        let answer: Option<Value> = verdict.map(|v| {
            json!({
                "at": q.answered_at,
                "partial": q.status.as_deref() == Some("partial"),
                "balance": v.balance,
                "supports": v.supports,
                "contradicts": v.contradicts,
                "gaps": v.gaps,
                "strength": q.strength,
            })
        });
        questions.push(json!({
            "id": q.id,
            "text": q.text,
            "proposed": q.origin == "model",
            "reason": q.reason,
            "answer": answer,
        }));
    }
    let ids: Vec<i64> = cited.into_iter().collect();
    let claims: BTreeMap<i64, CitedClaim> = store
        .cited_claims(&ids)
        .await?
        .into_iter()
        .map(|c| (c.id, c))
        .collect();
    Ok(Json(json!({
        "name": c.name,
        "reading": store.reading(c.id).await?,
        "headline": pick,
        "questions": questions,
        "claims": claims,
    }))
    .into_response())
}
