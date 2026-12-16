//! The `group` job: put followed leads into provisional stories by headline, before fetching,
//! so each story is fetched once and Google News leads with a direct copy need no resolving.

use std::collections::HashMap;

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use domain::story::{Headline, Placement, RULE_VERSION, Story, place, window};

use crate::store::story::{NewAssignment, NewStory, StoryRef};
use crate::store::{CompanyId, Store};

const UNTITLED: &str = "(untitled)";

#[derive(Debug, Default)]
pub struct Summary {
    pub leads: usize,
    pub joined: usize,
    pub new_stories: usize,
    /// Filings taken out of a shared story into their own.
    pub moved: usize,
}

pub async fn group(store: &Store, company: CompanyId) -> Result<Summary> {
    let _lock = store
        .try_lock("group")
        .await?
        .context("another group is running")?;
    let mut leads = store.leads_to_group(company).await?;
    let misgrouped = store.misgrouped_filings(company).await?;
    let mut summary = Summary {
        leads: leads.len(),
        moved: misgrouped.len(),
        ..Default::default()
    };
    leads.extend(misgrouped);
    if leads.is_empty() {
        return Ok(summary);
    }
    let oldest = leads
        .iter()
        .filter_map(|l| l.published_at)
        .min()
        .unwrap_or_else(Utc::now);

    // Stored stories that new leads could still join.
    let mut stories: Vec<Story> = Vec::new();
    let mut index: HashMap<i64, usize> = HashMap::new();
    for m in store.story_members(company, oldest - window()).await? {
        let i = *index.entry(m.story).or_insert_with(|| {
            stories.push(Story {
                id: Some(m.story),
                members: Vec::new(),
            });
            stories.len() - 1
        });
        stories[i].members.push(Headline::new(
            m.lead,
            m.title.as_deref().unwrap_or_default(),
            m.published_at,
            m.filing,
        ));
    }
    let stored = stories.len();

    let mut titles: Vec<(String, Option<DateTime<Utc>>)> = Vec::new();
    let mut assignments = Vec::new();
    for l in &leads {
        let title = l.title.as_deref().unwrap_or_default();
        let h = Headline::new(l.lead, title, l.published_at, l.filing);
        let (story, similarity) = match place(&mut stories, h) {
            Placement::Joined { story, similarity } => {
                summary.joined += 1;
                (story, Some(similarity as f32))
            }
            Placement::Started { story } => {
                let t = title.trim();
                titles.push((
                    if t.is_empty() {
                        UNTITLED.into()
                    } else {
                        t.chars().take(300).collect()
                    },
                    l.published_at,
                ));
                (story, None)
            }
        };
        assignments.push(NewAssignment {
            lead: l.lead,
            story: match stories[story].id {
                Some(id) => StoryRef::Stored(id),
                None => StoryRef::New(story - stored),
            },
            similarity,
        });
    }

    let new_stories: Vec<NewStory> = titles
        .into_iter()
        .map(|(title, first_published_at)| NewStory {
            title,
            first_published_at,
        })
        .collect();
    summary.new_stories = new_stories.len();
    store
        .save_grouping(company, &new_stories, &assignments, RULE_VERSION)
        .await?;
    Ok(summary)
}
