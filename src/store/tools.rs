//! Fixed queries behind the agents' tools. Only accepted claims from main readings count.

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;

use super::{CompanyId, Store};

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
    /// Open questions it bears on, with the stance: `"3:supports"`.
    pub questions: Vec<String>,
    pub document_id: i64,
    /// article, post, filing, annual_report, proxy_statement, ownership_report.
    pub source_kind: String,
    /// A filing by the company itself.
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
    pub stance: Option<String>,
}

pub struct Filters<'a> {
    pub question: Option<i64>,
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
    pub supports: i64,
    pub contradicts: i64,
    pub informs: i64,
    pub newest: Option<DateTime<Utc>>,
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
const MAX_HITS: i64 = 500;

impl Store {
    /// Claims matching every given filter. With a question, those from articles that matter most
    /// to it come first, then newest first; the stance is the one for that question.
    pub async fn claim_hits(&self, company: CompanyId, f: &Filters<'_>) -> sqlx::Result<Vec<Hit>> {
        sqlx::query_as!(
            Hit,
            r#"select c.id, c.document_id,
                      (select cq.stance from claim_question cq
                       where cq.claim_id = c.id and cq.question_id = $2) as stance
               from claim c
               join extraction e on e.id = c.extraction_id
               join extraction_run r on r.id = e.run_id and r.purpose = 'main'
               join document d on d.id = c.document_id
               where c.company_id = $1 and c.rejection is null
                 and ($2::bigint is null or exists (select 1 from claim_question cq
                                                    where cq.claim_id = c.id and cq.question_id = $2))
                 and ($3::bigint is null or exists (select 1 from claim_topic ct
                                                    where ct.claim_id = c.id and ct.topic_id = $3))
                 and ($4::text is null or to_tsvector('english', c.statement || ' ' || c.quote)
                                          @@ websearch_to_tsquery('english', $4))
                 and ($5::text is null or c.claim_type = $5)
                 and ($6::timestamptz is null or coalesce(d.published_at, d.fetched_at) >= $6)
               order by (select eq.relevance from extraction_question eq
                         where eq.extraction_id = e.id and eq.question_id = $2) desc nulls last,
                        coalesce(d.published_at, d.fetched_at) desc, c.id desc
               limit $7"#,
            company,
            f.question,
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
                      coalesce((select array_agg(cq.question_id || ':' || cq.stance order by cq.question_id)
                                from claim_question cq where cq.claim_id = c.id), '{}') as "questions!",
                      c.document_id, d.kind as source_kind,
                      coalesce(l.filing_cik = co.cik, false) as "own_report!",
                      s.site as "site?", d.title, d.url, d.published_at as published
               from unnest($1::bigint[]) with ordinality as i(id, n)
               join claim c on c.id = i.id
               join document d on d.id = c.document_id
               join company co on co.id = d.company_id
               left join lead l on l.id = d.lead_id
               left join source s on s.id = d.source_id
               left join metric m on m.id = c.metric_id
               order by i.n"#,
            ids,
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
                   left join claim c on c.metric_id = l.id and c.rejection is null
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
                   left join claim c on c.id = ct.claim_id and c.rejection is null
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
               join extraction e on e.id = c.extraction_id
               join extraction_run r on r.id = e.run_id and r.purpose = 'main'
               join document d on d.id = c.document_id
               where c.metric_id = $1 and c.rejection is null and c.value is not null
               order by coalesce(d.published_at, d.fetched_at), c.id"#,
            metric
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn question_rows(&self, company: CompanyId) -> sqlx::Result<Vec<QuestionRow>> {
        sqlx::query_as!(
            QuestionRow,
            r#"select q.id, q.text, q.origin, q.reason,
                      count(*) filter (where cq.stance = 'supports') as "supports!",
                      count(*) filter (where cq.stance = 'contradicts') as "contradicts!",
                      count(*) filter (where cq.stance = 'informs') as "informs!",
                      max(d.published_at) as newest
               from question q
               left join claim_question cq on cq.question_id = q.id
                   and exists (select 1 from claim c
                               join extraction e on e.id = c.extraction_id
                               join extraction_run r on r.id = e.run_id and r.purpose = 'main'
                               where c.id = cq.claim_id and c.rejection is null)
               left join claim c on c.id = cq.claim_id
               left join document d on d.id = c.document_id
               where q.company_id = $1 and q.active
               group by q.id order by q.id"#,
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

    /// Related entities, the most widely known first within each relation.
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
                                               order by sitelinks desc nulls last, id) as n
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
            r#"select d.id as "id!", d.url as "url!", s.site as "site?", d.title, d.kind as "kind!", d.filing_form,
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
                                  where e.document_id = d.id and e.error is null
                                  order by e.id desc limit 1) x on true
               where d.company_id = $1 and d.id = $2"#,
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
               join extraction e on e.id = c.extraction_id
               join extraction_run r on r.id = e.run_id and r.purpose = 'main'
               where c.company_id = $1 and c.rejection is null and c.created_at >= $2
               order by (select count(*) from claim_question cq where cq.claim_id = c.id) desc,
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
