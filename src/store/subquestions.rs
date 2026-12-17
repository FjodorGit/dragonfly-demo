//! What each open question asks, and the claims that help answer it.

use chrono::{DateTime, Utc};
use domain::subquestions::{Claim, LINK_VERSION, Link, SPLIT_VERSION, Split};

use super::model::ModelCallId;
use super::{CompanyId, Store, others_forms};

pub struct SubquestionRow {
    pub id: i64,
    pub question_id: i64,
    pub text: String,
}

/// A claim that helps answer a subquestion, with what says how much it weighs.
pub struct EvidenceRow {
    pub subquestion_id: i64,
    /// A claim not grouped yet is a fact of its own.
    pub fact: i64,
    pub site: String,
    pub own_report: bool,
    pub claim_type: String,
    pub published: Option<DateTime<Utc>>,
}

impl Store {
    /// The current subquestions of the open questions, in order.
    pub async fn subquestions(&self, company: CompanyId) -> sqlx::Result<Vec<SubquestionRow>> {
        sqlx::query_as!(
            SubquestionRow,
            "select s.id, s.question_id, s.text
             from subquestion s join question q on q.id = s.question_id
             where q.company_id = $1 and q.active and s.active
             order by s.question_id, s.position",
            company,
        )
        .fetch_all(&self.pool)
        .await
    }

    /// Replaces the subquestions of the questions given.
    pub async fn save_split(&self, call: ModelCallId, splits: &[Split]) -> sqlx::Result<()> {
        let mut tx = self.pool.begin().await?;
        for s in splits {
            sqlx::query!(
                "update subquestion set active = false where question_id = $1 and active",
                s.question_id,
            )
            .execute(&mut *tx)
            .await?;
            sqlx::query!(
                "insert into subquestion (question_id, position, text, model_call_id, rule_version)
                 select $1, n, t, $3, $4 from unnest($2::text[]) with ordinality as x(t, n)",
                s.question_id,
                &s.subquestions,
                call,
                SPLIT_VERSION,
            )
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await
    }

    /// Live claims not yet checked against every current subquestion, with those missing; from
    /// the articles that matter most first.
    pub async fn claims_to_link(
        &self,
        company: CompanyId,
        max: i64,
    ) -> sqlx::Result<Vec<(Claim, Vec<i64>)>> {
        let rows = sqlx::query!(
            r#"select c.id, c.statement, c.quote, c.claim_type, c.attributed_to, c.period,
                      d.published_at::date::text as published, m.ids as "missing!"
               from claim c
               join live_claim using (id)
               join extraction e on e.id = c.extraction_id
               join document d on d.id = c.document_id
               cross join lateral (
                 select array_agg(s.id order by s.id) as ids
                 from subquestion s join question q on q.id = s.question_id
                 where q.company_id = $1 and q.active and s.active
                   and not exists (select 1 from claim_subquestion cs
                                   where cs.claim_id = c.id and cs.subquestion_id = s.id)) m
               where c.company_id = $1 and m.ids is not null
               order by greatest(e.general_relevance,
                                 (select max(q.relevance) from extraction_question q
                                  where q.extraction_id = e.id)) desc nulls last, c.id
               limit $2"#,
            company,
            max,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| {
                (
                    Claim {
                        id: r.id,
                        statement: r.statement,
                        quote: r.quote,
                        claim_type: r.claim_type,
                        attributed_to: r.attributed_to,
                        period: r.period,
                        published: r.published,
                    },
                    r.missing,
                )
            })
            .collect())
    }

