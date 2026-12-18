//! Which Google News links to resolve: only for stories with nothing else left to fetch.

use crate::fetch::{StoryLeads, fetchable, ranked};

pub fn waiting(story: &StoryLeads) -> bool {
    !fetchable(story) && story.members.iter().any(|c| !c.attempted)
}

/// One lead per story, the earliest report, for at most `max` stories worth reading, best first.
/// For a redirect, `attempted` means that resolving it failed.
pub fn to_resolve(stories: &[StoryLeads], max: usize) -> Vec<i64> {
    ranked(stories.iter().filter(|s| waiting(s)), max)
        .into_iter()
        .filter_map(|s| {
            s.members
                .iter()
                .filter(|c| !c.attempted)
                .min_by_key(|c| (c.published_at.is_none(), c.published_at, c.lead))
                .map(|c| c.lead)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fetch::{Access, Candidate};
    use crate::relevance::Followed;
    use chrono::{TimeZone, Utc};

    fn c(lead: i64, access: Access, day: u32, on_question: bool, attempted: bool) -> Candidate {
        Candidate {
            lead,
            access,
            site: None,
            published_at: Some(Utc.with_ymd_and_hms(2026, 12, day, 12, 0, 0).unwrap()),
            followed: Followed {
                primary: false,
                general: false,
                questions: if on_question { vec![1] } else { vec![] },
                source: false,
            },
            attempted,
            health: Default::default(),
        }
    }

    #[test]
    fn resolution_budget_is_shared_across_questions() {
        let stories = [1, 2, 3].map(|id| {
            let mut lead = c(id, Access::Redirect, id as u32, true, false);
            lead.followed.questions = vec![if id == 1 { 2 } else { 1 }];
            StoryLeads {
                story: id,
                members: vec![lead],
            }
        });
        assert_eq!(to_resolve(&stories, 2), [3, 1]);
    }

    #[test]
    fn only_stories_without_another_way_in() {
        use Access::{Redirect, Web};
        let stories = [
            vec![c(1, Redirect, 1, true, false), c(2, Web, 1, true, false)],
            vec![
                c(3, Redirect, 2, true, false),
                c(4, Redirect, 1, true, false),
            ],
            vec![c(5, Redirect, 1, true, false), c(6, Web, 1, true, true)],
            vec![c(7, Redirect, 1, true, true)],
            vec![c(8, Redirect, 1, false, false)],
        ]
        .into_iter()
        .enumerate()
        .map(|(i, members)| StoryLeads {
            story: i as i64,
            members,
        })
        .collect::<Vec<_>>();
        assert_eq!(to_resolve(&stories, 10), [4, 5]);
        assert_eq!(to_resolve(&stories, 1), [4]);
    }
}
