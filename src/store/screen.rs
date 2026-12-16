//! Leads waiting for a screen, and the screens themselves.

use chrono::{DateTime, Utc};
use domain::screen::{Labels, RULE_VERSION, Verdict};

use super::model::ModelCallId;
use super::{CompanyId, Store};

pub type LeadId = i64;

pub struct LeadToScreen {
    pub id: LeadId,
    pub site: Option<String>,
    pub title: Option<String>,
    pub snippet: Option<String>,
    pub published_at: Option<DateTime<Utc>>,
    pub filing_cik: Option<u64>,
    pub filing_form: Option<String>,
}

pub struct NewScreen<'a> {
    pub lead: LeadId,
    pub verdict: Verdict,
    pub reason: &'a str,
    /// None for a rule.
    pub labels: Option<&'a Labels>,
    pub model_call: Option<ModelCallId>,
    pub rule_version: &'a str,
}

#[derive(Debug, Default)]
pub struct ScreenCounts {
    pub follow: i64,
    pub skip: i64,
    pub pending: i64,
}

impl Store {
    /// Leads found by the company's queries without a current screen, newest first. A screen is
    /// current if it was made under this rule version after the newest active question was added,
    /// so adding a question screens past leads again.
    pub async fn leads_to_screen(
        &self,
        company: CompanyId,
        limit: i64,
    ) -> sqlx::Result<Vec<LeadToScreen>> {
        let rows = sqlx::query!(
            "select l.id, l.site, l.title, l.snippet, l.published_at, l.filing_cik, l.filing_form
             from lead l
             where exists (
                 select 1 from lead_sighting s
                 join entry_run r on r.id = s.entry_run_id
                 join search_query q on q.id = r.search_query_id
                 where s.lead_id = l.id and q.company_id = $1)
               and not exists (
                 select 1 from lead_screen x where x.lead_id = l.id and x.company_id = $1
                   and x.rule_version = $3
                   and x.screened_at > coalesce((select max(q.created_at) from question q
                                                 where q.company_id = $1 and q.active), '-infinity'))
             order by l.published_at desc nulls last, l.id
             limit $2",
            company,
            limit,
            RULE_VERSION,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| LeadToScreen {
                id: r.id,
                site: r.site,
                title: r.title,
                snippet: r.snippet,
                published_at: r.published_at,
                filing_cik: r.filing_cik.map(|c| c as u64),
                filing_form: r.filing_form,
            })
            .collect())
    }

    pub async fn save_screens(
        &self,
        company: CompanyId,
        screens: &[NewScreen<'_>],
    ) -> sqlx::Result<()> {
        let mut tx = self.pool.begin().await?;
        for s in screens {
            let l = s.labels;
            sqlx::query!(
                "insert into lead_screen (lead_id, company_id, method, verdict, reason, subject, kind,
                    general, question_ids, model_call_id, rule_version)
                 values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
                s.lead,
                company,
                if l.is_some() { "model" } else { "rule" },
                s.verdict.as_str(),
                s.reason,
                l.map(|l| l.subject.as_str()),
                l.map(|l| l.kind.as_str()),
                l.map(|l| l.general),
                &l.map(|l| l.question_ids.clone()).unwrap_or_default(),
                s.model_call,
                s.rule_version,
            )
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await
    }

    /// Current verdicts for the company's leads, plus leads not screened yet.
    pub async fn screen_counts(&self, company: CompanyId) -> sqlx::Result<ScreenCounts> {
        let r = sqlx::query!(
            r#"with leads as (
                 select distinct s.lead_id from lead_sighting s
                 join entry_run r on r.id = s.entry_run_id
                 join search_query q on q.id = r.search_query_id
                 where q.company_id = $1),
               latest as (
                 select distinct on (x.lead_id) x.lead_id, x.verdict from lead_screen x
                 where x.company_id = $1 order by x.lead_id, x.id desc)
             select count(*) filter (where latest.verdict = 'follow') as "follow!",
                    count(*) filter (where latest.verdict = 'skip') as "skip!",
                    count(*) filter (where latest.verdict is null) as "pending!"
             from leads left join latest using (lead_id)"#,
            company,
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(ScreenCounts {
            follow: r.follow,
            skip: r.skip,
            pending: r.pending,
        })
    }
}
