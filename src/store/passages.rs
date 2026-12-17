//! Fetched documents and the names passage selection looks for.

use super::{CompanyId, Store, others_forms};

pub struct LeadDocument {
    pub id: i64,
    pub kind: String,
    pub filing_form: Option<String>,
    /// Written by the company itself, not only filed under its name.
    pub own: bool,
    pub filer: Option<String>,
    pub title: Option<String>,
    pub text: String,
}

impl Store {
    /// Documents fetched from the company's leads, oldest first.
    pub async fn lead_documents(&self, company: CompanyId) -> sqlx::Result<Vec<LeadDocument>> {
        let rows = sqlx::query!(
            r#"select d.id, d.kind, d.filing_form, d.title, d.text, case when regexp_replace(l.filing_form, '/A$', '') <> all($2) then l.filing_filer end as "filing_filer?",
                      coalesce(l.filing_cik = c.cik and regexp_replace(l.filing_form, '/A$', '') <> all($2),
                             d.kind in ('annual_report', 'proxy_statement')) as "own!"
             from document d
             left join lead l on l.id = d.lead_id
             join company c on c.id = d.company_id
             where d.company_id = $1
               and d.kind in ('article', 'post', 'filing', 'annual_report', 'proxy_statement')
             order by d.published_at nulls last, d.id"#,
            company,
            &others_forms(),
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| LeadDocument {
                id: r.id,
                kind: r.kind,
                filing_form: r.filing_form,
                own: r.own,
                filer: r.filing_filer,
                title: r.title,
                text: r.text,
            })
            .collect())
    }

    /// The company's names, aliases and tickers, and the names, aliases and search names of
    /// the entities news would mention it through.
    pub async fn passage_names(&self, company: CompanyId) -> sqlx::Result<Vec<String>> {
        sqlx::query_scalar!(
            r#"select distinct n as "n!" from (
                 select unnest(array[name] || aliases || tickers) as n from company where id = $1
                 union all
                 select unnest(array[name, search_name] || aliases) from entity
                 where company_id = $1 and relation in ('product', 'subsidiary', 'segment', 'executive',
                       'board_member', 'founder', 'competitor', 'partner')) names
             where n is not null and length(n) >= 3
             order by 1"#,
            company,
        )
        .fetch_all(&self.pool)
        .await
    }
}
