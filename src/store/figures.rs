//! Figures compared with others of their metric, and how each stands.

use domain::figures::{Claim, Quantity, RULE_VERSION, Standing, Value};

use super::model::ModelCallId;
use super::{CompanyId, Store, others_forms};

/// A claim whose figure is not simply current.
pub struct Contested {
    pub claim_id: i64,
    pub standing: String,
    pub quantity: String,
    /// Claims that give the figure to use instead, or the other side of a dispute; best first.
    pub against: Vec<i64>,
}

impl Store {
    /// Every live figure of the metrics that have several values and a claim not compared under these rules,
    /// newest first.
    pub async fn figures_to_compare(&self, company: CompanyId) -> sqlx::Result<Vec<Claim>> {
        let rows = sqlx::query!(
            r#"with figure as (
                 select c.*, (case c.scale when 'thousand' then 1e3 when 'million' then 1e6
                                          when 'billion' then 1e9 when 'trillion' then 1e12
                                          else 1 end)::float8 as factor
                 from claim c join live_claim using (id)
                 where c.company_id = $1 and c.value is not null and c.metric_id is not null),
               open as (
                 select f.metric_id from figure f left join figure_check k on k.claim_id = f.id
                 group by f.metric_id
                 having count(distinct f.value * f.factor::numeric) > 1 and bool_or(k.rule_version is distinct from $3))
               select f.id as "id!", f.statement as "statement!", f.quote as "quote!",
                      f.claim_type as "claim_type!", f.attributed_to as "attributed_to!",
                      f.metric_id as "metric!", f.value::float8 as "value!", f.factor as "factor!",
                      f.scale, f.unit, f.period, f.basis, f.stated_on,
                      d.published_at::date as published,
                      coalesce(l.filing_cik = co.cik and regexp_replace(l.filing_form, '/A$', '') <> all($2),
                               d.kind in ('annual_report', 'proxy_statement')) as "own_report!"
               from figure f
               join open o on o.metric_id = f.metric_id
               join document d on d.id = f.document_id
               join company co on co.id = f.company_id
               left join lead l on l.id = d.lead_id
               order by f.metric_id, d.published_at desc nulls last, f.id"#,
            company,
            &others_forms(),
            RULE_VERSION,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| Claim {
                id: r.id,
                statement: r.statement,
                quote: r.quote,
                claim_type: r.claim_type,
                attributed_to: r.attributed_to,
                value: r.value,
                scale: r.scale,
                unit: r.unit,
                period: r.period.filter(|p| !p.is_empty()),
                basis: r.basis.filter(|b| !b.is_empty()),
                stated_on: r.stated_on,
                published: r.published,
                metric: r.metric,
                factor: r.factor,
                own_report: r.own_report,
            })
            .collect())
    }

    /// Replaces what was decided about these claims before.
    pub async fn save_figures(
        &self,
        company: CompanyId,
        call: ModelCallId,
        quantities: &[Quantity],
        rest: &[Value],
    ) -> sqlx::Result<()> {
        let mut tx = self.pool.begin().await?;
        let mut rows: Vec<(&Value, Option<i64>, Option<Standing>)> =
            rest.iter().map(|v| (v, None, None)).collect();
        for q in quantities {
            let id = sqlx::query_scalar!(
                "insert into disputed_quantity (company_id, name, model_call_id) values ($1, $2, $3) returning id",
                company,
                q.name,
                call,
            )
            .fetch_one(&mut *tx)
            .await?;
            rows.extend(q.values.iter().map(|(v, s)| (v, Some(id), Some(*s))));
        }
        for (v, quantity, standing) in rows {
            sqlx::query!(
                "insert into figure_check (claim_id, quantity_id, standing, low, high, stated_on, model_call_id, rule_version)
                 values ($1, $2, $3, $4, $5, $6, $7, $8)
                 on conflict (claim_id) do update
                 set quantity_id = excluded.quantity_id, standing = excluded.standing, low = excluded.low,
                     high = excluded.high, stated_on = excluded.stated_on,
                     model_call_id = excluded.model_call_id, rule_version = excluded.rule_version,
                     standing_since = case when figure_check.standing is not distinct from excluded.standing
                                           then figure_check.standing_since else now() end",
                v.claim,
                quantity,
                standing.map(Standing::as_str),
                v.low,
                v.high,
                v.stated_on,
                call,
                RULE_VERSION,
            )
            .execute(&mut *tx)
            .await?;
        }
        sqlx::query!(
            "delete from disputed_quantity q where q.company_id = $1
               and not exists (select 1 from figure_check k where k.quantity_id = q.id)",
            company,
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await
    }

    /// Which of these claims give a replaced, outweighed or disputed figure.
    pub async fn contested(&self, claims: &[i64]) -> sqlx::Result<Vec<Contested>> {
        sqlx::query_as!(
            Contested,
            r#"select k.claim_id, k.standing as "standing!", q.name as quantity,
                      array_agg(o.claim_id order by o.standing = 'current' desc, o.stated_on desc nulls last,
                                d.published_at desc nulls last, o.claim_id) as "against!"
               from figure_check k
               join disputed_quantity q on q.id = k.quantity_id
               join figure_check o on o.quantity_id = k.quantity_id and o.standing in ('current', 'disputed')
                 and (o.low > k.high or o.high < k.low)
               join live_claim l on l.id = o.claim_id
               join claim c on c.id = o.claim_id
               join document d on d.id = c.document_id
               where k.claim_id = any($1) and k.standing <> 'current'
               group by k.claim_id, k.standing, q.name"#,
            claims,
        )
        .fetch_all(&self.pool)
        .await
    }
}

