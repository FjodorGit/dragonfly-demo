//! Postgres access. Plain queries, no decision logic.

use chrono::{DateTime, Utc};
use domain::entity::CompanyProfile;
use domain::lead::{EntryPoint, Lead};
use domain::plan::PlannedQuery;
use sqlx::postgres::PgPoolOptions;
use sqlx::{Connection, PgConnection, PgPool};
use url::Url;

use crate::sources::http::Page;

pub mod activity;
pub mod analysis;
pub mod claims;
pub mod document;
pub mod eval;
pub mod facts;
pub mod fetch;
pub mod figures;
pub mod model;
pub mod passages;
pub mod people;
pub mod primer;
pub mod questions;
pub mod resolution;
pub mod screen;
pub mod sources;
pub mod story;
pub mod subquestions;
pub mod tiers;
pub mod tools;

pub type CompanyId = i64;
pub type QueryId = i64;
pub type RunId = i64;

#[derive(Clone)]
pub struct Store {
    pool: PgPool,
}

#[derive(Debug, Clone)]
pub struct StoredQuery {
    pub id: QueryId,
    pub company: CompanyId,
    pub entry_point: EntryPoint,
    pub phrase: String,
    pub last_success_at: Option<DateTime<Utc>>,
}

/// A lead as returned, plus the canonical URL that identifies it.
pub struct KeyedLead {
    pub key: Url,
    pub lead: Lead,
}

pub struct FinishedRun {
    pub run_id: RunId,
    pub query_id: QueryId,
    pub started_at: DateTime<Utc>,
    pub pages: Vec<Page>,
    pub missed: Option<String>,
    /// Leads in the order the entry point ranked them, or the error.
    pub result: Result<Vec<KeyedLead>, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunCounts {
    pub found: i32,
    pub new: i32,
}

/// Forms someone else wrote about the company, as a query parameter. EDGAR names the company as
/// their filer too, so that name says nothing.
fn others_forms() -> Vec<String> {
    domain::passages::OTHERS_FORMS
        .iter()
        .map(|f| f.to_string())
        .collect()
}

/// The lock `run` holds from start to end, so the interface can tell one is going.
pub const RUN_LOCK: &str = "run";

/// Held while a job runs; dropping it closes the session and releases the advisory lock.
pub struct JobLock {
    _conn: sqlx::PgConnection,
}

impl Store {
    pub async fn connect(url: &str) -> sqlx::Result<Store> {
        let pool = PgPoolOptions::new().max_connections(5).connect(url).await?;
        Ok(Store { pool })
    }

    #[cfg(test)]
    pub fn from_pool(pool: PgPool) -> Store {
        Store { pool }
    }

    pub async fn migrate(&self) -> Result<(), sqlx::migrate::MigrateError> {
        sqlx::migrate!().run(&self.pool).await
    }