    /// Claims checked against the subquestions offered, and those each helps answer.
    pub async fn save_links(
        &self,
        call: ModelCallId,
        offered: &[i64],
        checked: &[(i64, Vec<Link>)],
    ) -> sqlx::Result<()> {
        let mut tx = self.pool.begin().await?;
        for (claim, links) in checked {
            let ids: Vec<i64> = links.iter().map(|l| l.subquestion_id).collect();
            let reasons: Vec<String> = links.iter().map(|l| l.reason.clone()).collect();
            sqlx::query!(
                "insert into claim_subquestion (claim_id, subquestion_id, helps, reason, model_call_id, rule_version)
                 select $1, o.id, l.id is not null, l.reason, $5, $6
                 from unnest($2::bigint[]) as o(id)
                 left join unnest($3::bigint[], $4::text[]) as l(id, reason) on l.id = o.id",
                claim,
                offered,
                &ids,
                &reasons,
                call,
                LINK_VERSION,
            )
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await
    }

    pub async fn evidence(&self, company: CompanyId) -> sqlx::Result<Vec<EvidenceRow>> {
        sqlx::query_as!(
            EvidenceRow,
            r#"select sc.subquestion_id as "subquestion_id!", coalesce(cf.fact_id, -c.id) as "fact!",
                      coalesce(s.site, substring(d.url from '://(?:www\.)?([^/:]+)'), d.url) as "site!",
                      coalesce(l.filing_cik = co.cik and regexp_replace(l.filing_form, '/A$', '') <> all($2),
                               d.kind in ('annual_report', 'proxy_statement')) as "own_report!",
                      c.claim_type, d.published_at as published
               from subquestion_claim sc
               join claim c on c.id = sc.claim_id
               left join claim_fact cf on cf.claim_id = c.id
               join document d on d.id = c.document_id
               join company co on co.id = c.company_id
               left join lead l on l.id = d.lead_id
               left join source s on s.id = d.source_id
               where c.company_id = $1"#,
            company,
            &others_forms(),
        )
        .fetch_all(&self.pool)
        .await
    }
}

#[cfg(test)]
mod tests {
    use sqlx::PgPool;

    use super::*;

    #[sqlx::test]
    async fn claims_are_checked_once_per_subquestion(pool: PgPool) {
        sqlx::raw_sql(
            "insert into company (name) values ('X');
             insert into question (company_id, text, origin) values (1, 'A and B?', 'user'), (1, 'C?', 'user');
             insert into model_call (task, model, request, started_at) values ('t', 'm', '{}', now());
             insert into document (company_id, url, kind, content_hash, text) values (1, 'https://a.com/1', 'post', 'h', 'x');
             insert into extraction_run (company_id, model, purpose) values (1, 'm', 'main');
             insert into extraction (run_id, document_id, passage_method, passage_chars, rule_version)
             values (1, 1, 'whole', 1, 'v');
             insert into claim (extraction_id, document_id, company_id, statement, quote, claim_type,
                                subject_name, attributed_to, rule_version)
             select 1, 1, 1, 's' || n, 'q', 'event', 'X', 'X', 'v' from generate_series(1, 2) n;",
        )
        .execute(&pool)
        .await
        .unwrap();
        let store = Store::from_pool(pool);
        assert!(store.claims_to_link(1, 9).await.unwrap().is_empty());

        let split = |question_id, parts: &[&str]| Split {
            question_id,
            subquestions: parts.iter().map(|s| s.to_string()).collect(),
        };
        store
            .save_split(1, &[split(1, &["A?", "B?"])])
            .await
            .unwrap();
        let ids = |rows: Vec<SubquestionRow>| rows.iter().map(|r| r.id).collect::<Vec<_>>();
        assert_eq!(ids(store.subquestions(1).await.unwrap()), [1, 2]);

        let link = Link {
            subquestion_id: 2,
            reason: "r".into(),
        };
        store
            .save_links(1, &[1, 2], &[(1, vec![link]), (2, vec![])])
            .await
            .unwrap();
        assert!(store.claims_to_link(1, 9).await.unwrap().is_empty());
        let evidence = store.evidence(1).await.unwrap();
        assert_eq!((evidence.len(), evidence[0].subquestion_id), (1, 2));

        // A new question leaves the links of the others alone.
        store.save_split(1, &[split(2, &["C?"])]).await.unwrap();
        let left = store.claims_to_link(1, 9).await.unwrap();
        assert_eq!((left.len(), &left[0].1), (2, &vec![3]));
        assert_eq!(store.evidence(1).await.unwrap().len(), 1);

        store
            .save_split(1, &[split(1, &["A and B?"])])
            .await
            .unwrap();
        assert_eq!(ids(store.subquestions(1).await.unwrap()), [4, 3]);
        assert!(store.evidence(1).await.unwrap().is_empty());
    }
}
