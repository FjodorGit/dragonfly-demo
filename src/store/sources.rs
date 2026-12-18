//! What the sources step decides from: refusals per site, useful documents per source and
//! company, the standing each has now. Every change is a new `source_event`.

use chrono::{DateTime, Utc};

use super::{CompanyId, Store};

pub struct SiteHealth {
    pub source: i64,
    pub site: String,
    pub refusals: i64,
    pub refused_days: i64,
    pub last_refusal: Option<DateTime<Utc>>,
    pub outcomes: Vec<String>,
    /// healthy or demoted, if it ever changed.
    pub state: Option<String>,
    pub retry_at: Option<DateTime<Utc>>,
}

pub struct SourceUse {
    pub source: i64,
    pub site: String,
    /// When each document with an original claim that helps answer a question was stored.
    pub useful: Vec<DateTime<Utc>>,
    pub tier: Option<String>,
    /// followed or quiet, and since when.
    pub state: Option<String>,
    pub since: Option<DateTime<Utc>>,
}

/// A followed source and its feed.
pub struct Polled {
    pub source: i64,
    pub site: String,
    pub feed_url: Option<String>,
    pub feed_checked_at: Option<DateTime<Utc>>,
}

pub struct NewEvent<'a> {
    pub source: i64,
    pub company: Option<CompanyId>,
    pub state: &'a str,
    pub reason: &'a str,
    pub retry_at: Option<DateTime<Utc>>,
}

impl Store {
    /// Every site that was refused since its last readable page, or was ever demoted.
    pub async fn site_health(&self) -> sqlx::Result<Vec<SiteHealth>> {
        sqlx::query_as!(
            SiteHealth,
            r#"select s.id as source, s.site, coalesce(r.refusals, 0) as "refusals!",
                      coalesce(r.refused_days, 0) as "refused_days!", r.last_refusal,
                      coalesce(r.outcomes, '{}') as "outcomes!", st.state as "state?", st.retry_at
               from source s
               left join site_refusals r on r.source_id = s.id
               left join source_standing st on st.source_id = s.id and st.company_id is null
               where r.source_id is not null or st.state is not null
               order by s.id"#
        )
        .fetch_all(&self.pool)
        .await
    }