    /// Finds the company by wikidata_id, then by cik; updates or inserts it.
    /// Related entities are added, never removed.
    pub async fn save_company(&self, profile: &CompanyProfile) -> sqlx::Result<CompanyId> {
        let cik = profile.cik.map(|c| c as i64);
        let websites: Vec<String> = profile.websites.iter().map(|u| u.to_string()).collect();
        let mut tx = self.pool.begin().await?;

        let mut id = match &profile.wikidata_id {
            Some(w) => {
                sqlx::query_scalar!("select id from company where wikidata_id = $1", w)
                    .fetch_optional(&mut *tx)
                    .await?
            }
            None => None,
        };
        if let (None, Some(c)) = (id, cik) {
            id = sqlx::query_scalar!("select id from company where cik = $1", c)
                .fetch_optional(&mut *tx)
                .await?;
        }

        let id = match id {
            Some(id) => {
                sqlx::query!(
                    "update company set name = $2, cik = coalesce(cik, $3), wikidata_id = coalesce(wikidata_id, $4),
                     aliases = $5, tickers = $6, websites = $7, updated_at = now() where id = $1",
                    id,
                    profile.name,
                    cik,
                    profile.wikidata_id,
                    &profile.aliases,
                    &profile.tickers,
                    &websites,
                )
                .execute(&mut *tx)
                .await?;
                id
            }
            None => {
                sqlx::query_scalar!(
                    "insert into company (name, wikidata_id, cik, aliases, tickers, websites)
                     values ($1, $2, $3, $4, $5, $6) returning id",
                    profile.name,
                    profile.wikidata_id,
                    cik,
                    &profile.aliases,
                    &profile.tickers,
                    &websites,
                )
                .fetch_one(&mut *tx)
                .await?
            }
        };

        for r in &profile.related {
            sqlx::query!(
                "insert into entity (company_id, name, relation, wikidata_id, description, sitelinks, origin)
                 values ($1, $2, $3, $4, $5, $6, 'wikidata')
                 on conflict (company_id, relation, name) do update
                 set description = excluded.description, sitelinks = excluded.sitelinks",
                id,
                r.name,
                r.relation.as_str(),
                r.wikidata_id,
                r.description,
                r.sitelinks as i32,
            )
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(id)
    }

    /// Makes the company's active searches exactly `plan`; feeds are kept. Queries no longer
    /// planned are deactivated, never deleted, so their runs and cursors stay. Returns how many are new.
    pub async fn save_plan(&self, company: CompanyId, plan: &[PlannedQuery]) -> sqlx::Result<u64> {
        let mut tx = self.pool.begin().await?;
        sqlx::query!(
            "update search_query set active = false where company_id = $1 and entry_point <> 'feed'",
            company
        )
        .execute(&mut *tx)
        .await?;
        let mut added = 0;
        for q in plan {
            let entity_id = match &q.entity {
                Some((relation, name)) => sqlx::query_scalar!(
                    "select id from entity where company_id = $1 and relation = $2 and name = $3",
                    company,
                    relation.as_str(),
                    name,
                )
                .fetch_optional(&mut *tx)
                .await?,
                None => None,
            };
            let inserted = sqlx::query_scalar!(
                r#"insert into search_query (company_id, entity_id, entry_point, phrase)
                 values ($1, $2, $3, $4)
                 on conflict (company_id, entry_point, phrase) do update
                 set active = true, entity_id = coalesce(excluded.entity_id, search_query.entity_id)
                 returning (xmax = 0) as "inserted!""#,
                company,
                entity_id,
                q.entry_point.as_str(),
                q.phrase,
            )
            .fetch_one(&mut *tx)
            .await?;
            added += u64::from(inserted);
        }
        tx.commit().await?;
        Ok(added)
    }

    /// Active queries, for one company or all, ordered by entry point then id.
    pub async fn active_queries(
        &self,
        company: Option<CompanyId>,
    ) -> sqlx::Result<Vec<StoredQuery>> {
        let rows = sqlx::query!(
            "select id, company_id, entry_point, phrase, last_success_at from search_query
             where active and ($1::bigint is null or company_id = $1) order by entry_point, id",
            company,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .filter_map(|r| {
                let Some(entry_point) = EntryPoint::parse(&r.entry_point) else {
                    tracing::warn!(query_id = r.id, entry_point = %r.entry_point, "unknown entry point");
                    return None;
                };
                Some(StoredQuery {
                    id: r.id,
                    company: r.company_id,
                    entry_point,
                    phrase: r.phrase,
                    last_success_at: r.last_success_at,
                })
            })
            .collect())
    }

    pub async fn start_run(
        &self,
        query: QueryId,
        since: Option<DateTime<Utc>>,
        started_at: DateTime<Utc>,
    ) -> sqlx::Result<RunId> {
        sqlx::query_scalar!(
            "insert into entry_run (search_query_id, since, started_at, status)
             values ($1, $2, $3, 'running') returning id",
            query,
            since,
            started_at,
        )
        .fetch_one(&self.pool)
        .await
    }

    /// One transaction: raw pages, leads and sightings, run status and counts.
    /// The query's cursor moves to `started_at` only on success.
    pub async fn finish_run(&self, run: FinishedRun) -> sqlx::Result<RunCounts> {
        let mut tx = self.pool.begin().await?;

        let (urls, bodies): (Vec<_>, Vec<_>) =
            run.pages.into_iter().map(|p| (p.url, p.body)).unzip();
        sqlx::query!(
            "insert into raw_page (entry_run_id, url, body)
             select $1, url, body from unnest($2::text[], $3::text[]) as t(url, body)",
            run.run_id,
            &urls,
            &bodies,
        )
        .execute(&mut *tx)
        .await?;

        let mut counts = RunCounts { found: 0, new: 0 };
        let mut seen = std::collections::HashSet::new();
        let mut error = None;
        match &run.result {
            Ok(leads) => {
                // Sorted by key so concurrent runs lock lead rows in the same order.
                let mut ordered: Vec<_> = leads.iter().enumerate().collect();
                ordered.sort_by(|a, b| a.1.key.as_str().cmp(b.1.key.as_str()));
                for (rank, k) in ordered {
                    let l = &k.lead;
                    let f = l.filing.as_ref();
                    // A Google News link resolved earlier leads straight to the publisher's lead.
                    let resolved = if l.url.host_str() == Some("news.google.com") {
                        sqlx::query!(
                            "select lead_id, url from lead_sighting where via = $1 order by id limit 1",
                            l.url.as_str(),
                        )
                        .fetch_optional(&mut *tx)
                        .await?
                    } else {
                        None
                    };
                    if let Some(r) = resolved {
                        sqlx::query!(
                            "insert into lead_sighting (lead_id, entry_run_id, url, via, engagement, rank)
                             values ($1, $2, $3, $4, $5, $6) on conflict do nothing",
                            r.lead_id,
                            run.run_id,
                            r.url,
                            l.url.as_str(),
                            l.engagement.map(|e| e as i32),
                            rank as i32,
                        )
                        .execute(&mut *tx)
                        .await?;
                        if seen.insert(r.lead_id) {
                            counts.found += 1;
                        }
                        continue;
                    }
                    let inserted = sqlx::query_scalar!(
                        "insert into lead (url, site, title, snippet, publisher, author, language, published_at,
                            filing_cik, filing_filer, filing_accession, filing_form, filing_filed, filing_period)
                         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)
                         on conflict (url) do nothing returning id",
                        k.key.as_str(),
                        l.site,
                        l.title,
                        l.snippet,
                        l.publisher,
                        l.author,
                        l.language,
                        l.published_at,
                        f.map(|f| f.cik as i64),
                        f.map(|f| f.filer.as_str()),
                        f.map(|f| f.accession.as_str()),
                        f.map(|f| f.form.as_str()),
                        f.map(|f| f.filed),
                        f.and_then(|f| f.period),
                    )
                    .fetch_optional(&mut *tx)
                    .await?;
                    let lead_id = match inserted {
                        Some(id) => id,
                        None => {
                            sqlx::query_scalar!(
                                "select id from lead where url = $1",
                                k.key.as_str()
                            )
                            .fetch_one(&mut *tx)
                            .await?
                        }
                    };
                    let sighted = sqlx::query!(
                        "insert into lead_sighting (lead_id, entry_run_id, url, via, engagement, rank)
                         values ($1, $2, $3, $4, $5, $6) on conflict do nothing",
                        lead_id,
                        run.run_id,
                        l.url.as_str(),
                        l.via.as_ref().map(|u| u.as_str()),
                        l.engagement.map(|e| e as i32),
                        rank as i32,
                    )
                    .execute(&mut *tx)
                    .await?
                    .rows_affected();
                    if sighted > 0 && seen.insert(lead_id) {
                        counts.found += 1;
                        if inserted.is_some() {
                            counts.new += 1;
                        }
                    }
                }
            }
            Err(e) => error = Some(e.as_str()),
        }

