//! Extraction runs, the topic and metric vocabulary, and claims.

use chrono::{DateTime, Utc};
use domain::claims::{Checked, LabelRef, MIN_SOURCES, RULE_VERSION, Relevance as ArticleRelevance};
use domain::relevance::Followed;
use sqlx::{Postgres, Transaction};

use super::fetch::followed;

use super::{CompanyId, Store, others_forms};

pub type ExtractionRunId = i64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Main,
    Trial,
}

impl Purpose {
    pub fn as_str(self) -> &'static str {
        match self {
            Purpose::Main => "main",
            Purpose::Trial => "trial",
        }
    }
}

pub struct StoredLabel {
    pub id: i64,
    pub name: String,
    pub aliases: Vec<String>,
    pub unit: Option<String>,
}

/// A fetched document with its story's standing, for choosing what to read.
pub struct ExtractCandidate {
    pub id: i64,
    pub kind: String,
    pub filing_form: Option<String>,
    pub own: bool,
    pub filer: Option<String>,
    pub site: Option<String>,
    pub title: Option<String>,
    pub text: String,
    pub published_at: Option<DateTime<Utc>>,
    pub story: Option<i64>,
}

pub struct NewExtraction<'a> {
    pub run: ExtractionRunId,
    pub company: CompanyId,
    pub document: i64,
    pub model_call: Option<i64>,
    pub passage_method: &'a str,
    pub passage_chars: i32,
    pub summary: Option<&'a str>,
    pub error: Option<&'a str>,
    pub claims: &'a [Checked],
    pub relevance: Option<&'a ArticleRelevance>,
}

pub struct RunClaim {
    pub document: i64,
    pub statement: String,
    pub quote: String,
    pub claim_type: String,
    pub subject: String,
    pub attributed_to: String,
    pub figure: Option<String>,
    pub topics: Vec<String>,
    pub rejection: Option<String>,
}

pub struct RunReading {
    pub document: i64,
    pub summary: Option<String>,
    pub general_relevance: Option<i16>,
    pub general_reason: Option<String>,
    pub error: Option<String>,
    pub passage_method: String,
    pub passage_chars: i32,
    pub input_tokens: Option<i32>,
    pub output_tokens: Option<i32>,
    pub seconds: Option<f64>,
}

pub struct RunInfo {
    pub id: ExtractionRunId,
    pub company_id: CompanyId,
    pub model: String,
    pub label: Option<String>,
}

impl Store {
    pub async fn create_extraction_run(
        &self,
        company: CompanyId,
        model: &str,
        purpose: Purpose,
        label: Option<&str>,
    ) -> sqlx::Result<ExtractionRunId> {
        sqlx::query_scalar!(
            "insert into extraction_run (company_id, model, purpose, label) values ($1, $2, $3, $4) returning id",
            company,
            model,
            purpose.as_str(),
            label,
        )
        .fetch_one(&self.pool)
        .await
    }

    pub async fn extraction_run(&self, id: ExtractionRunId) -> sqlx::Result<RunInfo> {
        sqlx::query_as!(
            RunInfo,
            "select id, company_id, model, label from extraction_run where id = $1",
            id
        )
        .fetch_one(&self.pool)
        .await
    }

    /// The topics (or metrics) a run may choose from: its own for a trial run, the company's
    /// shared ones otherwise. Most used first.
    pub async fn labels(
        &self,
        company: CompanyId,
        scope: Option<ExtractionRunId>,
        metrics: bool,
    ) -> sqlx::Result<Vec<StoredLabel>> {
        if metrics {
            sqlx::query_as!(
                StoredLabel,
                r#"select m.id, m.name, m.aliases, m.unit as "unit?" from metric m
                 where m.company_id = $1 and m.run_id is not distinct from $2 and m.state <> 'retired'
                 order by (select count(*) from claim c where c.metric_id = m.id and c.rejection is null) desc, m.id"#,
                company,
                scope,
            )
            .fetch_all(&self.pool)
            .await
        } else {
            sqlx::query_as!(
                StoredLabel,
                r#"select t.id, t.name, t.aliases, null::text as "unit?" from topic t
                 where t.company_id = $1 and t.run_id is not distinct from $2 and t.state <> 'retired'
                 order by (select count(*) from claim_topic ct join claim c on c.id = ct.claim_id
                           where ct.topic_id = t.id and c.rejection is null) desc, t.id"#,
                company,
                scope,
            )
            .fetch_all(&self.pool)
            .await
        }
    }

