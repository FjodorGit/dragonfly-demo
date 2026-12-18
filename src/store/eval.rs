//! What the gold sets are drawn from, and the system's decisions they are scored against.

use std::collections::HashMap;

use chrono::{DateTime, Utc};

use super::{CompanyId, Store, others_forms};

/// One figure among others for the same quantity.
pub struct FigureRow {
    /// `q<disputed quantity>`, or `m<metric>:<period>` for figures the system never compared.
    pub case: String,
    pub quantity: String,
    pub claim: i64,
    pub site: String,
    pub published: Option<DateTime<Utc>>,
    pub value: f64,
    pub scale: Option<String>,
    pub unit: Option<String>,
    pub period: Option<String>,
    pub quote: String,
    pub url: String,
    /// About the company, its products, segments or subsidiaries.
    pub own_subject: bool,
}

pub struct Standing {
    pub claim: i64,
    pub live: bool,
    pub standing: Option<String>,
}

pub struct SourceRow {
    pub site: String,
    pub claims: i64,
    pub documents: i64,
    /// What the system's rules make of it today: own, social or outlet.
    pub baseline: String,
}

pub struct ExampleRow {
    pub site: String,
    pub title: Option<String>,
    pub quote: String,
    pub url: String,
}

impl Store {
    /// Every figure the system found in conflict with another, by the quantity it compared.
    pub async fn disputed_figures(&self, company: CompanyId) -> sqlx::Result<Vec<FigureRow>> {
        sqlx::query_as!(
            FigureRow,
            r#"select 'q' || dq.id as "case!", dq.name as "quantity!", c.id as claim,
                      coalesce(s.site, substring(d.url from '://(?:www\.)?([^/:]+)'), d.url) as "site!",
                      d.published_at as published, c.value::float8 as "value!", c.scale, c.unit,
                      c.period, c.quote, d.url,
                      (c.subject_name = co.name or exists (select 1 from entity en where en.company_id = co.id
                        and en.name = c.subject_name and en.relation in ('product', 'segment', 'subsidiary'))) as "own_subject!"
               from disputed_quantity dq
               join current_figure_check k on k.quantity_id = dq.id
               join claim c on c.id = k.claim_id
               join company co on co.id = c.company_id
               join document d on d.id = c.document_id
               left join source s on s.id = d.source_id
               where dq.company_id = $1
               order by dq.id, d.published_at nulls first, c.id"#,
            company
        )
        .fetch_all(&self.pool)
        .await
    }