        sqlx::query!(
            "update entry_run set finished_at = now(), status = $2, leads_found = $3, leads_new = $4, error = $5, missed = $6
             where id = $1",
            run.run_id,
            if error.is_none() { "ok" } else { "error" },
            counts.found,
            counts.new,
            error,
            run.missed,
        )
        .execute(&mut *tx)
        .await?;

        if error.is_none() {
            sqlx::query!(
                "update search_query set last_success_at = $2 where id = $1",
                run.query_id,
                run.started_at,
            )
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(counts)
    }

    /// Marks runs left `running` by a crashed job as failed. Call only while holding the job lock.
    pub async fn close_abandoned_runs(&self) -> sqlx::Result<u64> {
        let done = sqlx::query!(
            "update entry_run set status = 'error', error = 'abandoned', finished_at = now()
             where status = 'running'"
        )
        .execute(&self.pool)
        .await?;
        Ok(done.rows_affected())
    }

    pub async fn start_job(&self) -> sqlx::Result<i64> {
        sqlx::query_scalar!("insert into job_run default values returning id")
            .fetch_one(&self.pool)
            .await
    }

    /// Runs a crash left open stay without `finished_at`.
    pub async fn finish_job(
        &self,
        id: i64,
        failed: &[String],
        error: Option<&str>,
    ) -> sqlx::Result<()> {
        sqlx::query!(
            "update job_run set finished_at = now(), failed = $2, error = $3 where id = $1",
            id,
            failed,
            error,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// None when another job holds the lock.
    pub async fn try_lock(&self, name: &str) -> sqlx::Result<Option<JobLock>> {
        let mut conn = PgConnection::connect_with(&self.pool.connect_options()).await?;
        let locked = sqlx::query_scalar!("select pg_try_advisory_lock(hashtext($1))", name)
            .fetch_one(&mut conn)
            .await?;
        Ok(locked.unwrap_or(false).then_some(JobLock { _conn: conn }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, NaiveDate};
    use domain::entity::{RelatedEntity, Relation};
    use domain::lead::FilingRef;

    fn profile(aliases: &[&str]) -> CompanyProfile {
        CompanyProfile {
            name: "Microsoft".into(),
            aliases: aliases.iter().map(|s| s.to_string()).collect(),
            wikidata_id: Some("Q2283".into()),
            cik: Some(789019),
            tickers: vec!["MSFT".into()],
            websites: vec![Url::parse("https://microsoft.com/").unwrap()],
            related: vec![
                RelatedEntity {
                    name: "GitHub".into(),
                    relation: Relation::Subsidiary,
                    wikidata_id: None,
                    description: None,
                    sitelinks: 0,
                },
                RelatedEntity {
                    name: "Azure".into(),
                    relation: Relation::Product,
                    wikidata_id: Some("Q1".into()),
                    description: None,
                    sitelinks: 0,
                },
            ],
        }
    }

    fn pq(ep: EntryPoint, phrase: &str, entity: Option<(Relation, &str)>) -> PlannedQuery {
        PlannedQuery {
            entry_point: ep,
            phrase: phrase.into(),
            entity: entity.map(|(r, n)| (r, n.into())),
        }
    }

    fn now_us() -> DateTime<Utc> {
        DateTime::from_timestamp_micros(Utc::now().timestamp_micros()).unwrap()
    }

    fn keyed(url: &str) -> KeyedLead {
        let url = Url::parse(url).unwrap();
        KeyedLead {
            key: url.clone(),
            lead: Lead::new(EntryPoint::Gdelt, url),
        }
    }

    async fn one_query(store: &Store) -> QueryId {
        let c = store.save_company(&profile(&[])).await.unwrap();
        store
            .save_plan(c, &[pq(EntryPoint::Gdelt, "Microsoft", None)])
            .await
            .unwrap();
        store.active_queries(None).await.unwrap()[0].id
    }

    async fn run(
        store: &Store,
        q: QueryId,
        at: DateTime<Utc>,
        result: Result<Vec<KeyedLead>, String>,
    ) -> RunCounts {
        let run_id = store.start_run(q, None, at).await.unwrap();
        let pages = vec![Page {
            url: "https://api/x".into(),
            body: "raw".into(),
        }];
        store
            .finish_run(FinishedRun {
                run_id,
                query_id: q,
                started_at: at,
                pages,
                missed: None,
                result,
            })
            .await
            .unwrap()
    }

    #[sqlx::test]
    async fn save_company_is_idempotent(pool: PgPool) {
        let store = Store::from_pool(pool.clone());
        let a = store.save_company(&profile(&["MS"])).await.unwrap();
        let b = store.save_company(&profile(&["MS", "Msft"])).await.unwrap();
        assert_eq!(a, b);
        let entities = sqlx::query_scalar!("select count(*) from entity")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(entities, Some(2));
        let aliases = sqlx::query_scalar!("select aliases from company where id = $1", a)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(aliases, ["MS", "Msft"]);
    }

    #[sqlx::test]
    async fn company_lookup_is_literal_and_prefers_ids(pool: PgPool) {
        sqlx::raw_sql("insert into company (name) values ('Alpha'), ('Alpha Beta'), ('1')")
            .execute(&pool)
            .await
            .unwrap();
        let store = Store::from_pool(pool);
        for query in [" ", "_", "%"] {
            assert!(store.find_companies(query).await.unwrap().is_empty());
        }
        for query in ["1", " alpha "] {
            let matches = store.find_companies(query).await.unwrap();
            assert_eq!(matches.len(), 1);
            assert_eq!(matches[0].id, 1);
        }
        assert_eq!(store.find_companies("pha").await.unwrap().len(), 2);
    }

    #[sqlx::test]
    async fn shared_leads_have_independent_readings_and_respect_rescreens(pool: PgPool) {
        let store = Store::from_pool(pool.clone());
        let q = one_query(&store).await;
        run(&store, q, now_us(), Ok(vec![keyed("https://a.com/1")])).await;
        let execute = |sql: &'static str| sqlx::raw_sql(sql).execute(&pool);
        execute("insert into company (name) values ('Y'), ('Z');
                 insert into story (company_id, title) values (1, 'a'), (2, 'a');
                 insert into lead_story (lead_id, story_id, method, rule_version)
                 values (1, 1, 'headline', 'v'), (1, 2, 'headline', 'v');
                 insert into lead_screen (lead_id, company_id, method, verdict, rule_version, reason)
                 values (1, 1, 'rule', 'follow', 'v', 'r'), (1, 2, 'rule', 'follow', 'v', 'r'), (1, 2, 'rule', 'skip', 'v', 'r');")
            .await.unwrap();
        assert_eq!(store.fetch_members(1).await.unwrap().len(), 1);
        assert!(store.fetch_members(2).await.unwrap().is_empty());
        assert!(store.story_relevance(2).await.unwrap().is_empty());
        execute("insert into document (company_id, lead_id, url, kind, content_hash, text)
                 values (1, 1, 'https://a.com/1', 'article', 'h', 'x');
                 insert into extraction_run (company_id, model, purpose) values (1, 'm', 'main'), (2, 'm', 'main');
                 insert into extraction (run_id, document_id, passage_method, passage_chars, rule_version, summary)
                 values (1, 1, 'whole', 1, 'old', 'first');")
            .await.unwrap();
        assert!(store.extract_candidates(2, None).await.unwrap().is_empty());
        execute(
            "insert into lead_screen (lead_id, company_id, method, verdict, rule_version, reason)
                 values (1, 2, 'rule', 'follow', 'v', 'r');",
        )
        .await
        .unwrap();
        assert!(store.fetch_members(2).await.unwrap().is_empty());
        assert_eq!(
            store.extract_candidates(2, Some(true)).await.unwrap().len(),
            1
        );
        assert!(
            store
                .extract_candidates(1, Some(true))
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            store
                .extract_candidates(1, Some(false))
                .await
                .unwrap()
                .len(),
            1
        );
        execute("insert into extraction (run_id, document_id, passage_method, passage_chars, rule_version, summary)
                 values (2, 1, 'whole', 1, 'old', 'second');
                 insert into claim (extraction_id, document_id, company_id, statement, quote, claim_type,
                                    subject_name, attributed_to, rule_version)
                 select n, 1, n, 's', 'q', 'event', 'x', 'x', 'v' from generate_series(1, 2) n;")
            .await.unwrap();
        for (id, summary) in [(1, "first"), (2, "second")] {
            assert_eq!(store.reading(id).await.unwrap().claims, 1);
            let doc = store.document_row(id, 1).await.unwrap().unwrap();
            assert_eq!(doc.summary.as_deref(), Some(summary));
        }
        assert!(store.document_row(3, 1).await.unwrap().is_none());
    }

    #[sqlx::test]
    async fn save_plan_is_idempotent_and_links_entities(pool: PgPool) {
        let store = Store::from_pool(pool.clone());
        let c = store.save_company(&profile(&[])).await.unwrap();
        let plan = vec![
            pq(EntryPoint::Gdelt, "Microsoft", None),
            pq(
                EntryPoint::GoogleNews,
                "GitHub",
                Some((Relation::Subsidiary, "GitHub")),
            ),
        ];
        assert_eq!(store.save_plan(c, &plan).await.unwrap(), 2);
        assert_eq!(store.save_plan(c, &plan).await.unwrap(), 0);
        let linked =
            sqlx::query_scalar!("select entity_id from search_query where phrase = 'GitHub'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(linked.is_some());
        let unlinked =
            sqlx::query_scalar!("select entity_id from search_query where phrase = 'Microsoft'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(unlinked.is_none());
    }

    #[sqlx::test]
    async fn save_plan_deactivates_dropped_and_revives_returning(pool: PgPool) {
        let store = Store::from_pool(pool);
        let c = store.save_company(&profile(&[])).await.unwrap();
        let a = pq(EntryPoint::Gdelt, "Microsoft", None);
        let b = pq(EntryPoint::HackerNews, "Microsoft Azure", None);
        store.save_plan(c, &[a.clone(), b.clone()]).await.unwrap();
        store.save_plan(c, std::slice::from_ref(&a)).await.unwrap();
        let active: Vec<String> = store
            .active_queries(Some(c))
            .await
            .unwrap()
            .into_iter()
            .map(|q| q.phrase)
            .collect();
        assert_eq!(active, ["Microsoft"]);
        assert_eq!(store.save_plan(c, &[a, b]).await.unwrap(), 0);
        assert_eq!(store.active_queries(Some(c)).await.unwrap().len(), 2);
    }

    #[sqlx::test]
    async fn finish_run_counts_and_cursor(pool: PgPool) {
        let store = Store::from_pool(pool.clone());
        let q = one_query(&store).await;
        let t1 = now_us() - Duration::hours(2);
        let t2 = now_us() - Duration::hours(1);

        let first = run(
            &store,
            q,
            t1,
            Ok(vec![
                keyed("https://a.com/1"),
                keyed("https://a.com/2"),
                keyed("https://a.com/1"),
            ]),
        )
        .await;
        assert_eq!(first, RunCounts { found: 2, new: 2 });
        assert_eq!(
            store.active_queries(None).await.unwrap()[0].last_success_at,
            Some(t1)
        );

        let second = run(
            &store,
            q,
            t2,
            Ok(vec![keyed("https://a.com/2"), keyed("https://a.com/3")]),
        )
        .await;
        assert_eq!(second, RunCounts { found: 2, new: 1 });
        assert_eq!(
            store.active_queries(None).await.unwrap()[0].last_success_at,
            Some(t2)
        );

        let sightings = sqlx::query_scalar!(
            "select count(*) from lead_sighting s join lead l on l.id = s.lead_id where l.url = 'https://a.com/2'"
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(sightings, Some(2));
    }

    #[sqlx::test]
    async fn resolved_google_lead_is_an_ordinary_lead(pool: PgPool) {
        let store = Store::from_pool(pool.clone());
        let q = one_query(&store).await;
        let google = "https://news.google.com/rss/articles/CBMiX?oc=5";
        let other = "https://news.google.com/rss/articles/CBMiY?oc=5";
        let article = Url::parse("https://www.a.com/1").unwrap();
        run(&store, q, now_us(), Ok(vec![keyed(google), keyed(other)])).await;
        let ids = sqlx::query_scalar!("select id from lead order by url")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert_eq!(store.resolve_lead(ids[0], &article).await.unwrap(), ids[0]);
        // Both links lead to one article, so the second lead joins the first.
        assert_eq!(store.resolve_lead(ids[1], &article).await.unwrap(), ids[0]);

        let again = run(&store, q, now_us(), Ok(vec![keyed(google), keyed(other)])).await;
        assert_eq!(again, RunCounts { found: 1, new: 0 });
        let leads = sqlx::query!("select url, site from lead")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert_eq!(leads.len(), 1);
        assert_eq!(leads[0].url, "https://a.com/1");
        assert_eq!(leads[0].site.as_deref(), Some("a.com"));
        let sightings = sqlx::query!("select url, via from lead_sighting")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert_eq!(sightings.len(), 4);
        assert!(sightings.iter().all(|s| s.url == "https://www.a.com/1"
            && s.via.as_deref().is_some_and(|v| v == google || v == other)));
    }

    #[sqlx::test]
    async fn failed_run_keeps_pages_and_cursor(pool: PgPool) {
        let store = Store::from_pool(pool.clone());
        let q = one_query(&store).await;
        let t1 = now_us() - Duration::hours(2);
        run(&store, q, t1, Ok(vec![])).await;
        let counts = run(&store, q, Utc::now(), Err("boom".into())).await;
        assert_eq!(counts, RunCounts { found: 0, new: 0 });

        assert_eq!(
            store.active_queries(None).await.unwrap()[0].last_success_at,
            Some(t1)
        );
        let row = sqlx::query!("select status, error from entry_run where status = 'error'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(row.error.as_deref(), Some("boom"));
        let pages = sqlx::query_scalar!("select count(*) from raw_page")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(pages, Some(2));
    }

    #[sqlx::test]
    async fn lock_is_exclusive_until_dropped(pool: PgPool) {
        let store = Store::from_pool(pool);
        let first = store.try_lock("job").await.unwrap();
        assert!(first.is_some());
        assert!(store.try_lock("job").await.unwrap().is_none());
        assert!(store.try_lock("other").await.unwrap().is_some());
        drop(first);
        for _ in 0..50 {
            if store.try_lock("job").await.unwrap().is_some() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        panic!("lock not released");
    }

    #[sqlx::test]
    async fn filing_round_trips(pool: PgPool) {
        let store = Store::from_pool(pool.clone());
        let q = one_query(&store).await;
        let mut k = keyed("https://sec.gov/x");
        k.lead.filing = Some(FilingRef {
            cik: 789019,
            filer: "MICROSOFT CORP".into(),
            accession: "0000950170-24-087843".into(),
            form: "10-K".into(),
            filed: NaiveDate::from_ymd_opt(2024, 7, 30).unwrap(),
            period: None,
        });
        run(&store, q, Utc::now(), Ok(vec![k])).await;
        let r = sqlx::query!("select filing_cik, filing_filer, filing_accession, filing_form, filing_filed, filing_period from lead")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(r.filing_cik, Some(789019));
        assert_eq!(r.filing_filer.as_deref(), Some("MICROSOFT CORP"));
        assert_eq!(r.filing_accession.as_deref(), Some("0000950170-24-087843"));
        assert_eq!(r.filing_form.as_deref(), Some("10-K"));
        assert_eq!(r.filing_filed, NaiveDate::from_ymd_opt(2024, 7, 30));
        assert_eq!(r.filing_period, None);
    }
}
