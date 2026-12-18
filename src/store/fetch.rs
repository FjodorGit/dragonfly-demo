//! Stories waiting for a document, fetch attempts, sources and fetched documents.

use chrono::{DateTime, Utc};
use domain::fetch::Outcome;
use domain::lead::EntryPoint;
use domain::relevance::Followed;

use super::screen::LeadId;
use super::story::StoryId;
use super::{CompanyId, Store};

/// A current member of a story that has no document yet.
pub struct FetchMember {
    pub story: StoryId,
    pub lead: LeadId,
    /// Canonical: the identity of the lead and its document.
    pub url: String,
    /// As an entry point first returned it: what to request.
    pub fetch_url: String,
    pub site: Option<String>,
    pub title: Option<String>,
    pub snippet: Option<String>,
    pub published_at: Option<DateTime<Utc>>,
    pub filing_accession: Option<String>,
    pub filing_form: Option<String>,
    pub followed: Followed,
    /// Every sighting came from a social or discussion entry point without a link out:
    /// the lead is the post itself.
    pub inline: bool,
    pub attempted: bool,
    /// Refusals of its site since the site's last readable page, on how many days, and the newest.
    pub refusals: i64,
    pub refused_days: i64,
    pub last_refusal: Option<DateTime<Utc>>,
}

pub struct NewAttempt<'a> {
    pub lead: LeadId,
    pub story: StoryId,
    pub site: Option<&'a str>,
    pub url: &'a str,
    pub final_url: Option<&'a str>,
    pub outcome: Outcome,
    pub reason: &'a str,
    pub http_status: Option<u16>,
    pub content_type: Option<&'a str>,
    pub text_chars: Option<usize>,
    pub body: Option<&'a str>,
    pub rule_version: &'a str,
    pub started_at: DateTime<Utc>,
}

pub struct FetchedDocument<'a> {
    pub kind: &'a str,
    pub title: Option<&'a str>,
    pub text: &'a str,
}

#[derive(Debug, Default)]
pub struct FetchCounts {
    pub outcome: String,
    pub attempts: i64,
    pub sites: i64,
}

/// Entry points whose lead URL is the post or thread itself when it has no `via`.
const INLINE_ENTRY_POINTS: [EntryPoint; 2] = [EntryPoint::Bluesky, EntryPoint::HackerNews];

/// What a screen row followed a lead for; a rule follows only the company's own reports.
/// `source`: the company follows the lead's site.
pub fn followed(
    method: &str,
    general: Option<bool>,
    questions: Vec<i64>,
    source: bool,
) -> Followed {
    Followed {
        primary: method == "rule",
        general: general.unwrap_or(false),
        questions,
        source,
    }
}

