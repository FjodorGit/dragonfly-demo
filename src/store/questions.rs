//! Evidence offered for proposing questions, and the questions accepted.

use chrono::NaiveDate;
use domain::questions::Proposal;

use super::{CompanyId, Store};
use crate::store::model::ModelCallId;

pub struct EvidenceClaim {
    pub id: i64,
    pub statement: String,
    pub claim_type: String,
    pub topics: Vec<String>,
    pub site: String,
    pub published: Option<NaiveDate>,
}

impl Store {
    /// Accepted claims from main readings, most important articles first (general relevance),
    /// at most `per_document` from one article.
    pub async fn question_evidence(
        &self,
        company: CompanyId,
        max: i64,
        per_document: i64,
    ) -> sqlx::Result<Vec<EvidenceClaim>> {
        sqlx::query_as!(
            EvidenceClaim,
            r#"select id as "id!", statement as "statement!", claim_type as "claim_type!",
                      topics as "topics!", site as "site!", published
               from (select c.id, c.statement, c.claim_type, e.general_relevance,
                            coalesce(s.site, 'document ' || d.id) as site,
                            d.published_at::date as published,
                            coalesce((select array_agg(t.name order by t.name) from claim_topic ct
                                      join topic t on t.id = ct.topic_id where ct.claim_id = c.id),
                                     '{}') as topics,
                            row_number() over (partition by c.document_id order by c.id) as n
                     from claim c
                     join extraction e on e.id = c.extraction_id
                     join extraction_run r on r.id = e.run_id and r.purpose = 'main'
                     join document d on d.id = c.document_id
                     left join source s on s.id = d.source_id
                     where c.company_id = $1 and c.rejection is null
                       and e.general_relevance is not null) x
               where n <= $3
               order by general_relevance desc, id
               limit $2"#,
            company,
            max,
            per_document,
        )
        .fetch_all(&self.pool)
        .await
    }

    /// Stores accepted proposals as open questions with the claims they cite; returns their ids.
    pub async fn save_proposed_questions(
        &self,
        company: CompanyId,
        call: ModelCallId,
        accepted: &[&Proposal],
    ) -> sqlx::Result<Vec<i64>> {
        let mut tx = self.pool.begin().await?;
        let mut ids = Vec::new();
        for p in accepted {
            let Some(id) = sqlx::query_scalar!(
                "insert into question (company_id, text, origin, reason, model_call_id)
                 values ($1, $2, 'model', $3, $4)
                 on conflict (company_id, text) do nothing returning id",
                company,
                p.text,
                p.why,
                call,
            )
            .fetch_optional(&mut *tx)
            .await?
            else {
                continue;
            };
            sqlx::query!(
                "insert into question_evidence (question_id, claim_id) select $1, unnest($2::bigint[])",
                id,
                &p.claim_ids,
            )
            .execute(&mut *tx)
            .await?;
            ids.push(id);
        }
        tx.commit().await?;
        Ok(ids)
    }
}