    /// Live figures of one metric and period with differing values that no comparison put in
    /// conflict: where a missed conflict would be.
    pub async fn unflagged_figures(&self, company: CompanyId) -> sqlx::Result<Vec<FigureRow>> {
        sqlx::query_as!(
            FigureRow,
            r#"with f as (
                 select c.id, c.metric_id, lower(trim(c.period)) as p,
                        c.value * case c.scale when 'thousand' then 1e3 when 'million' then 1e6
                                               when 'billion' then 1e9 when 'trillion' then 1e12 else 1 end as v
                 from claim c join live_claim using (id)
                 where c.company_id = $1 and c.metric_id is not null and c.value is not null
                   and coalesce(trim(c.period), '') <> ''
                   and not exists (select 1 from current_figure_check k where k.claim_id = c.id and k.quantity_id is not null)),
               groups as (
                 select metric_id, p from f group by metric_id, p having count(distinct v) > 1)
               select 'm' || m.id || ':' || g.p as "case!", m.name || ', ' || g.p as "quantity!",
                      c.id as claim,
                      coalesce(s.site, substring(d.url from '://(?:www\.)?([^/:]+)'), d.url) as "site!",
                      d.published_at as published, c.value::float8 as "value!", c.scale, c.unit,
                      c.period, c.quote, d.url,
                      (c.subject_name = co.name or exists (select 1 from entity en where en.company_id = co.id
                        and en.name = c.subject_name and en.relation in ('product', 'segment', 'subsidiary'))) as "own_subject!"
               from groups g
               join f on f.metric_id = g.metric_id and f.p = g.p
               join claim c on c.id = f.id
               join company co on co.id = c.company_id
               join metric m on m.id = g.metric_id
               join document d on d.id = c.document_id
               left join source s on s.id = d.source_id
               order by m.id, g.p, d.published_at nulls first, c.id"#,
            company
        )
        .fetch_all(&self.pool)
        .await
    }

    /// The system's decision on each claim's figure now.
    /// Each live claim's figure as stated, in units.
    pub async fn stated(&self, claims: &[i64]) -> sqlx::Result<HashMap<i64, f64>> {
        let rows = sqlx::query!(
            r#"select c.id, (c.value * case c.scale when 'thousand' then 1e3 when 'million' then 1e6
                                                    when 'billion' then 1e9 when 'trillion' then 1e12
                                                    else 1 end)::float8 as "value!"
               from claim c join live_claim using (id)
               where c.id = any($1) and c.value is not null"#,
            claims
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|r| (r.id, r.value)).collect())
    }

    pub async fn standings(&self, claims: &[i64]) -> sqlx::Result<Vec<Standing>> {
        sqlx::query_as!(
            Standing,
            r#"select i.id as "claim!", l.id is not null as "live!", k.standing
               from unnest($1::bigint[]) as i(id)
               left join live_claim l on l.id = i.id
               left join current_figure_check k on k.claim_id = i.id"#,
            claims
        )
        .fetch_all(&self.pool)
        .await
    }

    /// Sites with live claims, most claims first, with what today's rules make of each.
    pub async fn source_rows(&self, company: CompanyId) -> sqlx::Result<Vec<SourceRow>> {
        sqlx::query_as!(
            SourceRow,
            r#"with c as (
                 select coalesce(s.site, substring(d.url from '://(?:www\.)?([^/:]+)'), d.url) as site,
                        c.id, d.id as document, d.kind,
                        coalesce(l.filing_cik = co.cik and regexp_replace(l.filing_form, '/A$', '') <> all($2),
                                 d.kind in ('annual_report', 'proxy_statement')) as own
                 from claim c join live_claim using (id)
                 join document d on d.id = c.document_id
                 join company co on co.id = c.company_id
                 left join lead l on l.id = d.lead_id
                 left join source s on s.id = d.source_id
                 where c.company_id = $1)
               select site as "site!", count(*) as "claims!", count(distinct document) as "documents!",
                      case when count(*) filter (where own) * 2 > count(*) then 'own'
                           when count(*) filter (where kind = 'post') * 2 > count(*) then 'social'
                           else 'outlet' end as "baseline!"
               from c group by site order by 2 desc, 1"#,
            company,
            &others_forms(),
        )
        .fetch_all(&self.pool)
        .await
    }

    /// Up to `per_site` claims from each site, from its most relevant documents.
    pub async fn source_examples(
        &self,
        company: CompanyId,
        sites: &[String],
        per_site: i64,
    ) -> sqlx::Result<Vec<ExampleRow>> {
        sqlx::query_as!(
            ExampleRow,
            r#"select site as "site!", title, quote as "quote!", url as "url!" from (
                 select *, row_number() over (partition by site order by relevance desc nulls last, id) as n
                 from (select distinct on (d.id)
                              coalesce(s.site, substring(d.url from '://(?:www\.)?([^/:]+)'), d.url) as site,
                              d.title, c.quote, d.url, c.id, e.general_relevance as relevance
                       from claim c join live_claim using (id)
                       join extraction e on e.id = c.extraction_id
                       join document d on d.id = c.document_id
                       left join source s on s.id = d.source_id
                       where c.company_id = $1
                       order by d.id, c.id) one_per_document) x
               where site = any($2) and n <= $3
               order by site, n"#,
            company,
            sites,
            per_site,
        )
        .fetch_all(&self.pool)
        .await
    }

    /// Every question the system proposed for the company, with code's verdict, oldest first.
    pub async fn question_proposals(&self, company: CompanyId) -> sqlx::Result<Vec<serde_json::Value>> {
        sqlx::query_scalar!(
            r#"select p as "proposal!" from decision d
               cross join lateral jsonb_array_elements(d.outcome->'proposals') p
               where d.company_id = $1 and d.kind = 'propose_questions'
               order by d.id"#,
            company,
        )
        .fetch_all(&self.pool)
        .await
    }
}
