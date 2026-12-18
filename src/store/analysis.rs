//! Analysts' verdicts and the claims they cite.

use chrono::{DateTime, Utc};
use serde_json::Value;

use super::{CompanyId, Store};

/// A question whose answer is due, and why.
pub struct Due {
    pub question: i64,
    /// The newest answer, if there is one.
    pub analysis: Option<i64>,
    /// unanswered, rules, subquestions, retired, figure, new_facts, or review: a review found
    /// the answer outdated, but no new one was written yet.
    pub reason: String,
    pub review: Option<i64>,
}

pub struct NewReview<'a> {
    pub analysis: i64,
    pub judgements: Value,
    pub confirms: i32,
    pub undermines: i32,
    pub neutral: i32,
    /// holds or rewrite.
    pub outcome: &'a str,
    pub summary: Option<&'a str>,
    pub model_call: Option<i64>,
}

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
    /// Why it was written; see `Due::reason`, or manual.
    pub reason: &'a str,
    /// The review that found the previous answer outdated.
    pub review: Option<i64>,
}

impl Store {
    /// Open questions with evidence whose answer is missing, was made under other rules or
    /// subquestions, cites a claim retired by a new reading or a figure replaced or contradicted
    /// since, or is older than a new fact (not one more report of a known one) that no review
    /// has judged yet. The first reason that applies is given.
    pub async fn due_answers(
        &self,
        company: CompanyId,
        rule_version: &str,
    ) -> sqlx::Result<Vec<Due>> {
        sqlx::query_as!(
            Due,
            r#"with evidence as (
                 select s.question_id, min(cs.created_at) as first_link
                 from claim_subquestion cs
                 join subquestion s on s.id = cs.subquestion_id and s.active
                 join question q on q.id = s.question_id and q.company_id = $1 and q.active
                 join live_claim l on l.id = cs.claim_id
                 left join claim_fact cf on cf.claim_id = cs.claim_id
                 where cs.helps
                 group by s.question_id, s.id, coalesce(cf.fact_id, -cs.claim_id)),
               latest as (
                 select q.id as question, a.id as analysis, a.rule_version, a.subquestion_ids,
                        a.created_at, e.newest,
                        (select array_agg(s.id order by s.position) from subquestion s
                         where s.question_id = q.id and s.active) as current_subquestions,
                        r.id as review, r.outcome as review_outcome, r.created_at as reviewed,
                        exists (select 1 from analysis_citation ac
                                left join live_claim l on l.id = ac.claim_id
                                where ac.analysis_id = a.id and l.id is null) as retired,
                        exists (select 1 from analysis_citation ac
                                join current_figure_check k on k.claim_id = ac.claim_id
                                where ac.analysis_id = a.id and k.standing <> 'current'
                                  and k.standing_since > a.created_at) as figure
                 from question q
                 join (select question_id, max(first_link) as newest from evidence group by question_id) e
                   on e.question_id = q.id
                 left join lateral (
                   select * from analysis a where a.question_id = q.id and a.verdict is not null
                   order by a.id desc limit 1) a on true
                 left join lateral (
                   select * from answer_review r where r.analysis_id = a.id
                   order by r.id desc limit 1) r on true)
               select question as "question!", analysis,
                      case when review_outcome = 'rewrite' and newest <= reviewed then review end as review,
                      case when analysis is null then 'unanswered'
                           when rule_version <> $2 then 'rules'
                           when subquestion_ids is distinct from current_subquestions then 'subquestions'
                           when retired then 'retired'
                           when figure then 'figure'
                           when review_outcome = 'rewrite' and newest <= reviewed then 'review'
                           else 'new_facts' end as "reason!"
               from latest
               where analysis is null or rule_version <> $2
                  or subquestion_ids is distinct from current_subquestions
                  or retired or figure or review_outcome = 'rewrite'
                  or newest > greatest(created_at, reviewed)
               order by question"#,
            company,
            rule_version,
        )
        .fetch_all(&self.pool)
        .await
    }

    /// Facts that help answer the analysis's question, were first linked to it after the answer
    /// was written and are not cited by it, newest first: every live claim of each, as
    /// (fact, claim). A claim not grouped yet is a fact of its own.
    pub async fn unconsidered(&self, analysis: i64) -> sqlx::Result<Vec<(i64, i64)>> {
        let rows = sqlx::query!(
            r#"with a as (select id, question_id, created_at from analysis where id = $1),
               linked as (
                 select coalesce(cf.fact_id, -cs.claim_id) as fact, cs.claim_id,
                        min(cs.created_at) over (partition by coalesce(cf.fact_id, -cs.claim_id)) as first_link
                 from claim_subquestion cs
                 join subquestion s on s.id = cs.subquestion_id and s.active
                 join a on a.question_id = s.question_id
                 join live_claim l on l.id = cs.claim_id
                 left join claim_fact cf on cf.claim_id = cs.claim_id
                 where cs.helps),
               cited as (
                 select coalesce(cf.fact_id, -ac.claim_id) as fact
                 from analysis_citation ac left join claim_fact cf on cf.claim_id = ac.claim_id
                 where ac.analysis_id = $1)
               select distinct l.fact as "fact!", l.claim_id, l.first_link
               from linked l, a
               where l.first_link > a.created_at and l.fact not in (select fact from cited)
               order by l.first_link desc, 1, 2"#,
            analysis,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|r| (r.fact, r.claim_id)).collect())
    }

    /// The analysis's verdict and when it was written.
    pub async fn verdict_of(&self, analysis: i64) -> sqlx::Result<(Value, DateTime<Utc>)> {
        let r = sqlx::query!(
            r#"select verdict as "verdict!", created_at from analysis where id = $1 and verdict is not null"#,
            analysis
        )
        .fetch_one(&self.pool)
        .await?;
        Ok((r.verdict, r.created_at))
    }

    /// A review's judgements and summary.
    pub async fn review_row(&self, id: i64) -> sqlx::Result<(Value, Option<String>)> {
        let r = sqlx::query!(
            "select judgements, summary from answer_review where id = $1",
            id
        )
        .fetch_one(&self.pool)
        .await?;
        Ok((r.judgements, r.summary))
    }

    pub async fn save_review(&self, r: &NewReview<'_>) -> sqlx::Result<i64> {
        sqlx::query_scalar!(
            "insert into answer_review (analysis_id, judgements, confirms, undermines, neutral, outcome,
                                        summary, model_call_id, rule_version)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9) returning id",
            r.analysis,
            r.judgements,
            r.confirms,
            r.undermines,
            r.neutral,
            r.outcome,
            r.summary,
            r.model_call,
            domain::review::RULE_VERSION,
        )
        .fetch_one(&self.pool)
        .await
    }

    pub async fn save_analysis(&self, a: &NewAnalysis<'_>) -> sqlx::Result<i64> {
        let mut tx = self.pool.begin().await?;
        let id = sqlx::query_scalar!(
            "insert into analysis (company_id, question_id, model, status, verdict, problems, strength,
                model_call_ids, tool_calls, error, rule_version, subquestion_ids, reason, review_id)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14) returning id",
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
            a.reason,
            a.review,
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
        let due = || async {
            let d = store.due_answers(1, "v").await.unwrap();
            d.into_iter()
                .map(|d| (d.question, d.reason))
                .collect::<Vec<_>>()
        };
        assert_eq!(due().await, [(1, "unanswered".to_string())]);
        run("insert into analysis (company_id, question_id, model, status, verdict, problems, model_call_ids,
                                   tool_calls, rule_version, subquestion_ids, created_at)
             values (1, 1, 'm', 'accepted', '{}', '[]', '{1}', 0, 'v', '{1}', now() - interval '1 hour');
             insert into analysis_citation (analysis_id, claim_id) values (1, 1);
             insert into claim_subquestion (claim_id, subquestion_id, helps, model_call_id, rule_version)
             values (2, 1, true, 1, 'v');")
        .await
        .unwrap();
        assert!(due().await.is_empty());
        run("insert into claim_subquestion (claim_id, subquestion_id, helps, model_call_id, rule_version)
             values (3, 1, true, 1, 'v');")
        .await
        .unwrap();
        assert_eq!(due().await, [(1, "new_facts".to_string())]);
        assert_eq!(store.unconsidered(1).await.unwrap(), [(2, 3)]);
        run("insert into answer_review (analysis_id, judgements, confirms, undermines, neutral, outcome, rule_version)
             values (1, '[]', 1, 0, 0, 'holds', 'v');")
        .await
        .unwrap();
        assert!(due().await.is_empty());
        run("insert into answer_review (analysis_id, judgements, confirms, undermines, neutral, outcome, rule_version)
             values (1, '[]', 0, 1, 0, 'rewrite', 'v');")
        .await
        .unwrap();
        let d = store.due_answers(1, "v").await.unwrap();
        assert_eq!((d[0].reason.as_str(), d[0].review), ("review", Some(2)));
        run("delete from claim_subquestion where claim_id = 3;
             insert into analysis (company_id, question_id, model, status, verdict, problems, model_call_ids,
                                   tool_calls, rule_version, subquestion_ids)
             values (1, 1, 'm', 'accepted', '{}', '[]', '{1}', 0, 'v', '{1}');
             insert into analysis_citation (analysis_id, claim_id) values (2, 2);")
        .await.unwrap();
        run("insert into disputed_quantity (company_id, name, model_call_id) values (1, 'q', 1);
             insert into figure_check (claim_id, quantity_id, standing, low, high, model_call_id, rule_version)
             values (2, 1, 'replaced', 1, 1, 1, 'v');")
        .await
        .unwrap();
        assert_eq!(due().await, [(1, "figure".to_string())]);
        assert!(
            store.question_verdicts(1).await.unwrap()[0]
                .verdict
                .is_none()
        );
        run("delete from figure_check;
             insert into claim_subquestion (claim_id, subquestion_id, helps, model_call_id, rule_version)
             values (3, 1, true, 1, 'v');")
        .await
        .unwrap();
        assert_eq!(due().await, [(1, "new_facts".to_string())]);
    }
}