    /// Per source: the documents with a claim that helps answer one of the company's questions
    /// and that no other site reported earlier, with the standing it has now.
    pub async fn source_use(&self, company: CompanyId) -> sqlx::Result<Vec<SourceUse>> {
        sqlx::query_as!(
            SourceUse,
            r#"with useful as (
                 select distinct d.source_id, d.id, d.fetched_at
                 from claim c
                 join live_claim l on l.id = c.id
                 join document d on d.id = c.document_id
                 left join claim_fact cf on cf.claim_id = c.id
                 where c.company_id = $1 and d.source_id is not null
                   and exists (select 1 from claim_subquestion cs where cs.claim_id = c.id and cs.helps)
                   and not exists (
                     select 1 from claim_fact rf
                     join live_claim ol on ol.id = rf.claim_id
                     join claim oc on oc.id = rf.claim_id
                     join document od on od.id = oc.document_id
                     where rf.fact_id = cf.fact_id and od.source_id is distinct from d.source_id
                       and coalesce(od.published_at, od.fetched_at) < coalesce(d.published_at, d.fetched_at)))
               select s.id as source, s.site,
                      coalesce(array_agg(u.fetched_at order by u.fetched_at) filter (where u.id is not null),
                               '{}') as "useful!",
                      (select t.tier from current_source_tier t where t.site = s.site) as tier,
                      st.state as "state?", st.created_at as "since?"
               from source s
               left join useful u on u.source_id = s.id
               left join source_standing st on st.source_id = s.id and st.company_id = $1
               where u.id is not null or st.state is not null
               group by s.id, s.site, st.state, st.created_at
               order by s.id"#,
            company
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn add_source_event(&self, e: &NewEvent<'_>) -> sqlx::Result<()> {
        sqlx::query!(
            "insert into source_event (source_id, company_id, state, reason, retry_at, rule_version)
             values ($1, $2, $3, $4, $5, $6)",
            e.source,
            e.company,
            e.state,
            e.reason,
            e.retry_at,
            domain::sources::RULE_VERSION,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The sources the company follows, with their feed if one was found.
    pub async fn followed_sources(&self, company: CompanyId) -> sqlx::Result<Vec<Polled>> {
        sqlx::query_as!(
            Polled,
            r#"select s.id as source, s.site, s.feed_url, s.feed_checked_at
               from source_standing st join source s on s.id = st.source_id
               where st.company_id = $1 and st.state = 'followed'
               order by s.id"#,
            company
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn set_feed(&self, source: i64, feed: Option<&str>) -> sqlx::Result<()> {
        sqlx::query!(
            "update source set feed_url = $2, feed_checked_at = now() where id = $1",
            source,
            feed
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Polls exactly the feeds of the sources the company follows. Returns (started, stopped).
    pub async fn sync_feed_queries(&self, company: CompanyId) -> sqlx::Result<(u64, u64)> {
        let mut tx = self.pool.begin().await?;
        let stopped = sqlx::query!(
            "update search_query q set active = false
             where q.company_id = $1 and q.entry_point = 'feed' and q.active
               and not exists (select 1 from source s join source_standing st on st.source_id = s.id
                               where s.feed_url = q.phrase and st.company_id = $1 and st.state = 'followed')",
            company
        )
        .execute(&mut *tx)
        .await?
        .rows_affected();
        let started = sqlx::query!(
            "insert into search_query (company_id, entry_point, phrase)
             select $1, 'feed', s.feed_url
             from source s join source_standing st on st.source_id = s.id
             where st.company_id = $1 and st.state = 'followed' and s.feed_url is not null
             on conflict (company_id, entry_point, phrase) do update set active = true
             where not search_query.active",
            company
        )
        .execute(&mut *tx)
        .await?
        .rows_affected();
        tx.commit().await?;
        Ok((started, stopped))
    }

    /// What an item in a followed source's feed must name: the company's names and tickers.
    /// Product and subsidiary names include common words (Office, Exchange, Surface).
    pub async fn feed_names(&self, company: CompanyId) -> sqlx::Result<Vec<String>> {
        sqlx::query_scalar!(
            r#"select distinct n as "n!" from (
                 select unnest(array[name] || aliases || tickers) as n from company where id = $1) names
               where length(n) >= 3 and n ~ '[[:alpha:]]'
               order by 1"#,
            company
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
    async fn the_original_reporter_is_followed_and_its_feed_polled_until_quiet(pool: PgPool) {
        sqlx::raw_sql(
            "insert into company (name) values ('X');
             insert into question (company_id, text, origin) values (1, 'A?', 'user');
             insert into model_call (task, model, request, started_at) values ('t', 'm', '{}', now());
             insert into subquestion (question_id, position, text, model_call_id, rule_version)
             values (1, 1, 'A?', 1, 'v');
             insert into source (site) values ('heise.de'), ('copy.com');
             insert into document (company_id, url, kind, content_hash, text, source_id, published_at)
             select 1, 'https://d.com/' || n, 'article', 'h', 'x', case when n <= 2 then 1 else 2 end,
                    now() - (10 - n) * interval '1 day'
             from generate_series(1, 4) n;
             insert into extraction_run (company_id, model, purpose) values (1, 'm', 'main');
             insert into extraction (run_id, document_id, passage_method, passage_chars, rule_version)
             select 1, n, 'whole', 1, 'v' from generate_series(1, 4) n;
             insert into claim (extraction_id, document_id, company_id, statement, quote, claim_type,
                                subject_name, attributed_to, rule_version)
             select n, n, 1, 's', 'q', 'event', 'X', 'X', 'v' from generate_series(1, 4) n;
             insert into fact (company_id, statement) values (1, 'f'), (1, 'g');
             insert into claim_fact (claim_id, fact_id, origin, rule_version)
             values (1, 1, 'X', 'v'), (2, 2, 'X', 'v'), (3, 1, 'X', 'v'), (4, 2, 'X', 'v');
             insert into claim_subquestion (claim_id, subquestion_id, helps, model_call_id, rule_version)
             select n, 1, true, 1, 'v' from generate_series(1, 4) n;",
        )
        .execute(&pool)
        .await
        .unwrap();
        let store = Store::from_pool(pool);
        let uses = store.source_use(1).await.unwrap();
        assert_eq!(
            uses.len(),
            1,
            "copy.com only repeats what heise.de reported first"
        );
        assert_eq!(
            (uses[0].site.as_str(), uses[0].useful.len()),
            ("heise.de", 2)
        );

        let event = |state| NewEvent {
            source: 1,
            company: Some(1),
            state,
            reason: "r",
            retry_at: None,
        };
        store.add_source_event(&event("followed")).await.unwrap();
        store
            .set_feed(1, Some("https://heise.de/rss"))
            .await
            .unwrap();
        assert_eq!(store.followed_sources(1).await.unwrap().len(), 1);
        assert_eq!(store.sync_feed_queries(1).await.unwrap(), (1, 0));
        assert_eq!(store.sync_feed_queries(1).await.unwrap(), (0, 0));
        store.save_plan(1, &[]).await.unwrap();
        let feeds = store.active_queries(Some(1)).await.unwrap();
        assert_eq!(feeds[0].phrase, "https://heise.de/rss");

        store.add_source_event(&event("quiet")).await.unwrap();
        assert_eq!(store.sync_feed_queries(1).await.unwrap(), (0, 1));
        assert!(store.active_queries(Some(1)).await.unwrap().is_empty());
    }
}
