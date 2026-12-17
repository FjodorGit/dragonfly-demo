//! Questions, model calls and decisions.

use chrono::{DateTime, Utc};
use domain::entity::Relation;
use domain::plan::Candidate;
use domain::selection::Offered;
use serde_json::Value;

use super::{CompanyId, Store};

pub type QuestionId = i64;
pub type ModelCallId = i64;

pub struct CompanyRow {
    pub id: CompanyId,
    pub name: String,
    pub cik: Option<u64>,
}

/// A model call as logged, whether or not it succeeded.
pub struct ModelCallLog<'a> {
    pub task: &'a str,
    pub model: &'a str,
    pub request: &'a Value,
    pub response: Option<&'a Value>,
    pub error: Option<String>,
    pub input_tokens: u32,
    pub output_tokens: u32,
    pub started_at: DateTime<Utc>,
}

pub struct DecisionLog<'a> {
    pub kind: &'a str,
    pub company: Option<CompanyId>,
    pub model_call: Option<ModelCallId>,
    pub inputs: Value,
    pub outcome: Value,
    pub reason: Option<String>,
    pub rule_version: &'a str,
}

impl Store {
    pub async fn company(&self, id: CompanyId) -> sqlx::Result<Option<CompanyRow>> {
        let row = sqlx::query!("select id, name, cik from company where id = $1", id)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.map(|r| CompanyRow {
            id: r.id,
            name: r.name,
            cik: r.cik.map(|c| c as u64),
        }))
    }

    /// Companies matching an id, ticker, name or alias exactly; failing that, by part of the name.
    pub async fn find_companies(&self, query: &str) -> sqlx::Result<Vec<CompanyRow>> {
        let query = query.trim();
        let mut rows: Vec<CompanyRow> = sqlx::query!(
            "select id, name, cik from company
             where id::text = $1 or lower(name) = lower($1)
                or exists (select 1 from unnest(tickers || aliases) t where lower(t) = lower($1))
             order by id",
            query,
        )
        .fetch_all(&self.pool)
        .await?
        .into_iter()
        .map(|r| CompanyRow {
            id: r.id,
            name: r.name,
            cik: r.cik.map(|c| c as u64),
        })
        .collect();
        if rows.is_empty() {
            rows = sqlx::query!(
                "select id, name, cik from company
                 where name ilike '%' || $1 || '%' order by id",
                query,
            )
            .fetch_all(&self.pool)
            .await?
            .into_iter()
            .map(|r| CompanyRow {
                id: r.id,
                name: r.name,
                cik: r.cik.map(|c| c as u64),
            })
            .collect();
        }
        Ok(rows)
    }

    pub async fn companies(&self) -> sqlx::Result<Vec<CompanyRow>> {
        Ok(
            sqlx::query!("select id, name, cik from company order by id")
                .fetch_all(&self.pool)
                .await?
                .into_iter()
                .map(|r| CompanyRow {
                    id: r.id,
                    name: r.name,
                    cik: r.cik.map(|c| c as u64),
                })
                .collect(),
        )
    }

    /// Entities of the given relations, most widely covered first. Executives known only from
    /// Wikidata are left out once filings name the current ones.
    pub async fn entities(
        &self,
        company: CompanyId,
        relations: &[Relation],
    ) -> sqlx::Result<Vec<Offered>> {
        let relations: Vec<&str> = relations.iter().map(|r| r.as_str()).collect();
        let rows = sqlx::query!(
            "select id, relation, name, description, sitelinks from entity
             where company_id = $1 and relation = any($2)
               and not (relation = 'executive' and document_id is null and exists (
                   select 1 from entity f where f.company_id = $1 and f.relation = 'executive'
                   and f.document_id is not null))
             order by sitelinks desc, name",
            company,
            &relations as &[&str],
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .filter_map(|r| {
                Some(Offered {
                    id: r.id,
                    relation: Relation::parse(&r.relation)?,
                    name: r.name,
                    description: r.description,
                    sitelinks: r.sitelinks as u32,
                })
            })
            .collect())
    }

    /// Stores entities a model proposed. Existing ones are left as they are.
    pub async fn add_model_entities(
        &self,
        company: CompanyId,
        entities: &[Candidate],
    ) -> sqlx::Result<u64> {
        let mut added = 0;
        for e in entities {
            added += sqlx::query!(
                "insert into entity (company_id, name, relation, origin) values ($1, $2, $3, 'model')
                 on conflict do nothing",
                company,
                e.name,
                e.relation.as_str(),
            )
            .execute(&self.pool)
            .await?
            .rows_affected();
        }
        Ok(added)
    }

    pub async fn add_question(
        &self,
        company: CompanyId,
        text: &str,
        origin: &str,
    ) -> sqlx::Result<QuestionId> {
        sqlx::query_scalar!(
            "insert into question (company_id, text, origin) values ($1, $2, $3)
             on conflict (company_id, text) do update set active = true returning id",
            company,
            text,
            origin,
        )
        .fetch_one(&self.pool)
        .await
    }

    pub async fn questions(&self, company: CompanyId) -> sqlx::Result<Vec<(QuestionId, String)>> {
        let rows = sqlx::query!(
            "select id, text from question where company_id = $1 and active order by id",
            company
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|r| (r.id, r.text)).collect())
    }

    pub async fn log_model_call(&self, call: &ModelCallLog<'_>) -> sqlx::Result<ModelCallId> {
        sqlx::query_scalar!(
            "insert into model_call (task, model, request, response, error, input_tokens, output_tokens, started_at)
             values ($1, $2, $3, $4, $5, $6, $7, $8) returning id",
            call.task,
            call.model,
            call.request,
            call.response,
            call.error,
            call.input_tokens as i32,
            call.output_tokens as i32,
            call.started_at,
        )
        .fetch_one(&self.pool)
        .await
    }

    /// The newest decision of each kind: kind, model (None when code decided), time.
    pub async fn latest_decisions(
        &self,
        company: CompanyId,
        kinds: &[&str],
    ) -> sqlx::Result<Vec<(String, Option<String>, DateTime<Utc>)>> {
        let rows = sqlx::query!(
            r#"select distinct on (d.kind) d.kind, m.model as "model?", d.created_at
             from decision d left join model_call m on m.id = d.model_call_id
             where d.company_id = $1 and d.kind = any($2)
             order by d.kind, d.id desc"#,
            company,
            kinds as &[&str],
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| (r.kind, r.model, r.created_at))
            .collect())
    }

    pub async fn save_decision(&self, d: &DecisionLog<'_>) -> sqlx::Result<i64> {
        sqlx::query_scalar!(
            "insert into decision (kind, company_id, model_call_id, inputs, outcome, reason, rule_version)
             values ($1, $2, $3, $4, $5, $6, $7) returning id",
            d.kind,
            d.company,
            d.model_call,
            d.inputs,
            d.outcome,
            d.reason,
            d.rule_version,
        )
        .fetch_one(&self.pool)
        .await
    }
}
