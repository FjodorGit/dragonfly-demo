//! Figures compared with others of their metric, and how each stands.

use domain::figures::{
    AT_LEAST, Claim, Quantity, ROUNDING, RULE_VERSION, SPAN_GAP, Standing, Value,
};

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

/// A current figure that others agree with while giving other values: to be told as the span.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Span {
    pub claim_id: i64,
    pub quantity: String,
    /// In the claim's own scale and unit.
    pub low: f64,
    pub high: f64,
    /// The other claims with a different value, lowest first.
    pub claims: Vec<i64>,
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
                 select f.metric_id from figure f left join current_figure_check k on k.claim_id = f.id
                 group by f.metric_id
                 having count(distinct f.value * f.factor::numeric) > 1 and bool_or(k.rule_version is distinct from $3))
               select f.id as "id!", f.statement as "statement!", f.quote as "quote!",
                      f.claim_type as "claim_type!", f.attributed_to as "attributed_to!",
                      f.metric_id as "metric!", f.value::float8 as "value!", f.factor as "factor!",
                      f.scale, f.unit, f.period, f.basis, f.stated_on,
                      d.published_at::date as published,
                      coalesce(l.filing_cik = co.cik and regexp_replace(l.filing_form, '/A$', '') <> all($2),
                               d.kind in ('annual_report', 'proxy_statement')) as "own_report!",
                      exists (select 1 from current_source_tier t
                              where t.site = coalesce(s.site, substring(d.url from '://(?:www\.)?([^/:]+)'))
                                and t.tier in ('farm', 'social', 'relay')) as "weak!"
               from figure f
               join open o on o.metric_id = f.metric_id
               join document d on d.id = f.document_id
               join company co on co.id = f.company_id
               left join lead l on l.id = d.lead_id
               left join source s on s.id = d.source_id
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
                weak: r.weak,
            })
            .collect())
    }

    /// Supersedes what was decided about these claims before.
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
                "insert into figure_check (claim_id, quantity_id, standing, low, high, stated_on, model_call_id,
                                           rule_version, supersedes_id, standing_since)
                 select $1, $2, $3, $4, $5, $6, $7, $8, p.id,
                        coalesce(case when p.standing is not distinct from $3 then p.standing_since end, now())
                 from (select) x left join current_figure_check p on p.claim_id = $1",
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
        tx.commit().await
    }

    /// The current figures among these claims that agreeing sources give with other values.
    pub async fn spans(&self, claims: &[i64]) -> sqlx::Result<Vec<Span>> {
        sqlx::query_as!(
            Span,
            r#"with figure as (
                 select k.claim_id, k.quantity_id, k.high >= $3 * k.low and k.low > 0 as lower_bound,
                        c.value::float8 * (case c.scale when 'thousand' then 1e3 when 'million' then 1e6
                                                        when 'billion' then 1e9 when 'trillion' then 1e12
                                                        else 1 end) as value
                 from current_figure_check k
                 join live_claim l on l.id = k.claim_id
                 join claim c on c.id = k.claim_id
                 where k.standing = 'current' and c.value is not null),
               -- "More than 400" agrees with 3,722, but far below every other figure it ends no span.
               shown as (
                 select f.*, not (f.lower_bound
                   and exists (select 1 from figure o where o.quantity_id = f.quantity_id and o.value > f.value)
                   and not exists (select 1 from figure o where o.quantity_id = f.quantity_id
                                   and o.value > f.value and o.value <= $4 * f.value)) as ends
                 from figure f)
               select f.claim_id as "claim_id!", q.name as "quantity!",
                      least(case when f.ends then f.value end, min(o.value)) / (f.value / c.value::float8) as "low!",
                      greatest(case when f.ends then f.value end, max(o.value)) / (f.value / c.value::float8) as "high!",
                      array_agg(o.claim_id order by o.value, o.claim_id)
                        filter (where abs(o.value - f.value) > $2 * greatest(abs(o.value), abs(f.value))) as "claims!"
               from shown f
               join claim c on c.id = f.claim_id
               join disputed_quantity q on q.id = f.quantity_id
               join shown o on o.quantity_id = f.quantity_id and o.claim_id <> f.claim_id and o.ends
               where f.claim_id = any($1) and c.value <> 0
               group by f.claim_id, f.value, f.ends, c.value, q.name
               having bool_or(abs(o.value - f.value) > $2 * greatest(abs(o.value), abs(f.value)))
                  and greatest(case when f.ends then f.value end, max(o.value))
                      - least(case when f.ends then f.value end, min(o.value))
                      > $2 * greatest(abs(max(o.value)), abs(f.value))"#,
            claims,
            ROUNDING,
            AT_LEAST,
            SPAN_GAP,
        )
        .fetch_all(&self.pool)
        .await
    }

    /// Which of these claims give a figure that is not simply current.
    pub async fn contested(&self, claims: &[i64]) -> sqlx::Result<Vec<Contested>> {
        sqlx::query_as!(
            Contested,
            r#"select k.claim_id as "claim_id!", k.standing as "standing!", q.name as quantity,
                      array_agg(o.claim_id order by o.standing = 'current' desc, o.stated_on desc nulls last,
                                d.published_at desc nulls last, o.claim_id) as "against!"
               from current_figure_check k
               join disputed_quantity q on q.id = k.quantity_id
               join current_figure_check o on o.quantity_id = k.quantity_id and o.standing in ('current', 'disputed', 'unverified')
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
            bound: domain::figures::Bound::Exact,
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

        let before: chrono::DateTime<chrono::Utc> = sqlx::query_scalar("select now()")
            .fetch_one(&store.pool)
            .await
            .unwrap();
        let (q, rest) = decide(
            &RawQuantities { quantities: vec![] },
            &claims.iter().collect::<Vec<_>>(),
        );
        store.save_figures(1, 1, &q, &rest).await.unwrap();
        assert!(store.contested(&[1, 2]).await.unwrap().is_empty());
        let standing_at = |at| {
            sqlx::query_scalar::<_, Option<String>>(
                "select standing from figure_check_at($1) where claim_id = 2",
            )
            .bind(at)
            .fetch_one(&store.pool)
        };
        assert_eq!(
            standing_at(before).await.unwrap().as_deref(),
            Some("replaced")
        );
        assert_eq!(standing_at(chrono::Utc::now()).await.unwrap(), None);
        let superseded: i64 =
            sqlx::query_scalar("select count(*) from figure_check where supersedes_id is not null")
                .fetch_one(&store.pool)
                .await
                .unwrap();
        assert_eq!(superseded, 2);
    }

    #[sqlx::test]
    async fn agreeing_figures_are_told_as_their_span(pool: PgPool) {
        sqlx::raw_sql(
            "insert into company (name) values ('X');
             insert into metric (company_id, name, unit) values (1, 'flaws', 'count');
             insert into model_call (task, model, request, started_at) values ('t', 'm', '{}', now());
             insert into document (company_id, url, kind, content_hash, text) values (1, 'https://a.com/1', 'article', 'h', 'x');
             insert into extraction_run (company_id, model, purpose) values (1, 'm', 'main');
             insert into extraction (run_id, document_id, passage_method, passage_chars, rule_version)
             values (1, 1, 'whole', 1, 'v');
             insert into claim (extraction_id, document_id, company_id, statement, quote, claim_type,
                                subject_name, attributed_to, rule_version, metric_id, value, scale)
             values (1, 1, 1, 's', 'at least 1,326 flaws', 'event', 'X', 'X', 'v', 1, 1326, 'one'),
                    (1, 1, 1, 's', '1541 flaws', 'event', 'X', 'X', 'v', 1, 1541, 'one'),
                    (1, 1, 1, 's', 'more than 1.33 thousand flaws', 'event', 'X', 'X', 'v', 1, 1.33, 'thousand'),
                    (1, 1, 1, 's', 'more than 300 flaws', 'event', 'X', 'X', 'v', 1, 300, 'one');",
        )
        .execute(&pool)
        .await
        .unwrap();
        let store = Store::from_pool(pool);
        let claims = store.figures_to_compare(1).await.unwrap();
        let value = |claim_id, bound| RawValue {
            claim_id,
            high: None,
            bound,
            stated_on: None,
            replaces: None,
        };
        use domain::figures::Bound;
        let raw = RawQuantities {
            quantities: vec![RawQuantity {
                name: "flaws fixed".into(),
                values: vec![
                    value(1, Bound::AtLeast),
                    value(2, Bound::Exact),
                    value(3, Bound::AtLeast),
                    value(4, Bound::AtLeast),
                ],
            }],
        };
        let (q, rest) = decide(&raw, &claims.iter().collect::<Vec<_>>());
        store.save_figures(1, 1, &q, &rest).await.unwrap();
        assert!(store.contested(&[1, 2, 3, 4]).await.unwrap().is_empty());
        let spans = store.spans(&[2, 3, 4]).await.unwrap();
        let span = |id| spans.iter().find(|s| s.claim_id == id).unwrap();
        assert_eq!(
            (span(2).low, span(2).high, &span(2).claims[..]),
            (1326.0, 1541.0, &[1, 3][..])
        );
        // In the claim's own scale; 1,326 widens the span but is no other figure.
        assert_eq!(
            (span(3).low, span(3).high, &span(3).claims[..]),
            (1.326, 1.541, &[2][..])
        );
        // Far below the rest, "more than 300" agrees but is told as their span.
        assert_eq!(
            (span(4).low, span(4).high, &span(4).claims[..]),
            (1326.0, 1541.0, &[1, 3, 2][..])
        );
    }
}
