//! What each open question asks, with how much evidence there is to answer it. The analyst, its
//! tools and the interface all read it from here.

use std::collections::HashMap;

use anyhow::Result;
use chrono::{DateTime, Utc};
use domain::claims::ClaimType;
use domain::tools::is_stale;
use domain::verdict::{Evidence, Strength, strength};
use serde::Serialize;

use crate::store::subquestions::EvidenceRow;
use crate::store::{CompanyId, Store};

#[derive(Debug, Clone, Serialize)]
pub struct Subquestion {
    pub id: i64,
    #[serde(skip)]
    pub question: i64,
    pub text: String,
    pub evidence: Strength,
    pub newest: Option<DateTime<Utc>>,
}

pub async fn subquestions(store: &Store, company: CompanyId) -> Result<Vec<Subquestion>> {
    let mut rows: HashMap<i64, Vec<EvidenceRow>> = HashMap::new();
    for r in store.evidence(company).await? {
        rows.entry(r.subquestion_id).or_default().push(r);
    }
    let now = Utc::now();
    Ok(store
        .subquestions(company)
        .await?
        .into_iter()
        .map(|s| {
            let rows = rows.remove(&s.id).unwrap_or_default();
            Subquestion {
                id: s.id,
                question: s.question_id,
                text: s.text,
                evidence: strength(rows.iter().map(|r| weigh(r, now))),
                newest: rows.iter().filter_map(|r| r.published).max(),
            }
        })
        .collect())
}

fn weigh(r: &EvidenceRow, now: DateTime<Utc>) -> Evidence<'_> {
    let t = ClaimType::parse(&r.claim_type).unwrap_or(ClaimType::Rumor);
    Evidence {
        fact: r.fact,
        site: &r.site,
        primary: r.own_report,
        weak: matches!(t, ClaimType::Opinion | ClaimType::Rumor),
        stale: is_stale(t, r.published, now),
    }
}
