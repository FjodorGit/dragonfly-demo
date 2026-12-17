//! Analysts' verdicts and the claims they cite.

use serde_json::Value;

use super::{CompanyId, Store};

pub struct NewAnalysis<'a> {
    pub company: CompanyId,
    pub question: i64,
    pub model: &'a str,
    pub status: &'a str,
    pub verdict: Option<Value>,
    pub problems: Value,
    pub strength: Option<Value>,
    pub model_calls: &'a [i64],
    pub tool_calls: i32,
    pub error: Option<&'a str>,
    pub rule_version: &'a str,
    /// (claim id, side) for every citation in the verdict.
    pub citations: &'a [(i64, &'a str)],
}

impl Store {
    pub async fn save_analysis(&self, a: &NewAnalysis<'_>) -> sqlx::Result<i64> {
        let mut tx = self.pool.begin().await?;
        let id = sqlx::query_scalar!(
            "insert into analysis (company_id, question_id, model, status, verdict, problems, strength,
                model_call_ids, tool_calls, error, rule_version)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) returning id",
            a.company,
            a.question,
            a.model,
            a.status,
            a.verdict,
            a.problems,
            a.strength,
            a.model_calls,
            a.tool_calls,
            a.error,
            a.rule_version,
        )
        .fetch_one(&mut *tx)
        .await?;
        for (claim, side) in a.citations {
            sqlx::query!(
                "insert into analysis_citation (analysis_id, claim_id, side) values ($1, $2, $3)
                 on conflict do nothing",
                id,
                claim,
                side,
            )
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(id)
    }
}
