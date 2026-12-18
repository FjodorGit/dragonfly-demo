//! Fetched documents and the names passage selection looks for.

use super::{CompanyId, Store};

impl Store {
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