#[cfg(test)]
mod tests {
    use domain::figures::{RawQuantities, RawQuantity, RawValue, decide};
    use sqlx::PgPool;

    use super::*;

    #[sqlx::test]
    async fn a_replaced_figure_names_its_successor(pool: PgPool) {
        sqlx::raw_sql(
            "insert into company (name) values ('X');
             insert into metric (company_id, name, unit) values (1, 'capex', 'USD'), (1, 'other', 'USD');
             insert into model_call (task, model, request, started_at) values ('t', 'm', '{}', now());
             insert into document (company_id, url, kind, content_hash, text) values (1, 'https://a.com/1', 'post', 'h', 'x');
             insert into extraction_run (company_id, model, purpose) values (1, 'm', 'main');
             insert into extraction (run_id, document_id, passage_method, passage_chars, rule_version)
             values (1, 1, 'whole', 1, 'v');
             insert into claim (extraction_id, document_id, company_id, statement, quote, claim_type,
                                subject_name, attributed_to, rule_version, metric_id, value, scale)
             values (1, 1, 1, 's', 'to 170 from 175', 'guidance', 'X', 'X', 'v', 1, 170, 'billion'),
                    (1, 1, 1, 's', 'spend 175', 'guidance', 'X', 'X', 'v', 1, 175, 'billion'),
                    (1, 1, 1, 's', 'only 5', 'result', 'X', 'X', 'v', 2, 5, 'one');",
        )
        .execute(&pool)
        .await
        .unwrap();
        let store = Store::from_pool(pool);
        let claims = store.figures_to_compare(1).await.unwrap();
        assert_eq!(claims.iter().map(|c| c.id).collect::<Vec<_>>(), [1, 2]);
        let value = |claim_id, replaces| RawValue {
            claim_id,
            high: None,
            stated_on: None,
            replaces,
        };
        let raw = RawQuantities {
            quantities: vec![RawQuantity {
                name: "capex 2026".into(),
                values: vec![value(1, Some(175.0)), value(2, None)],
            }],
        };
        let (q, rest) = decide(&raw, &claims.iter().collect::<Vec<_>>());
        store.save_figures(1, 1, &q, &rest).await.unwrap();
        assert!(store.figures_to_compare(1).await.unwrap().is_empty());
        let c = store.contested(&[1, 2, 3]).await.unwrap();
        assert_eq!(c.len(), 1);
        assert_eq!(
            (c[0].claim_id, c[0].standing.as_str(), &c[0].against[..]),
            (2, "replaced", &[1][..])
        );
    }
}
