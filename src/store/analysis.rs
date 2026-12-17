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
    pub subquestions: &'a [i64],
    /// Every claim cited, with the subquestion it helps answer; None for the conclusion.
    pub citations: &'a [(i64, Option<i64>)],
}

impl Store {
    /// Open questions with evidence whose answer is missing, was made under other rules or
    /// subquestions, or is behind: a new fact (not one more report of a known one), or a cited
    /// figure that was replaced or contradicted since, or a cited claim retired by a new reading.
    pub async fn questions_to_answer(
        &self,
        company: CompanyId,
        rule_version: &str,
    ) -> sqlx::Result<Vec<i64>> {
        sqlx::query_scalar!(
            r#"with evidence as (
                 select s.question_id, cs.claim_id, cs.created_at, coalesce(cf.fact_id, -cs.claim_id) as fact
                 from subquestion_claim sc
                 join subquestion s on s.id = sc.subquestion_id
                 join claim_subquestion cs on cs.claim_id = sc.claim_id and cs.subquestion_id = sc.subquestion_id
                 left join claim_fact cf on cf.claim_id = cs.claim_id)
               select q.id from question q
               where q.company_id = $1 and q.active
                 and exists (select 1 from evidence e where e.question_id = q.id)
                 and not exists (
                   select 1 from analysis a
                   where a.question_id = q.id and a.verdict is not null and a.rule_version = $2
                     and a.subquestion_ids = (select array_agg(s.id order by s.position) from subquestion s
                                              where s.question_id = q.id and s.active)
                     and not exists (select 1 from evidence e
                                     where e.question_id = q.id and e.created_at > a.created_at
                                       and not exists (select 1 from evidence o
                                                       where o.question_id = q.id and o.fact = e.fact
                                                         and o.created_at <= a.created_at))
                     and not exists (select 1 from analysis_citation ac
                                     where ac.analysis_id = a.id
                                       and ac.claim_id not in (select id from live_claim))
                     and not exists (select 1 from analysis_citation ac
                                     join figure_check k on k.claim_id = ac.claim_id
                                     where ac.analysis_id = a.id and k.standing <> 'current'
                                       and k.standing_since > a.created_at))
               order by q.id"#,
            company,
            rule_version,
        )
        .fetch_all(&self.pool)
        .await
    }

    /// Whether claims were stored since the last decision of this kind.
    pub async fn claims_since_decision(
        &self,
        company: CompanyId,
        kind: &str,
    ) -> sqlx::Result<bool> {
        sqlx::query_scalar!(
            r#"select exists (select 1 from claim c join live_claim using (id)
                              where c.company_id = $1
                                and c.created_at > coalesce((select max(created_at) from decision
                                                             where company_id = $1 and kind = $2), '-infinity')) as "new!""#,
            company,
            kind,
        )
        .fetch_one(&self.pool)
        .await
    }

    pub async fn save_analysis(&self, a: &NewAnalysis<'_>) -> sqlx::Result<i64> {
        let mut tx = self.pool.begin().await?;
        let id = sqlx::query_scalar!(
            "insert into analysis (company_id, question_id, model, status, verdict, problems, strength,
                model_call_ids, tool_calls, error, rule_version, subquestion_ids)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12) returning id",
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
            a.subquestions,
        )
        .fetch_one(&mut *tx)
        .await?;
        for (claim, subquestion) in a.citations {
            sqlx::query!(
                "insert into analysis_citation (analysis_id, claim_id, subquestion_id) values ($1, $2, $3)
                 on conflict do nothing",
                id,
                claim,
                *subquestion,
            )
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use sqlx::PgPool;

    use super::*;

    #[sqlx::test]
    async fn answers_fall_behind_on_new_facts_only(pool: PgPool) {
        let run = |sql: &'static str| sqlx::raw_sql(sql).execute(&pool);
        run("insert into company (name) values ('X');
             insert into question (company_id, text, origin) values (1, 'A?', 'user'), (1, 'B?', 'user');
             insert into model_call (task, model, request, started_at) values ('t', 'm', '{}', now());
             insert into subquestion (question_id, position, text, model_call_id, rule_version)
             values (1, 1, 'A?', 1, 'v'), (2, 1, 'B?', 1, 'v');
             insert into document (company_id, url, kind, content_hash, text) values (1, 'https://a.com/1', 'post', 'h', 'x');
             insert into extraction_run (company_id, model, purpose) values (1, 'm', 'main');
             insert into extraction (run_id, document_id, passage_method, passage_chars, rule_version)
             values (1, 1, 'whole', 1, 'v');
             insert into claim (extraction_id, document_id, company_id, statement, quote, claim_type,
                                subject_name, attributed_to, rule_version)
             select 1, 1, 1, 's' || n, 'q', 'event', 'X', 'X', 'v' from generate_series(1, 3) n;
             insert into fact (company_id, statement) values (1, 'f'), (1, 'g');
             insert into claim_fact (claim_id, fact_id, origin, rule_version)
             values (1, 1, 'X', 'v'), (2, 1, 'X', 'v'), (3, 2, 'X', 'v');
             insert into claim_subquestion (claim_id, subquestion_id, helps, model_call_id, rule_version, created_at)
             values (1, 1, true, 1, 'v', now() - interval '2 hours');")
        .await
        .unwrap();
        let store = Store::from_pool(pool.clone());
        let due = || store.questions_to_answer(1, "v");
        assert_eq!(due().await.unwrap(), [1]);
        run("insert into analysis (company_id, question_id, model, status, verdict, problems, model_call_ids,
                                   tool_calls, rule_version, subquestion_ids, created_at)
             values (1, 1, 'm', 'accepted', '{}', '[]', '{1}', 0, 'v', '{1}', now() - interval '1 hour');
             insert into analysis_citation (analysis_id, claim_id) values (1, 1);
             insert into claim_subquestion (claim_id, subquestion_id, helps, model_call_id, rule_version)
             values (2, 1, true, 1, 'v');")
        .await
        .unwrap();
        assert!(due().await.unwrap().is_empty());
        run("insert into disputed_quantity (company_id, name, model_call_id) values (1, 'q', 1);
             insert into figure_check (claim_id, quantity_id, standing, low, high, model_call_id, rule_version)
             values (1, 1, 'replaced', 1, 1, 1, 'v');")
        .await
        .unwrap();
        assert_eq!(due().await.unwrap(), [1]);
        run("delete from figure_check;
             insert into claim_subquestion (claim_id, subquestion_id, helps, model_call_id, rule_version)
             values (3, 1, true, 1, 'v');")
        .await
        .unwrap();
        assert_eq!(due().await.unwrap(), [1]);
    }
}
