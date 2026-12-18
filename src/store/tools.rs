//! Fixed queries behind the agents' tools. Only accepted claims from main readings count.

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;

use super::{CompanyId, Store, others_forms};

/// A claim where it can be found, ready to cite.
#[derive(Debug, Clone, Serialize)]
pub struct ClaimRow {
    pub id: i64,
    pub statement: String,
    pub quote: String,
    #[serde(rename = "type")]
    pub claim_type: String,
    pub subject: Option<String>,
    pub attributed_to: Option<String>,
    pub metric: Option<String>,
    pub value: Option<f64>,
    pub scale: Option<String>,
    pub unit: Option<String>,
    pub period: Option<String>,
    pub basis: Option<String>,
    pub topics: Vec<String>,
    /// The subquestions it helps answer.
    pub subquestions: Vec<i64>,
    pub document_id: i64,
    /// article, post, filing, annual_report, proxy_statement, ownership_report.
    pub source_kind: String,
    /// Written by the company itself, not only filed under its name.
    pub own_report: bool,
    pub site: Option<String>,
    pub title: Option<String>,
    pub url: String,
    pub published: Option<DateTime<Utc>>,
}

/// A search match, before the full claims are loaded.
pub struct Hit {
    pub id: i64,
    pub document_id: i64,
}

