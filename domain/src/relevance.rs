//! Which stories to read, and how reading is shared out. A headline only says what a lead is
//! worth following for: open questions, or general news. A story counts in the lane of the
//! question most of its leads were followed for. General news needs coverage: a one-off
//! report is never read on general grounds, and the more sites carry a story, the higher it
//! ranks. A site the company follows (`domain::sources`) counts twice, so a report it alone
//! carries is read. Relevance scores come later, from reading the article.

use std::collections::{BTreeMap, HashSet};

/// Sites that must carry a general story before it is read.
pub const MIN_GENERAL_SITES: usize = 2;
/// Where the company's own reports rank among general news: as if this many sites carried them.
pub const PRIMARY_SITES: usize = 8;

/// What a followed lead was followed for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Followed {
    /// The company's own report, followed by rule.
    pub primary: bool,
    pub general: bool,
    pub questions: Vec<i64>,
    /// The lead's site is a source the company follows.
    pub source: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Lane {
    Question(i64),
    General,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StoryScore {
    /// Leads followed for each question.
    pub questions: BTreeMap<i64, usize>,
    pub general: bool,
    pub primary: bool,
    /// Distinct sites, a followed source counting twice.
    pub sites: usize,
}

impl StoryScore {
    pub fn of<'a>(
        members: impl IntoIterator<Item = (Option<&'a str>, &'a Followed)>,
    ) -> StoryScore {
        let mut questions: BTreeMap<i64, usize> = BTreeMap::new();
        let mut sites: HashSet<&str> = HashSet::new();
        let mut sources: HashSet<&str> = HashSet::new();
        let (mut general, mut primary) = (false, false);
        for (site, f) in members {
            if let Some(s) = site {
                sites.insert(s);
                if f.source {
                    sources.insert(s);
                }
            }
            general |= f.general;
            primary |= f.primary;
            for q in &f.questions {
                *questions.entry(*q).or_default() += 1;
            }
        }
        StoryScore {
            questions,
            general,
            primary,
            sites: sites.len() + sources.len(),
        }
    }

    /// The lane the story is read for and its rank there (the sites carrying it); None if it
    /// is not worth reading. Questions come first, then the company's own reports, then
    /// general news with enough coverage.
    pub fn best(&self) -> Option<(Lane, usize)> {
        let sites = self.sites;
        if let Some((q, _)) = self
            .questions
            .iter()
            .max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(a.0)))
        {
            return Some((Lane::Question(*q), sites));
        }
        if self.primary {
            return Some((Lane::General, PRIMARY_SITES.max(sites)));
        }
        (self.general && self.sites >= MIN_GENERAL_SITES).then_some((Lane::General, sites))
    }
}

/// Up to `max` items, taken in turn from each lane, best first within a lane, so no question
/// crowds out the others. Ties keep the input order.
pub fn share<T>(items: impl IntoIterator<Item = (T, Lane, usize)>, max: usize) -> Vec<T> {
    let mut lanes: BTreeMap<Lane, Vec<(usize, T)>> = BTreeMap::new();
    for (item, lane, score) in items {
        lanes.entry(lane).or_default().push((score, item));
    }
    for v in lanes.values_mut() {
        v.reverse();
        v.sort_by_key(|(score, _)| *score);
    }
    let mut out = Vec::new();
    while out.len() < max && lanes.values().any(|v| !v.is_empty()) {
        for v in lanes.values_mut() {
            if out.len() == max {
                break;
            }
            if let Some((_, item)) = v.pop() {
                out.push(item);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(general: bool, questions: &[i64]) -> Followed {
        Followed {
            primary: false,
            general,
            questions: questions.to_vec(),
            source: false,
        }
    }

    #[test]
    fn general_news_needs_coverage_and_ranks_by_it() {
        let g = f(true, &[]);
        assert_eq!(StoryScore::of([(Some("a.com"), &g)]).best(), None);
        assert_eq!(
            StoryScore::of([(Some("a.com"), &g), (Some("a.com"), &g)]).best(),
            None
        );
        let three = StoryScore::of([
            (Some("a.com"), &g),
            (Some("b.com"), &g),
            (Some("c.com"), &g),
        ]);
        assert_eq!(three.best(), Some((Lane::General, 3)));
        let unflagged = f(false, &[]);
        assert_eq!(
            StoryScore::of([(Some("a.com"), &unflagged), (Some("b.com"), &unflagged)]).best(),
            None
        );
    }

    #[test]
    fn a_followed_source_counts_twice() {
        let source = Followed {
            source: true,
            ..f(true, &[])
        };
        assert_eq!(
            StoryScore::of([(Some("heise.de"), &source)]).best(),
            Some((Lane::General, 2))
        );
        let g = f(true, &[]);
        assert_eq!(
            StoryScore::of([(Some("heise.de"), &source), (Some("a.com"), &g)]).best(),
            Some((Lane::General, 3))
        );
    }

    #[test]
    fn a_story_counts_for_the_question_most_leads_were_followed_for() {
        let a = f(true, &[1, 2]);
        let b = f(false, &[2]);
        let s = StoryScore::of([(Some("a.com"), &a), (Some("b.com"), &b)]);
        assert_eq!(s.best(), Some((Lane::Question(2), 2)));
        let one = StoryScore::of([(Some("a.com"), &f(false, &[3]))]);
        assert_eq!(one.best(), Some((Lane::Question(3), 1)));
    }

    #[test]
    fn own_reports_rank_as_widely_carried_news() {
        let own = Followed {
            primary: true,
            general: false,
            questions: vec![],
            source: false,
        };
        let s = StoryScore::of([(Some("sec.gov"), &own)]);
        assert_eq!(s.best(), Some((Lane::General, PRIMARY_SITES)));
    }

    #[test]
    fn lanes_take_turns() {
        let q1 = Lane::Question(1);
        let q2 = Lane::Question(2);
        let items = [
            ('c', q1, 7),
            ('a', q1, 9),
            ('b', q1, 9),
            ('d', q2, 5),
            ('e', Lane::General, 6),
        ];
        assert_eq!(share(items, 4), vec!['a', 'd', 'e', 'b']);
        assert_eq!(share(items, 10), vec!['a', 'd', 'e', 'b', 'c']);
    }
}
