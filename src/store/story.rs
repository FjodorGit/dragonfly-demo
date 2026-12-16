//! Stories and which leads belong to them.

use chrono::{DateTime, Utc};

use super::screen::LeadId;
use super::{CompanyId, Store};

pub type StoryId = i64;

pub struct LeadHeadline {
    pub lead: LeadId,
    pub title: Option<String>,
    pub published_at: Option<DateTime<Utc>>,
    pub filing: bool,
}

/// A lead already in a story, for matching new leads against.
pub struct Member {
    pub story: StoryId,
    pub lead: LeadId,
    pub title: Option<String>,
    pub published_at: Option<DateTime<Utc>>,
    pub filing: bool,
}

pub struct NewStory {
    pub title: String,
    pub first_published_at: Option<DateTime<Utc>>,
}

/// A lead's story: one already stored, or the n-th of the new stories saved with it.
pub enum StoryRef {
    Stored(StoryId),
    New(usize),
}

pub struct NewAssignment {
    pub lead: LeadId,
    pub story: StoryRef,
    pub similarity: Option<f32>,
}

#[derive(Debug, Default)]
pub struct StoryCounts {
    pub stories: i64,
    pub multi: i64,
    /// Stories whose every lead is an unresolved Google News redirect.
    pub google_only: i64,
    pub leads: i64,
}

impl Store {
    /// Leads to follow for the company that are in none of its stories, oldest first.
    pub async fn leads_to_group(&self, company: CompanyId) -> sqlx::Result<Vec<LeadHeadline>> {
        let rows = sqlx::query!(
            r#"select l.id, coalesce(l.title, left(l.snippet, 200)) as title, l.published_at,
                    l.filing_accession is not null as "filing!"
             from lead l
             where (select x.verdict from lead_screen x
                    where x.lead_id = l.id and x.company_id = $1
                    order by x.id desc limit 1) = 'follow'
               and not exists (
                 select 1 from lead_story ls join story s on s.id = ls.story_id
                 where ls.lead_id = l.id and s.company_id = $1)
             order by l.published_at nulls last, l.id"#,
            company,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| LeadHeadline {
                lead: r.id,
                title: r.title,
                published_at: r.published_at,
                filing: r.filing,
            })
            .collect())
    }

    /// Current members of the company's stories that started after `since`.
    pub async fn story_members(
        &self,
        company: CompanyId,
        since: DateTime<Utc>,
    ) -> sqlx::Result<Vec<Member>> {
        let rows = sqlx::query!(
            r#"with current as (
                 select distinct on (ls.lead_id) ls.lead_id, ls.story_id
                 from lead_story ls join story s on s.id = ls.story_id
                 where s.company_id = $1 order by ls.lead_id, ls.id desc)
             select c.story_id, c.lead_id, coalesce(l.title, left(l.snippet, 200)) as title,
                    l.published_at, l.filing_accession is not null as "filing!"
             from current c
             join story s on s.id = c.story_id
             join lead l on l.id = c.lead_id
             where s.first_published_at is null or s.first_published_at >= $2"#,
            company,
            since,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| Member {
                story: r.story_id,
                lead: r.lead_id,
                title: r.title,
                published_at: r.published_at,
                filing: r.filing,
            })
            .collect())
    }

    /// Filings that share their current story with other leads, which headline/1 allowed.
    pub async fn misgrouped_filings(&self, company: CompanyId) -> sqlx::Result<Vec<LeadHeadline>> {
        let rows = sqlx::query!(
            r#"with current as (
                 select distinct on (ls.lead_id) ls.lead_id, ls.story_id
                 from lead_story ls join story s on s.id = ls.story_id
                 where s.company_id = $1 order by ls.lead_id, ls.id desc),
               sized as (select story_id, count(*) as n from current group by story_id)
             select l.id, coalesce(l.title, left(l.snippet, 200)) as title, l.published_at
             from current c
             join sized z using (story_id)
             join lead l on l.id = c.lead_id
             where z.n > 1 and l.filing_accession is not null
             order by l.published_at nulls last, l.id"#,
            company,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| LeadHeadline {
                lead: r.id,
                title: r.title,
                published_at: r.published_at,
                filing: true,
            })
            .collect())
    }

    pub async fn save_grouping(
        &self,
        company: CompanyId,
        stories: &[NewStory],
        assignments: &[NewAssignment],
        rule_version: &str,
    ) -> sqlx::Result<()> {
        let mut tx = self.pool.begin().await?;
        let mut ids = Vec::with_capacity(stories.len());
        for s in stories {
            let id = sqlx::query_scalar!(
                "insert into story (company_id, title, first_published_at) values ($1, $2, $3) returning id",
                company,
                s.title,
                s.first_published_at,
            )
            .fetch_one(&mut *tx)
            .await?;
            ids.push(id);
        }
        for a in assignments {
            let story = match a.story {
                StoryRef::Stored(id) => id,
                StoryRef::New(i) => ids[i],
            };
            sqlx::query!(
                "insert into lead_story (lead_id, story_id, method, similarity, rule_version)
                 values ($1, $2, 'headline', $3, $4)",
                a.lead,
                story,
                a.similarity,
                rule_version,
            )
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await
    }

    pub async fn story_counts(&self, company: CompanyId) -> sqlx::Result<StoryCounts> {
        let r = sqlx::query!(
            r#"with current as (
                 select distinct on (ls.lead_id) ls.lead_id, ls.story_id
                 from lead_story ls join story s on s.id = ls.story_id
                 where s.company_id = $1 order by ls.lead_id, ls.id desc),
               per_story as (
                 select c.story_id, count(*) as n,
                        bool_and(l.url like 'https://news.google.com/%') as google_only
                 from current c join lead l on l.id = c.lead_id group by c.story_id)
             select count(*) as "stories!",
                    count(*) filter (where n > 1) as "multi!",
                    count(*) filter (where google_only) as "google_only!",
                    coalesce(sum(n), 0)::bigint as "leads!"
             from per_story"#,
            company,
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(StoryCounts {
            stories: r.stories,
            multi: r.multi,
            google_only: r.google_only,
            leads: r.leads,
        })
    }
}