pub struct Filters<'a> {
    pub subquestion: Option<i64>,
    pub topic: Option<i64>,
    pub text: Option<&'a str>,
    pub claim_type: Option<&'a str>,
    pub since: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct VocabRow {
    pub id: i64,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    pub aliases: Vec<String>,
    pub state: String,
    pub claims: i64,
    pub newest: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct QuestionRow {
    pub id: i64,
    pub text: String,
    pub origin: String,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CompanyRow {
    pub name: String,
    pub tickers: Vec<String>,
    pub aliases: Vec<String>,
    pub websites: Vec<String>,
    pub cik: Option<i64>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize)]
pub struct EntityRow {
    pub relation: String,
    pub name: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DocumentRow {
    pub id: i64,
    pub url: String,
    pub site: Option<String>,
    pub title: Option<String>,
    pub kind: String,
    pub filing_form: Option<String>,
    pub published: Option<DateTime<Utc>>,
    pub fetched: DateTime<Utc>,
    pub summary: Option<String>,
    pub general_relevance: Option<i16>,
    pub general_reason: Option<String>,
    pub claims: i64,
    /// `"3:64"`: the article's score for an open question.
    pub question_relevance: Vec<String>,
}

pub struct ToolCallLog<'a> {
    pub company: CompanyId,
    pub agent: &'a str,
    pub tool: &'a str,
    pub arguments: &'a Value,
    pub status: &'a str,
    pub rows: i32,
    pub truncated: bool,
    pub note: Option<&'a str>,
    pub duration_ms: i32,
}

/// Matches considered per search before balancing.
pub const MAX_HITS: i64 = 500;

impl Store {
    /// Claims matching every given filter. With a subquestion, those from articles that matter
    /// most to its question come first, then newest first.
    pub async fn claim_hits(&self, company: CompanyId, f: &Filters<'_>) -> sqlx::Result<Vec<Hit>> {
        sqlx::query_as!(
            Hit,
            r#"select c.id, c.document_id
               from claim c
               join live_claim using (id)
               join extraction e on e.id = c.extraction_id
               join document d on d.id = c.document_id
               where c.company_id = $1
                 and ($2::bigint is null or exists (select 1 from subquestion_claim sc
                                                    where sc.claim_id = c.id and sc.subquestion_id = $2))
                 and ($3::bigint is null or exists (select 1 from claim_topic ct
                                                    where ct.claim_id = c.id and ct.topic_id = $3))
                 and ($4::text is null or to_tsvector('english', c.statement || ' ' || c.quote)
                                          @@ websearch_to_tsquery('english', $4))
                 and ($5::text is null or c.claim_type = $5)
                 and ($6::timestamptz is null or coalesce(d.published_at, d.fetched_at) >= $6)
               order by (select eq.relevance from extraction_question eq
                         join subquestion s on s.question_id = eq.question_id
                         where eq.extraction_id = e.id and s.id = $2) desc nulls last,
                        coalesce(d.published_at, d.fetched_at) desc, c.id desc
               limit $7"#,
            company,
            f.subquestion,
            f.topic,
            f.text,
            f.claim_type,
            f.since,
            MAX_HITS,
        )
        .fetch_all(&self.pool)
        .await
    }

    /// Claims by id, in the order given.
    pub async fn claim_rows(&self, ids: &[i64]) -> sqlx::Result<Vec<ClaimRow>> {
        sqlx::query_as!(
            ClaimRow,
            r#"select c.id, c.statement, c.quote, c.claim_type,
                      c.subject_name as subject, c.attributed_to, m.name as "metric?",
                      c.value::float8 as value, c.scale, c.unit, c.period, c.basis,
                      coalesce((select array_agg(t.name order by t.name) from claim_topic ct
                                join topic t on t.id = ct.topic_id where ct.claim_id = c.id), '{}')
                          as "topics!",
                      coalesce((select array_agg(sc.subquestion_id order by sc.subquestion_id)
                                from subquestion_claim sc where sc.claim_id = c.id), '{}') as "subquestions!",
                      c.document_id, d.kind as source_kind,
                      coalesce(l.filing_cik = co.cik and regexp_replace(l.filing_form, '/A$', '') <> all($2),
                               d.kind in ('annual_report', 'proxy_statement')) as "own_report!",
                      coalesce(s.site, substring(d.url from '://(?:www\.)?([^/:]+)')) as site, d.title, d.url, d.published_at as published
               from unnest($1::bigint[]) with ordinality as i(id, n)
               join claim c on c.id = i.id
               join document d on d.id = c.document_id
               join company co on co.id = c.company_id
               left join lead l on l.id = d.lead_id
               left join source s on s.id = d.source_id
               left join metric m on m.id = c.metric_id
               order by i.n"#,
            ids,
            &others_forms(),
        )
        .fetch_all(&self.pool)
        .await
    }

    /// The company's shared topics or metrics, with how many accepted claims use each.
    pub async fn vocabulary(
        &self,
        company: CompanyId,
        metrics: bool,
    ) -> sqlx::Result<Vec<VocabRow>> {
        let rows = if metrics {
            sqlx::query_as!(
                VocabRow,
                r#"select l.id, l.name, l.unit, l.aliases, l.state,
                          count(c.id) as "claims!", max(d.published_at) as newest
                   from metric l
                   left join claim c on c.metric_id = l.id and c.id in (select id from live_claim)
                   left join document d on d.id = c.document_id
                   where l.company_id = $1 and l.run_id is null and l.state <> 'retired'
                   group by l.id order by count(c.id) desc, l.name"#,
                company
            )
            .fetch_all(&self.pool)
            .await?
        } else {
            sqlx::query_as!(
                VocabRow,
                r#"select l.id, l.name, null::text as unit, l.aliases, l.state,
                          count(c.id) as "claims!", max(d.published_at) as newest
                   from topic l
                   left join claim_topic ct on ct.topic_id = l.id
                   left join claim c on c.id = ct.claim_id and c.id in (select id from live_claim)
                   left join document d on d.id = c.document_id
                   where l.company_id = $1 and l.run_id is null and l.state <> 'retired'
                   group by l.id order by count(c.id) desc, l.name"#,
                company
            )
            .fetch_all(&self.pool)
            .await?
        };
        Ok(rows)
    }

    /// Accepted claims reporting a value of this metric, oldest evidence first.
    pub async fn metric_claim_ids(&self, metric: i64) -> sqlx::Result<Vec<i64>> {
        sqlx::query_scalar!(
            r#"select c.id from claim c
               join live_claim using (id)
               join document d on d.id = c.document_id
               where c.metric_id = $1 and c.value is not null
               order by coalesce(d.published_at, d.fetched_at), c.id"#,
            metric
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn question_rows(&self, company: CompanyId) -> sqlx::Result<Vec<QuestionRow>> {
        sqlx::query_as!(
            QuestionRow,
            "select id, text, origin, reason from question
             where company_id = $1 and active order by id",
            company
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn company_row(&self, company: CompanyId) -> sqlx::Result<CompanyRow> {
        sqlx::query_as!(
            CompanyRow,
            "select name, tickers, aliases, websites, cik, updated_at from company where id = $1",
            company
        )
        .fetch_one(&self.pool)
        .await
    }

    /// Related entities, those a filing names first, then the most widely known.
    pub async fn entity_rows(
        &self,
        company: CompanyId,
        per_relation: i64,
    ) -> sqlx::Result<Vec<EntityRow>> {
        sqlx::query_as!(
            EntityRow,
            r#"select relation as "relation!", name as "name!", description
               from (select relation, coalesce(search_name, name) as name, description,
                            row_number() over (partition by relation
                                               order by document_id is null, sitelinks desc nulls last, id) as n
                     from entity where company_id = $1) x
               where n <= $2
               order by relation, n"#,
            company,
            per_relation,
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn document_row(
        &self,
        company: CompanyId,
        id: i64,
    ) -> sqlx::Result<Option<DocumentRow>> {
        sqlx::query_as!(
            DocumentRow,
            r#"select d.id, d.url, coalesce(s.site, substring(d.url from '://(?:www\.)?([^/:]+)')) as site,
                      d.title, d.kind, d.filing_form,
                      d.published_at as published, d.fetched_at as "fetched!",
                      x.summary as "summary?", x.general_relevance as "general_relevance?",
                      x.general_reason as "general_reason?",
                      (select count(*) from claim c where c.extraction_id = x.id and c.rejection is null)
                          as "claims!",
                      coalesce((select array_agg(eq.question_id || ':' || eq.relevance order by eq.question_id)
                                from extraction_question eq where eq.extraction_id = x.id), '{}')
                          as "question_relevance!"
               from document d
               left join source s on s.id = d.source_id
               left join lateral (select e.id, e.summary, e.general_relevance, e.general_reason
                                  from extraction e
                                  join extraction_run r on r.id = e.run_id and r.purpose = 'main'
                                  where e.document_id = d.id and r.company_id = $1 and e.error is null
                                  order by e.id desc limit 1) x on true
               where (d.company_id = $1 or x.id is not null) and d.id = $2"#,
            company,
            id,
        )
        .fetch_optional(&self.pool)
        .await
    }

    /// Accepted claims stored since a time, newest first, with the total.
    pub async fn claims_since(
        &self,
        company: CompanyId,
        since: DateTime<Utc>,
        max: i64,
    ) -> sqlx::Result<(Vec<i64>, i64)> {
        let rows = sqlx::query!(
            r#"select c.id, count(*) over () as "total!"
               from claim c
               join live_claim using (id)
               where c.company_id = $1 and c.created_at >= $2
               order by (select count(*) from subquestion_claim sc where sc.claim_id = c.id) desc,
                        c.created_at desc, c.id desc
               limit $3"#,
            company,
            since,
            max,
        )
        .fetch_all(&self.pool)
        .await?;
        let total = rows.first().map_or(0, |r| r.total);
        Ok((rows.into_iter().map(|r| r.id).collect(), total))
    }

    pub async fn log_tool_call(&self, t: &ToolCallLog<'_>) -> sqlx::Result<()> {
        sqlx::query!(
            "insert into tool_call (company_id, agent, tool, arguments, status, rows, truncated, note, duration_ms)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
            t.company,
            t.agent,
            t.tool,
            t.arguments,
            t.status,
            t.rows,
            t.truncated,
            t.note,
            t.duration_ms,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use sqlx::PgPool;

    use super::*;

    #[sqlx::test]
    async fn a_filing_counts_once_and_belongs_to_its_author(pool: PgPool) {
        sqlx::raw_sql(
            "insert into company (name, cik) values ('X', 7);
             insert into lead (url, filing_cik, filing_form, filing_accession) values
                 ('https://sec.gov/k', 7, '10-K', 'a'), ('https://sec.gov/p', 7, 'PX14A6G', 'b'),
                 ('https://sec.gov/s', 8, 'S-1/A', 'c');
             insert into document (company_id, url, kind, filing_accession, filing_form, content_hash, text, lead_id)
             values (1, 'https://www.sec.gov/k', 'annual_report', 'a', '10-K', '', '', null),
                    (1, 'https://sec.gov/k', 'filing', 'a', '10-K', '', '', 1),
                    (1, 'https://sec.gov/p', 'filing', 'b', 'PX14A6G', '', '', 2),
                    (1, 'https://sec.gov/s', 'filing', 'c', 'S-1/A', '', '', 3);
             insert into extraction_run (company_id, model, purpose) values (1, 'm', 'main'), (1, 'm', 'trial');
             insert into extraction (run_id, document_id, passage_method, passage_chars, rule_version, error)
             values (1, 1, 'whole', 1, 'v', null), (1, 2, 'whole', 1, 'v', null), (1, 3, 'whole', 1, 'v', null),
                    (1, 4, 'whole', 1, 'v', null), (1, 4, 'whole', 1, 'v', null),
                    (2, 3, 'whole', 1, 'v', null), (1, 3, 'whole', 1, 'v', 'failed');
             insert into claim (extraction_id, document_id, company_id, statement, quote, claim_type,
                                subject_name, attributed_to, rule_version, rejection)
             select e.id, e.document_id, 1, 's', 'q', 'event', 'X', 'X', 'v', null from extraction e order by e.id;
             insert into claim (extraction_id, document_id, company_id, statement, quote, claim_type,
                                subject_name, attributed_to, rule_version, rejection)
             values (1, 1, 1, 's', 'q', 'event', 'X', 'X', 'v', 'duplicate');",
        )
        .execute(&pool)
        .await
        .unwrap();
        let store = Store::from_pool(pool);
        let since = DateTime::from_timestamp(0, 0).unwrap();
        let (mut ids, total) = store.claims_since(1, since, 20).await.unwrap();
        ids.sort_unstable();
        // The setup copy of the 10-K, the proposal, and the newer reading of the S-1/A.
        assert_eq!((ids.clone(), total), (vec![1, 3, 5], 3));
        let own: Vec<(bool, Option<String>)> = store
            .claim_rows(&ids)
            .await
            .unwrap()
            .into_iter()
            .map(|c| (c.own_report, c.site))
            .collect();
        let site = Some("sec.gov".to_string());
        assert_eq!(
            own,
            vec![(true, site.clone()), (false, site.clone()), (false, site)]
        );
    }
}