impl Store {
    pub async fn fetch_members(&self, company: CompanyId) -> sqlx::Result<Vec<FetchMember>> {
        let inline: Vec<&str> = INLINE_ENTRY_POINTS.iter().map(|e| e.as_str()).collect();
        let rows = sqlx::query!(
            r#"with cur as (
                 select distinct on (ls.lead_id) ls.lead_id, ls.story_id
                 from lead_story ls join story s on s.id = ls.story_id
                 where s.company_id = $1 order by ls.lead_id, ls.id desc),
               scr as (
                 select distinct on (x.lead_id) x.lead_id, x.verdict, x.method, x.general, x.question_ids
                 from lead_screen x where x.company_id = $1 order by x.lead_id, x.id desc),
               inl as (
                 select s.lead_id, bool_and(q.entry_point = any($2) and s.via is null) as inline
                 from lead_sighting s
                 join entry_run r on r.id = s.entry_run_id
                 join search_query q on q.id = r.search_query_id
                 where q.company_id = $1 group by s.lead_id)
             select c.story_id as "story_id!", l.id, l.url, first.url as "fetch_url!",
                    l.site, l.title, l.snippet, l.published_at,
                    l.filing_accession, l.filing_form,
                    scr.method, scr.general, scr.question_ids,
                    coalesce(inl.inline, false) as "inline!",
                    coalesce(sr.refusals, 0) as "refusals!",
                    coalesce(sr.refused_days, 0) as "refused_days!", sr.last_refusal,
                    exists (select 1 from source so join source_standing st on st.source_id = so.id
                            where so.site = l.site and st.company_id = $1 and st.state = 'followed') as "source!",
                    exists (select 1 from fetch_attempt f where f.lead_id = l.id and f.url = first.url) as "attempted!"
             from cur c
             join lead l on l.id = c.lead_id
             join scr on scr.lead_id = c.lead_id and scr.verdict = 'follow'
             cross join lateral (select url from lead_sighting where lead_id = l.id order by id limit 1) first
             left join inl on inl.lead_id = c.lead_id
             left join site_refusals sr on sr.site = l.site
             where not exists (
                 select 1 from cur c2 join document d on d.lead_id = c2.lead_id
                 join scr x on x.lead_id = c2.lead_id and x.verdict = 'follow'
                 where c2.story_id = c.story_id)
             order by c.story_id, l.id"#,
            company,
            &inline as &[&str],
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| FetchMember {
                story: r.story_id,
                lead: r.id,
                url: r.url,
                fetch_url: r.fetch_url,
                site: r.site,
                title: r.title,
                snippet: r.snippet,
                published_at: r.published_at,
                filing_accession: r.filing_accession,
                filing_form: r.filing_form,
                followed: followed(&r.method, r.general, r.question_ids, r.source),
                inline: r.inline,
                attempted: r.attempted,
                refusals: r.refusals,
                refused_days: r.refused_days,
                last_refusal: r.last_refusal,
            })
            .collect())
    }

    /// One transaction: the site's source (created on first sight), the attempt, and the
    /// document when there is one. A URL already stored as a document keeps that document.
    pub async fn save_fetch(
        &self,
        company: CompanyId,
        doc_url: &str,
        a: &NewAttempt<'_>,
        published_at: Option<DateTime<Utc>>,
        filing: Option<(&str, &str)>,
        doc: Option<&FetchedDocument<'_>>,
    ) -> sqlx::Result<()> {
        let mut tx = self.pool.begin().await?;
        let source = match a.site {
            Some(site) => {
                sqlx::query!(
                    "insert into source (site, discovered_via_lead) values ($1, $2) on conflict (site) do nothing",
                    site,
                    a.lead,
                )
                .execute(&mut *tx)
                .await?;
                Some(
                    sqlx::query_scalar!("select id from source where site = $1", site)
                        .fetch_one(&mut *tx)
                        .await?,
                )
            }
            None => None,
        };
        let attempt = sqlx::query_scalar!(
            "insert into fetch_attempt (lead_id, story_id, source_id, url, final_url, outcome, reason,
                http_status, content_type, text_chars, body, rule_version, started_at)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) returning id",
            a.lead,
            a.story,
            source,
            a.url,
            a.final_url,
            a.outcome.as_str(),
            a.reason,
            a.http_status.map(i32::from),
            a.content_type,
            a.text_chars.map(|n| n as i32),
            a.body,
            a.rule_version,
            a.started_at,
        )
        .fetch_one(&mut *tx)
        .await?;
        if let Some(d) = doc {
            sqlx::query!(
                "insert into document (company_id, url, kind, title, published_at, filing_accession,
                    filing_form, content_hash, text, lead_id, source_id, fetch_attempt_id)
                 values ($1, $2, $3, $4, $5, $6, $7, encode(sha256(convert_to($8, 'UTF8')), 'hex'), $8,
                    $9, $10, $11)
                 on conflict (url) do update set lead_id = coalesce(document.lead_id, excluded.lead_id)",
                company,
                doc_url,
                d.kind,
                d.title,
                published_at,
                filing.map(|f| f.0),
                filing.map(|f| f.1),
                d.text,
                a.lead,
                source,
                attempt,
            )
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await
    }

    /// Attempts per outcome for the company's leads, with the number of distinct sites.
    pub async fn fetch_counts(&self, company: CompanyId) -> sqlx::Result<Vec<FetchCounts>> {
        sqlx::query_as!(
            FetchCounts,
            r#"select f.outcome, count(*) as "attempts!", count(distinct f.source_id) as "sites!"
             from fetch_attempt f join story s on s.id = f.story_id
             where s.company_id = $1 group by f.outcome order by 2 desc"#,
            company,
        )
        .fetch_all(&self.pool)
        .await
    }

    /// The company's own 10-Ks and 10-Qs whose text lacks the signature page that ends every
    /// complete one: an earlier fetch was cut off.
    pub async fn truncated_filings(&self, company: CompanyId) -> sqlx::Result<Vec<(i64, String)>> {
        let rows = sqlx::query!(
            r#"select d.id, d.url from document d
               join lead l on l.id = d.lead_id
               join company co on co.cik = l.filing_cik
               where co.id = $1
                 and d.filing_form in ('10-K', '10-Q')
                 and right(d.text, 20000) !~* 'signatures?'
               order by d.id"#,
            company
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|r| (r.id, r.url)).collect())
    }

    /// Replaces a cut-off document's text with a complete one, only if the new text begins with
    /// the old (all but its last 500 characters, where the cut fell), so every quote checked
    /// against the old text still holds. Returns whether it was extended.
    pub async fn extend_document(&self, id: i64, text: &str) -> sqlx::Result<bool> {
        let done = sqlx::query!(
            r#"update document set text = $2, content_hash = encode(sha256(convert_to($2, 'UTF8')), 'hex')
               where id = $1 and length($2) > length(text)
                 and left($2, greatest(length(text) - 500, 0)) = left(text, greatest(length(text) - 500, 0))"#,
            id,
            text,
        )
        .execute(&self.pool)
        .await?;
        Ok(done.rows_affected() == 1)
    }
}
