//! What each site is measured as, and the kind of source it was judged to be.

use std::collections::HashMap;

use domain::tier::{Evidence, Tier, own_site};
use serde_json::Value;

use super::{CompanyId, Store};

pub struct NewTier<'a> {
    pub site: &'a str,
    pub tier: Tier,
    pub method: &'a str,
    pub reason: &'a str,
    pub evidence: Value,
    pub model_call: Option<i64>,
}

impl Store {
    /// The sites with live claims for the company, with what is measured about each; `only_new`
    /// leaves out those already judged under `rule_version`.
    pub async fn tier_evidence(
        &self,
        company: CompanyId,
        rule_version: &str,
        only_new: bool,
    ) -> sqlx::Result<Vec<Evidence>> {
        let rows = sqlx::query!(
            r#"with docs as (
                 select distinct d.id, coalesce(s.site, substring(d.url from '://(?:www\.)?([^/:]+)'), d.url) as site,
                        d.kind, d.published_at
                 from claim c join live_claim using (id)
                 join document d on d.id = c.document_id
                 left join source s on s.id = d.source_id
                 where c.company_id = $1),
               sites as (
                 select site, count(*) as documents, count(*) filter (where kind = 'post') as posts
                 from docs group by site),
               fetches as (
                 select s.site, count(*) as fetched,
                        count(*) filter (where h.host <> s.site) as redirected,
                        count(distinct h.host) filter (where h.host <> s.site) as redirect_hosts
                 from fetch_attempt f
                 join source s on s.id = f.source_id
                 cross join lateral (select substring(coalesce(f.final_url, f.url) from '://(?:www\.)?([^/:]+)') as host) h
                 where f.outcome = 'ok'
                 group by s.site),
               per_fact as (
                 select dc.site, cf.fact_id, min(dc.published_at) as first
                 from claim c join live_claim using (id)
                 join claim_fact cf on cf.claim_id = c.id
                 join docs dc on dc.id = c.document_id
                 where c.company_id = $1
                 group by dc.site, cf.fact_id),
               shared as (
                 select p.site, count(*) as shared_facts,
                        count(*) filter (where exists (select 1 from per_fact o
                                                       where o.fact_id = p.fact_id and o.site <> p.site
                                                         and o.first < p.first)) as repeated_facts
                 from per_fact p
                 where exists (select 1 from per_fact o where o.fact_id = p.fact_id and o.site <> p.site)
                 group by p.site)
               select s.site as "site!", s.documents as "documents!", s.posts as "posts!",
                      coalesce(f.fetched, 0) as "fetched!", coalesce(f.redirected, 0) as "redirected!",
                      coalesce(f.redirect_hosts, 0) as "redirect_hosts!",
                      coalesce(sh.shared_facts, 0) as "shared_facts!",
                      coalesce(sh.repeated_facts, 0) as "repeated_facts!"
               from sites s
               left join fetches f on f.site = s.site
               left join shared sh on sh.site = s.site
               where not $3 or not exists (select 1 from current_source_tier t
                                           where t.site = s.site and t.rule_version = $2)
               order by s.documents desc, s.site"#,
            company,
            rule_version,
            only_new,
        )
        .fetch_all(&self.pool)
        .await?;
        let sites: Vec<String> = rows.iter().map(|r| r.site.clone()).collect();
        let mut examples: HashMap<String, Vec<String>> = HashMap::new();
        for e in sqlx::query!(
            r#"select site as "site!", title, opening as "opening!" from (
                 select coalesce(s.site, substring(d.url from '://(?:www\.)?([^/:]+)'), d.url) as site,
                        d.title, left(regexp_replace(d.text, '\s+', ' ', 'g'), 240) as opening,
                        row_number() over (partition by coalesce(s.site, substring(d.url from '://(?:www\.)?([^/:]+)'), d.url)
                                           order by d.published_at desc nulls last, d.id) as n
                 from document d
                 left join source s on s.id = d.source_id
                 where exists (select 1 from claim c join live_claim using (id)
                               where c.document_id = d.id and c.company_id = $1)) x
               where site = any($2) and n <= 3"#,
            company,
            &sites,
        )
        .fetch_all(&self.pool)
        .await?
        {
            let title = e.title.unwrap_or_else(|| "untitled".into());
            examples
                .entry(e.site)
                .or_default()
                .push(format!("{title} | {}", e.opening));
        }
        Ok(rows
            .into_iter()
            .map(|r| Evidence {
                examples: examples.remove(&r.site).unwrap_or_default(),
                site: r.site,
                documents: r.documents,
                posts: r.posts,
                fetched: r.fetched,
                redirected: r.redirected,
                redirect_hosts: r.redirect_hosts,
                shared_facts: r.shared_facts,
                repeated_facts: r.repeated_facts,
            })
            .collect())
    }

    pub async fn save_tier(&self, t: &NewTier<'_>) -> sqlx::Result<()> {
        sqlx::query!(
            "insert into source_tier (site, tier, method, reason, evidence, model_call_id, rule_version)
             values ($1, $2, $3, $4, $5, $6, $7)",
            t.site,
            t.tier.as_str(),
            t.method,
            t.reason,
            t.evidence,
            t.model_call,
            domain::tier::RULE_VERSION,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Every judged site's kind for this company: its own sites are `own`.
    pub async fn tiers(&self, company: CompanyId) -> sqlx::Result<HashMap<String, Tier>> {
        let websites: Vec<String> = sqlx::query_scalar!(
            "select array(select unnest(websites)) as \"w!\" from company where id = $1",
            company
        )
        .fetch_one(&self.pool)
        .await?;
        let rows =
            sqlx::query!(r#"select site as "site!", tier as "tier!" from current_source_tier"#)
                .fetch_all(&self.pool)
                .await?;
        Ok(rows
            .into_iter()
            .filter_map(|r| {
                let tier = if own_site(&r.site, &websites) {
                    Tier::Own
                } else {
                    Tier::parse(&r.tier)?
                };
                Some((r.site, tier))
            })
            .collect())
    }
}
