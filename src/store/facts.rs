//! Facts and the claims that assert them.

use domain::facts::{Claim, Fact, Figure, Known, RULE_VERSION};

use super::model::ModelCallId;
use super::{CompanyId, Store, others_forms};

/// How often a fact was repeated, and by how many it is known.
pub struct Support {
    pub statement: String,
    pub claims: i64,
    pub origins: i64,
    pub sites: i64,
}

impl Store {
    /// Claims that count, oldest first; with `ungrouped`, only those without a fact.
    pub async fn claims_to_group(
        &self,
        company: CompanyId,
        ungrouped: bool,
    ) -> sqlx::Result<Vec<Claim>> {
        let rows = sqlx::query!(
            r#"select c.id, c.statement, c.claim_type, c.attributed_to, c.period, c.metric_id,
                      (c.value * case c.scale when 'thousand' then 1e3 when 'million' then 1e6
                                              when 'billion' then 1e9 when 'trillion' then 1e12
                                              else 1 end)::float8 as value,
                      coalesce(s.site, substring(d.url from '://(?:www\.)?([^/:]+)')) as site,
                      d.published_at::date::text as published,
                      coalesce(l.filing_cik = co.cik and regexp_replace(l.filing_form, '/A$', '') <> all($3),
                               d.kind in ('annual_report', 'proxy_statement')) as "own_report!"
               from claim c
               join live_claim using (id)
               join document d on d.id = c.document_id
               join company co on co.id = c.company_id
               left join lead l on l.id = d.lead_id
               left join source s on s.id = d.source_id
               where c.company_id = $1
                 and not ($2 and exists (select 1 from claim_fact cf where cf.claim_id = c.id))
               order by d.published_at nulls last, c.id"#,
            company,
            ungrouped,
            &others_forms(),
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| Claim {
                id: r.id,
                statement: r.statement,
                claim_type: r.claim_type,
                attributed_to: r.attributed_to,
                site: r.site,
                period: r.period,
                published: r.published,
                figure: r
                    .metric_id
                    .zip(r.value)
                    .map(|(metric, value)| Figure { metric, value }),
                own_report: r.own_report,
            })
            .collect())
    }

    /// Every stored fact, with the figure of its first claim that has one.
    pub async fn known_facts(&self, company: CompanyId) -> sqlx::Result<Vec<Known>> {
        let rows = sqlx::query!(
            r#"select f.id, f.statement, x.metric_id as "metric_id?", x.value as "value?"
               from fact f
               left join lateral (
                 select c.metric_id, (c.value * case c.scale when 'thousand' then 1e3 when 'million' then 1e6
                                                   when 'billion' then 1e9 when 'trillion' then 1e12
                                                   else 1 end)::float8 as value
                 from claim_fact cf join claim c on c.id = cf.claim_id
                 where cf.fact_id = f.id and c.metric_id is not null and c.value is not null
                 order by c.id limit 1) x on true
               where f.company_id = $1
               order by f.id"#,
            company,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| Known {
                id: r.id,
                statement: r.statement,
                figure: r
                    .metric_id
                    .zip(r.value)
                    .map(|(metric, value)| Figure { metric, value }),
            })
            .collect())
    }

    pub async fn save_facts(
        &self,
        company: CompanyId,
        call: Option<ModelCallId>,
        facts: &[Fact],
    ) -> sqlx::Result<()> {
        let mut tx = self.pool.begin().await?;
        for f in facts {
            let id = match f.id {
                Some(id) => id,
                None => {
                    sqlx::query_scalar!(
                        "insert into fact (company_id, statement) values ($1, $2) returning id",
                        company,
                        f.statement,
                    )
                    .fetch_one(&mut *tx)
                    .await?
                }
            };
            for m in &f.members {
                sqlx::query!(
                    "insert into claim_fact (claim_id, fact_id, origin, model_call_id, rule_version)
                     values ($1, $2, $3, $4, $5)",
                    m.claim,
                    id,
                    m.origin,
                    call,
                    RULE_VERSION,
                )
                .execute(&mut *tx)
                .await?;
            }
        }
        tx.commit().await
    }

    /// The most repeated facts.
    pub async fn repeated_facts(
        &self,
        company: CompanyId,
        limit: i64,
    ) -> sqlx::Result<Vec<Support>> {
        sqlx::query_as!(
            Support,
            r#"select statement as "statement!", claims as "claims!", origins as "origins!", sites as "sites!"
               from fact_support where company_id = $1 and claims > 1
               order by sites desc, claims desc, id limit $2"#,
            company,
            limit,
        )
        .fetch_all(&self.pool)
        .await
    }
}

#[cfg(test)]
mod tests {
    use domain::facts::Member;
    use sqlx::PgPool;

    use super::*;

    #[sqlx::test]
    async fn facts_count_origins_and_sites_and_grow(pool: PgPool) {
        sqlx::raw_sql(
            "insert into company (name) values ('X');
             insert into metric (company_id, name, unit) values (1, 'revenue', 'USD');
             insert into document (company_id, url, kind, content_hash, text) values
                 (1, 'https://www.a.com/1', 'article', 'h', 'x'), (1, 'https://b.com/2', 'article', 'i', 'y');
             insert into extraction_run (company_id, model, purpose) values (1, 'm', 'main');
             insert into extraction (run_id, document_id, passage_method, passage_chars, rule_version)
             values (1, 1, 'whole', 1, 'v'), (1, 2, 'whole', 1, 'v');
             insert into claim (extraction_id, document_id, company_id, statement, quote, claim_type,
                                subject_name, attributed_to, rule_version, metric_id, value, scale)
             values (1, 1, 1, 'one', 'q', 'result', 'X', 'X', 'v', 1, 1.5, 'billion'),
                    (2, 2, 1, 'two', 'q', 'result', 'X', 'X', 'v', null, null, null),
                    (2, 2, 1, 'three', 'q', 'result', 'X', 'X', 'v', null, null, null);",
        )
        .execute(&pool)
        .await
        .unwrap();
        let store = Store::from_pool(pool);
        let claims = store.claims_to_group(1, true).await.unwrap();
        assert_eq!(claims.len(), 3);
        assert_eq!(
            claims[0].figure,
            Some(Figure {
                metric: 1,
                value: 1.5e9
            })
        );

        let member = |claim, origin: &str| Member {
            claim,
            origin: origin.into(),
        };
        let mut fact = Fact {
            id: None,
            statement: "f".into(),
            members: vec![member(1, "X"), member(2, "x")],
        };
        store.save_facts(1, None, &[fact.clone()]).await.unwrap();
        let known = store.known_facts(1).await.unwrap();
        assert_eq!(known[0].figure, claims[0].figure);
        let left = store.claims_to_group(1, true).await.unwrap();
        assert_eq!(left.iter().map(|c| c.id).collect::<Vec<_>>(), [3]);

        fact.id = Some(known[0].id);
        fact.members = vec![member(3, "Analyst")];
        store.save_facts(1, None, &[fact]).await.unwrap();
        let top = store.repeated_facts(1, 5).await.unwrap();
        assert_eq!(top.len(), 1);
        assert_eq!((top[0].claims, top[0].origins, top[0].sites), (3, 2, 2));
        assert_eq!(store.claims_to_group(1, false).await.unwrap().len(), 3);
    }
}