    /// None includes all readings for comparison; true selects unread, false outdated.
    pub async fn extract_candidates(
        &self,
        company: CompanyId,
        unread: Option<bool>,
    ) -> sqlx::Result<Vec<ExtractCandidate>> {
        sqlx::query_as!(
            ExtractCandidate,
            r#"with current as (
                 select distinct on (ls.lead_id) ls.lead_id, ls.story_id
                 from lead_story ls join story s on s.id = ls.story_id
                 where s.company_id = $1 and (select verdict from lead_screen x
                     where x.company_id = $1 and x.lead_id = ls.lead_id order by x.id desc limit 1) = 'follow'
                 order by ls.lead_id, ls.id desc),
             available as (
                 select d.id, cur.story_id, d.filing_accession, d.filing_form
                 from document d left join current cur on cur.lead_id = d.lead_id
                 where (cur.story_id is not null or (d.company_id = $1 and d.lead_id is null))
                   and d.kind in ('article', 'post', 'filing', 'annual_report', 'proxy_statement'))
             select d.id, d.kind, d.filing_form, case when regexp_replace(l.filing_form, '/A$', '') <> all($2) then l.filing_filer end as "filer?",
                    coalesce(l.site, substring(d.url from '://(?:www\.)?([^/:]+)')) as site,
                    d.title, d.text, d.published_at,
                    coalesce(l.filing_cik = co.cik and regexp_replace(l.filing_form, '/A$', '') <> all($2),
                             d.kind in ('annual_report', 'proxy_statement')) as "own!",
                    a.story_id as "story?"
             from available a join document d on d.id = a.id
             left join lead l on l.id = d.lead_id
             join company co on co.id = $1
             left join lateral (
                 select e.rule_version from extraction e join extraction_run r on r.id = e.run_id
                 where e.document_id = d.id and r.company_id = $1 and r.purpose = 'main' and e.error is null
                 order by e.id desc limit 1) last_read on true
             where ($3::boolean is null or ($3 and last_read.rule_version is null)
                    or (not $3 and last_read.rule_version <> $4))
               and not exists (select 1 from available o where o.id < a.id
                                 and o.filing_accession = a.filing_accession and o.filing_form = a.filing_form)
             order by d.published_at nulls last, d.id"#,
            company,
            &others_forms(),
            unread,
            RULE_VERSION,
        )
        .fetch_all(&self.pool)
        .await
    }

    /// Every current story member's site and relevance, for scoring stories.
    pub async fn story_relevance(
        &self,
        company: CompanyId,
    ) -> sqlx::Result<Vec<(i64, Option<String>, Followed)>> {
        let rows = sqlx::query!(
            r#"with cur as (
                 select distinct on (ls.lead_id) ls.lead_id, ls.story_id
                 from lead_story ls join story s on s.id = ls.story_id
                 where s.company_id = $1
                 order by ls.lead_id, ls.id desc),
               scr as (
                 select distinct on (x.lead_id) x.lead_id, x.verdict, x.method, x.general, x.question_ids
                 from lead_screen x where x.company_id = $1 order by x.lead_id, x.id desc)
             select c.story_id, l.site, scr.method, scr.general, scr.question_ids,
                    exists (select 1 from source so join source_standing st on st.source_id = so.id
                            where so.site = l.site and st.company_id = $1 and st.state = 'followed') as "source!"
             from cur c join lead l on l.id = c.lead_id
             join scr on scr.lead_id = c.lead_id and scr.verdict = 'follow'"#,
            company,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| {
                (
                    r.story_id,
                    r.site,
                    followed(&r.method, r.general, r.question_ids, r.source),
                )
            })
            .collect())
    }

    /// One reading, with its claims and any labels it proposed, in one transaction.
    pub async fn save_extraction(&self, e: &NewExtraction<'_>) -> sqlx::Result<i64> {
        let mut tx = self.pool.begin().await?;
        let scope = self.scope(&mut tx, e.run).await?;
        let id = sqlx::query_scalar!(
            "insert into extraction (run_id, document_id, model_call_id, passage_method, passage_chars,
                summary, error, rule_version, general_relevance, general_reason)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) returning id",
            e.run,
            e.document,
            e.model_call,
            e.passage_method,
            e.passage_chars,
            e.summary,
            e.error,
            RULE_VERSION,
            e.relevance.map(|r| i16::from(r.general)),
            e.relevance.map(|r| r.general_reason.as_str()),
        )
        .fetch_one(&mut *tx)
        .await?;
        for (question, score, reason) in e.relevance.map(|r| &r.questions[..]).unwrap_or_default() {
            sqlx::query!(
                "insert into extraction_question (extraction_id, question_id, relevance, reason) values ($1, $2, $3, $4)",
                id,
                question,
                i16::from(*score),
                reason,
            )
            .execute(&mut *tx)
            .await?;
        }
        for checked in e.claims {
            let c = &checked.claim;
            let accepted = checked.rejection.is_none();
            let metric = match c.figure.as_ref().map(|f| (&f.metric, &f.unit)) {
                Some((LabelRef::Existing(m), _)) if accepted => Some(*m),
                Some((LabelRef::New(name), unit)) if accepted => {
                    Some(upsert_label(&mut tx, e.company, scope, name, Some(unit)).await?)
                }
                _ => None,
            };
            let f = c.figure.as_ref();
            let claim = sqlx::query_scalar!(
                "insert into claim (extraction_id, document_id, company_id, statement, quote, claim_type,
                    subject_entity, subject_name, attributed_to, metric_id, value, scale, unit, period,
                    basis, rejection, rule_version, stated_on)
                 values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11::float8::numeric, $12, $13, $14, $15, $16, $17, $18)
                 returning id",
                id,
                e.document,
                e.company,
                c.statement,
                c.quote,
                c.claim_type.as_str(),
                c.subject_entity.filter(|_| accepted),
                c.subject_name,
                c.attributed_to,
                metric,
                f.map(|f| f.value),
                f.map(|f| f.scale.as_str()),
                f.map(|f| f.unit.as_str()),
                f.map(|f| f.period.as_str()),
                f.map(|f| f.basis.as_str()),
                checked.rejection,
                RULE_VERSION,
                c.stated_on,
            )
            .fetch_one(&mut *tx)
            .await?;
            if !accepted {
                continue;
            }
            for t in &c.topics {
                let topic = match t {
                    LabelRef::Existing(t) => *t,
                    LabelRef::New(name) => {
                        upsert_label(&mut tx, e.company, scope, name, None).await?
                    }
                };
                sqlx::query!(
                    "insert into claim_topic (claim_id, topic_id) values ($1, $2) on conflict do nothing",
                    claim,
                    topic,
                )
                .execute(&mut *tx)
                .await?;
            }
        }
        promote(&mut tx, e.company, scope).await?;
        tx.commit().await?;
        Ok(id)
    }

    async fn scope(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        run: ExtractionRunId,
    ) -> sqlx::Result<Option<ExtractionRunId>> {
        let purpose = sqlx::query_scalar!("select purpose from extraction_run where id = $1", run)
            .fetch_one(&mut **tx)
            .await?;
        Ok((purpose == "trial").then_some(run))
    }

    pub async fn run_readings(&self, run: ExtractionRunId) -> sqlx::Result<Vec<RunReading>> {
        sqlx::query_as!(
            RunReading,
            r#"select e.document_id as document, e.summary, e.general_relevance, e.general_reason, e.error, e.passage_method, e.passage_chars,
                      m.input_tokens, m.output_tokens,
                      extract(epoch from m.finished_at - m.started_at)::float8 as seconds
             from extraction e left join model_call m on m.id = e.model_call_id
             where e.run_id = $1 order by e.id"#,
            run
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn run_claims(&self, run: ExtractionRunId) -> sqlx::Result<Vec<RunClaim>> {
        sqlx::query_as!(
            RunClaim,
            r#"select c.document_id as document, c.statement, c.quote, c.claim_type,
                      c.subject_name as subject, c.attributed_to, c.rejection,
                      case when c.value is not null then
                        concat_ws(' ', coalesce(m.name, '?') || ':', c.value::text,
                                  nullif(c.scale, 'one'), c.unit, nullif(c.period, ''), nullif('(' || c.basis || ')', '()'))
                      end as figure,
                      coalesce((select array_agg(t.name || case when t.state = 'proposed' then '*' else '' end order by t.name)
                                from claim_topic ct join topic t on t.id = ct.topic_id
                                where ct.claim_id = c.id), '{}') as "topics!"
             from claim c join extraction e on e.id = c.extraction_id
             left join metric m on m.id = c.metric_id
             where e.run_id = $1 order by c.id"#,
            run
        )
        .fetch_all(&self.pool)
        .await
    }
}

async fn upsert_label(
    tx: &mut Transaction<'_, Postgres>,
    company: CompanyId,
    scope: Option<ExtractionRunId>,
    name: &str,
    unit: Option<&str>,
) -> sqlx::Result<i64> {
    match unit {
        Some(unit) => {
            sqlx::query_scalar!(
                "insert into metric (company_id, run_id, name, unit) values ($1, $2, $3, $4)
                 on conflict on constraint metric_name_key do update set name = excluded.name returning id",
                company,
                scope,
                name,
                unit,
            )
            .fetch_one(&mut **tx)
            .await
        }
        None => {
            sqlx::query_scalar!(
                "insert into topic (company_id, run_id, name) values ($1, $2, $3)
                 on conflict on constraint topic_name_key do update set name = excluded.name returning id",
                company,
                scope,
                name,
            )
            .fetch_one(&mut **tx)
            .await
        }
    }
}

/// Proposals used by accepted claims from MIN_SOURCES distinct sources become labels.
async fn promote(
    tx: &mut Transaction<'_, Postgres>,
    company: CompanyId,
    scope: Option<ExtractionRunId>,
) -> sqlx::Result<()> {
    sqlx::query!(
        "update topic t set state = 'active'
         where t.company_id = $1 and t.run_id is not distinct from $2 and t.state = 'proposed'
           and (select count(distinct coalesce(s.site, substring(d.url from '://(?:www[.])?([^/:]+)'), d.url))
                from claim_topic ct join claim c on c.id = ct.claim_id join document d on d.id = c.document_id
                left join source s on s.id = d.source_id
                where ct.topic_id = t.id and c.rejection is null) >= $3",
        company,
        scope,
        MIN_SOURCES,
    )
    .execute(&mut **tx)
    .await?;
    sqlx::query!(
        "update metric m set state = 'active'
         where m.company_id = $1 and m.run_id is not distinct from $2 and m.state = 'proposed'
           and (select count(distinct coalesce(s.site, substring(d.url from '://(?:www[.])?([^/:]+)'), d.url))
                from claim c join document d on d.id = c.document_id
                left join source s on s.id = d.source_id
                where c.metric_id = m.id and c.rejection is null) >= $3",
        company,
        scope,
        MIN_SOURCES,
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

impl Store {
    pub async fn company_tickers(&self, company: CompanyId) -> sqlx::Result<Vec<String>> {
        sqlx::query_scalar!("select tickers from company where id = $1", company)
            .fetch_one(&self.pool)
            .await
    }
}

pub struct DocumentBrief {
    pub id: i64,
    /// What the headline screen followed it for: question ids, general, or the company's own report.
    pub screen_questions: Vec<i64>,
    pub screen_general: Option<bool>,
    pub screen_method: Option<String>,
    pub url: String,
    pub title: Option<String>,
    pub site: Option<String>,
    pub kind: String,
    pub published_at: Option<DateTime<Utc>>,
}

pub struct RunLabel {
    pub kind: String,
    pub name: String,
    pub state: String,
    pub unit: Option<String>,
    pub claims: i64,
    pub sources: i64,
}

pub struct ArticleScore {
    pub document: i64,
    pub question: i64,
    pub relevance: i16,
    pub reason: String,
}

impl Store {
    pub async fn documents_brief(
        &self,
        company: CompanyId,
        ids: &[i64],
    ) -> sqlx::Result<Vec<DocumentBrief>> {
        sqlx::query_as!(
            DocumentBrief,
            r#"select d.id, d.url, d.title, s.site as "site?", d.kind, d.published_at,
                      coalesce(x.question_ids, '{}') as "screen_questions!", x.general as screen_general,
                      x.method as "screen_method?"
             from document d left join source s on s.id = d.source_id
             left join lateral (select ls.question_ids, ls.general, ls.method from lead_screen ls
                                where ls.lead_id = d.lead_id and ls.company_id = $2
                                order by ls.id desc limit 1) x on true
             where d.id = any($1) order by d.published_at nulls last, d.id"#,
            ids,
            company
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn run_scores(&self, run: ExtractionRunId) -> sqlx::Result<Vec<ArticleScore>> {
        sqlx::query_as!(
            ArticleScore,
            "select e.document_id as document, q.question_id as question, q.relevance, q.reason
             from extraction_question q join extraction e on e.id = q.extraction_id
             where e.run_id = $1 order by e.document_id, q.question_id",
            run
        )
        .fetch_all(&self.pool)
        .await
    }

    /// A trial run's topics and metrics with how many accepted claims and sources use them.
    pub async fn run_labels(&self, run: ExtractionRunId) -> sqlx::Result<Vec<RunLabel>> {
        sqlx::query_as!(
            RunLabel,
            r#"select 'topic' as "kind!", t.name as "name!", t.state as "state!", null::text as unit,
                      count(c.id) as "claims!", count(distinct coalesce(s.site, substring(d.url from '://(?:www\.)?([^/:]+)'), d.url)) as "sources!"
             from topic t
             left join claim_topic ct on ct.topic_id = t.id
             left join claim c on c.id = ct.claim_id and c.rejection is null
             left join document d on d.id = c.document_id
             left join source s on s.id = d.source_id
             where t.run_id = $1 group by t.id
             union all
             select 'metric', m.name, m.state, m.unit,
                    count(c.id), count(distinct coalesce(s.site, substring(d.url from '://(?:www\.)?([^/:]+)'), d.url))
             from metric m
             left join claim c on c.metric_id = m.id and c.rejection is null
             left join document d on d.id = c.document_id
             left join source s on s.id = d.source_id
             where m.run_id = $1 group by m.id
             order by 1 desc, 5 desc, 2"#,
            run
        )
        .fetch_all(&self.pool)
        .await
    }
}
