//! What the primer shows: the opening figure, each question's newest verdict, and the claims cited.

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;

use super::{CompanyId, Store};
use crate::agents::pick_headline::TASK as HEADLINE;

pub struct HeadlineClaim {
    pub id: i64,
    pub statement: String,
    pub quote: String,
    pub claim_type: String,
    pub attributed_to: String,
    pub value: f64,
    pub scale: Option<String>,
    pub unit: Option<String>,
    pub period: Option<String>,
    /// The filing form, or else the site.
    pub source: String,
    pub published: Option<DateTime<Utc>>,
}

#[derive(Serialize)]
pub struct CompanyLink {
    pub id: CompanyId,
    pub name: String,
    pub ticker: Option<String>,
}

#[derive(Serialize)]
pub struct Reading {
    pub documents: i64,
    pub sites: i64,
    pub claims: i64,
    pub newest: Option<DateTime<Utc>>,
}

pub struct QuestionVerdict {
    pub id: i64,
    pub text: String,
    /// `user` or `model`.
    pub origin: String,
    pub reason: Option<String>,
    pub verdict: Option<Value>,
    pub strength: Option<Value>,
    pub status: Option<String>,
    pub answered_at: Option<DateTime<Utc>>,
}

#[derive(Serialize)]
pub struct CitedClaim {
    pub id: i64,
    pub statement: String,
    pub quote: String,
    pub attributed_to: String,
    pub value: Option<f64>,
    pub scale: Option<String>,
    pub unit: Option<String>,
    pub site: Option<String>,
    pub publisher: Option<String>,
    pub form: Option<String>,
    pub title: Option<String>,
    pub url: String,
    pub published: Option<DateTime<Utc>>,
}

impl Store {
    /// Reported figures and guidance from main readings, most important documents first, at most
    /// `per_document` from one.
    pub async fn headline_candidates(
        &self,
        company: CompanyId,
        max: i64,
        per_document: i64,
    ) -> sqlx::Result<Vec<HeadlineClaim>> {
        sqlx::query_as!(
            HeadlineClaim,
            r#"select id as "id!", statement as "statement!", quote as "quote!",
                      claim_type as "claim_type!", attributed_to as "attributed_to!",
                      value as "value!", scale, unit, period, source as "source!", published
               from (select c.id, c.statement, c.quote, c.claim_type, c.attributed_to,
                            c.value::float8 as value, c.scale, c.unit, c.period,
                            coalesce(l.filing_form, d.filing_form, s.site, d.kind) as source,
                            d.published_at as published, e.general_relevance,
                            row_number() over (partition by c.document_id order by c.id) as n
                     from claim c
                     join extraction e on e.id = c.extraction_id
                     join extraction_run r on r.id = e.run_id and r.purpose = 'main'
                     join document d on d.id = c.document_id
                     left join lead l on l.id = d.lead_id
                     left join source s on s.id = d.source_id
                     where c.company_id = $1 and c.rejection is null and c.value is not null
                       and c.claim_type in ('result', 'guidance')) x
               where n <= $3
               order by general_relevance desc nulls last, id
               limit $2"#,
            company,
            max,
            per_document,
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn company_links(&self) -> sqlx::Result<Vec<CompanyLink>> {
        sqlx::query_as!(
            CompanyLink,
            "select id, name, tickers[1] as ticker from company order by name"
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn reading(&self, company: CompanyId) -> sqlx::Result<Reading> {
        sqlx::query_as!(
            Reading,
            r#"select count(distinct d.id) as "documents!", count(distinct d.source_id) as "sites!",
                      count(*) as "claims!", max(c.created_at) as newest
               from claim c
               join extraction e on e.id = c.extraction_id
               join extraction_run r on r.id = e.run_id and r.purpose = 'main'
               join document d on d.id = c.document_id
               where c.company_id = $1 and c.rejection is null"#,
            company
        )
        .fetch_one(&self.pool)
        .await
    }

    /// The newest pick that passed the checks, as `domain::headline::Pick`.
    pub async fn headline(&self, company: CompanyId) -> sqlx::Result<Option<Value>> {
        sqlx::query_scalar!(
            r#"select outcome->'pick' as "pick!" from decision
               where company_id = $1 and kind = $2 and jsonb_typeof(outcome->'pick') = 'object'
               order by id desc limit 1"#,
            company,
            HEADLINE,
        )
        .fetch_optional(&self.pool)
        .await
    }

    /// Open questions with their newest verdict; a later failed analysis does not hide it.
    pub async fn question_verdicts(
        &self,
        company: CompanyId,
    ) -> sqlx::Result<Vec<QuestionVerdict>> {
        sqlx::query_as!(
            QuestionVerdict,
            r#"select q.id, q.text, q.origin, q.reason, a.verdict as "verdict?",
                      a.strength as "strength?", a.status as "status?", a.created_at as "answered_at?"
               from question q
               left join lateral (select * from analysis a
                                  where a.question_id = q.id and a.verdict is not null
                                  order by a.id desc limit 1) a on true
               where q.company_id = $1 and q.active
               order by q.id"#,
            company
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn cited_claims(&self, ids: &[i64]) -> sqlx::Result<Vec<CitedClaim>> {
        sqlx::query_as!(
            CitedClaim,
            r#"select c.id, c.statement, c.quote, c.attributed_to, c.value::float8 as value,
                      c.scale, c.unit, s.site as "site?", l.publisher as "publisher?",
                      coalesce(l.filing_form, d.filing_form) as form, d.title, d.url,
                      d.published_at as published
               from claim c
               join document d on d.id = c.document_id
               left join lead l on l.id = d.lead_id
               left join source s on s.id = d.source_id
               where c.id = any($1)"#,
            ids
        )
        .fetch_all(&self.pool)
        .await
    }
}
