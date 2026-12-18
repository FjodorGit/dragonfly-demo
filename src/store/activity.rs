//! What the system did lately, for the reader: documents read and sources first read, answers
//! written or kept after a review, questions proposed, figures replaced and sources followed,
//! quieted, demoted or restored. Built from the records the steps keep; nothing is written for it.

use chrono::{DateTime, Utc};
use serde::Serialize;

use super::{CompanyId, RUN_LOCK, Store};

#[derive(Debug, Serialize)]
pub struct Activity {
    pub at: DateTime<Utc>,
    /// read, answered, rewritten, held, question, figure or source.
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub question: Option<i64>,
    /// The question, the quantity whose figure was replaced, or the source's site.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// What changed and why it matters, if a model said so.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Why an answer was written (see `analysis::Due::reason`), or a source's new state.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Documents read, or new facts a review judged.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count: Option<i64>,
    /// Sites read for the first time.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sites: Vec<String>,
}

impl Store {
    /// The newest `limit` events, newest first. Reading is one event per day.
    pub async fn activity(&self, company: CompanyId, limit: i64) -> sqlx::Result<Vec<Activity>> {
        sqlx::query_as!(
            Activity,
            r#"with first_read as (
                 select e.document_id, min(e.created_at) as at
                 from extraction e
                 join extraction_run r on r.id = e.run_id and r.purpose = 'main' and r.company_id = $1
                 where e.error is null
                 group by e.document_id),
               site_first as (
                 select coalesce(s.site, substring(d.url from '://(?:www\.)?([^/:]+)')) as site,
                        min(f.at) as at
                 from first_read f
                 join document d on d.id = f.document_id
                 left join source s on s.id = d.source_id
                 where exists (select 1 from claim c join live_claim using (id)
                               where c.document_id = d.id and c.company_id = $1)
                 group by 1),
               events as (
                 select max(f.at) as at, 'read' as kind, null::bigint as question, null as subject,
                        null as detail, null as reason, count(*) as count,
                        coalesce((select array_agg(sf.site order by sf.site) from site_first sf
                                  where sf.at::date = f.day), '{}') as sites
                 from (select *, at::date as day from first_read) f
                 group by f.day
                 union all
                 select a.created_at,
                        case when exists (select 1 from analysis p where p.question_id = a.question_id
                                            and p.verdict is not null and p.id < a.id)
                             then 'rewritten' else 'answered' end,
                        a.question_id, q.text, r.summary, a.reason,
                        (r.confirms + r.undermines + r.neutral)::bigint, '{}'
                 from analysis a
                 join question q on q.id = a.question_id
                 left join answer_review r on r.id = a.review_id
                 where a.company_id = $1 and a.verdict is not null
                 union all
                 select r.created_at, 'held', a.question_id, q.text, r.summary, null,
                        (r.confirms + r.undermines + r.neutral)::bigint, '{}'
                 from answer_review r
                 join analysis a on a.id = r.analysis_id
                 join question q on q.id = a.question_id
                 where a.company_id = $1 and r.outcome = 'holds' and r.model_call_id is not null
                 union all
                 select q.created_at, 'question', q.id, q.text, q.reason, null, null, '{}'
                 from question q
                 where q.company_id = $1 and q.origin = 'model'
                 union all
                 select max(k.standing_since), 'figure', null, dq.name, null, null, null, '{}'
                 from current_figure_check k
                 join disputed_quantity dq on dq.id = k.quantity_id
                 where dq.company_id = $1 and k.standing = 'replaced'
                 group by dq.id, dq.name
                 union all
                 select e.created_at, 'source', null, s.site, e.reason, e.state, null, '{}'
                 from source_event e
                 join source s on s.id = e.source_id
                 where e.company_id = $1
                    or (e.company_id is null and exists (
                          select 1 from fetch_attempt f join story st on st.id = f.story_id
                          where f.source_id = s.id and st.company_id = $1)))
               select at as "at!", kind as "kind!", question, subject, detail, reason, count,
                      sites as "sites!"
               from events
               order by at desc
               limit $2"#,
            company,
            limit,
        )
        .fetch_all(&self.pool)
        .await
    }

    /// When the last run finished, whether or not every step succeeded.
    pub async fn last_checked(&self) -> sqlx::Result<Option<DateTime<Utc>>> {
        sqlx::query_scalar!("select max(finished_at) from job_run")
            .fetch_one(&self.pool)
            .await
    }

    /// Whether a run is going now, and how the last finished one ended.
    pub async fn run_status(&self) -> sqlx::Result<RunStatus> {
        let row = sqlx::query!(
            r#"select
                 exists(select 1 from pg_locks
                        where locktype = 'advisory' and granted and objsubid = 1
                          and database = (select oid from pg_database
                                          where datname = current_database())
                          and classid = ((hashtext($1)::bigint >> 32) & 4294967295)::oid
                          and objid = (hashtext($1)::bigint & 4294967295)::oid) as "running!",
                 (select max(started_at) from job_run where finished_at is null) as started,
                 last.finished_at as "finished?",
                 coalesce(last.failed, '{}') as "failed!",
                 last.error as "error?"
               from (select 1) one
               left join lateral (select finished_at, failed, error from job_run
                                  where finished_at is not null
                                  order by finished_at desc limit 1) last on true"#,
            RUN_LOCK,
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(RunStatus {
            running: row.running,
            // A run that crashed leaves its row open without holding the lock.
            started: row.started.filter(|_| row.running),
            finished: row.finished,
            failed: row.failed,
            error: row.error,
        })
    }
}

#[derive(Debug, Serialize)]
pub struct RunStatus {
    pub running: bool,
    pub started: Option<DateTime<Utc>>,
    /// When the last run ended, with the steps it failed as "<company> <step>".
    pub finished: Option<DateTime<Utc>>,
    pub failed: Vec<String>,
    /// Why it stopped before its steps, if it did.
    pub error: Option<String>,
}
