//! Provisional stories from headlines alone, before anything is fetched. Precision over
//! recall: only near-identical headlines close in time are grouped; a model confirms later.

use std::collections::HashSet;

use chrono::{DateTime, Duration, Utc};

pub const RULE_VERSION: &str = "headline/2";
pub const MIN_SIMILARITY: f64 = 0.6;
/// Headlines this short match only when their words are the same.
const MIN_WORDS: usize = 4;
const MAX_SUFFIX_WORDS: usize = 4;

pub fn window() -> Duration {
    Duration::days(3)
}

const STOPWORDS: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "by", "for", "from", "has", "have", "in", "is",
    "it", "its", "of", "on", "or", "that", "the", "this", "to", "was", "will", "with", "der",
    "die", "das", "und", "le", "la", "les", "de", "des", "et", "el", "en", "y",
];

/// Content words of a headline, without a trailing " - Publisher" or " | Publisher".
pub fn words(title: &str) -> Vec<String> {
    content_words(strip_suffix(title))
}

/// The distinct words of a text in order, lowercase, singular, without stopwords.
pub fn content_words(text: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    text.split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .filter(|w| !w.is_empty() && !STOPWORDS.contains(&w.as_str()))
        .map(|w| match w.strip_suffix('s') {
            Some(stem) if stem.chars().count() >= 3 => stem.to_string(),
            _ => w,
        })
        .filter(|w| seen.insert(w.clone()))
        .collect()
}

fn strip_suffix(title: &str) -> &str {
    let cut = [" | ", " - ", " – ", " — "]
        .iter()
        .filter_map(|sep| title.rfind(sep).map(|i| (i, sep.len())))
        .max_by_key(|(i, _)| *i);
    match cut {
        Some((i, len)) => {
            let (head, tail) = (&title[..i], &title[i + len..]);
            let count = |s: &str| s.split_whitespace().count();
            if count(tail) <= MAX_SUFFIX_WORDS && count(head) >= MIN_WORDS {
                head
            } else {
                title
            }
        }
        None => title,
    }
}

/// Dice coefficient over word sets; short headlines must match exactly.
pub fn similarity(a: &[String], b: &[String]) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let sa: HashSet<&String> = a.iter().collect();
    let sb: HashSet<&String> = b.iter().collect();
    if sa.len() < MIN_WORDS || sb.len() < MIN_WORDS {
        return if sa == sb { 1.0 } else { 0.0 };
    }
    let shared = sa.intersection(&sb).count();
    2.0 * shared as f64 / (sa.len() + sb.len()) as f64
}

#[derive(Debug, Clone, PartialEq)]
pub struct Headline {
    pub lead: i64,
    pub words: Vec<String>,
    pub at: Option<DateTime<Utc>>,
}

impl Headline {
    /// A filing is its own story: filings of one form share a title ("4: Statement of changes in
    /// beneficial ownership") without being about the same thing. Without words it matches nothing.
    pub fn new(lead: i64, title: &str, at: Option<DateTime<Utc>>, filing: bool) -> Headline {
        Headline {
            lead,
            words: if filing { Vec::new() } else { words(title) },
            at,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Story {
    /// None until stored.
    pub id: Option<i64>,
    pub members: Vec<Headline>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Placement {
    Joined { story: usize, similarity: f64 },
    Started { story: usize },
}

fn close(a: Option<DateTime<Utc>>, b: Option<DateTime<Utc>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => (a - b).abs() <= window(),
        _ => true,
    }
}

/// Joins the story with the most similar close-in-time member, or starts a new one.
/// Feed headlines oldest first, so a story's first member is its earliest report.
pub fn place(stories: &mut Vec<Story>, h: Headline) -> Placement {
    let mut best: Option<(usize, f64)> = None;
    for (i, s) in stories.iter().enumerate() {
        for m in &s.members {
            if !close(m.at, h.at) {
                continue;
            }
            let sim = similarity(&m.words, &h.words);
            if sim >= MIN_SIMILARITY && best.is_none_or(|(_, b)| sim > b) {
                best = Some((i, sim));
            }
        }
    }
    match best {
        Some((story, similarity)) => {
            stories[story].members.push(h);
            Placement::Joined { story, similarity }
        }
        None => {
            stories.push(Story {
                id: None,
                members: vec![h],
            });
            Placement::Started {
                story: stories.len() - 1,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at(day: u32) -> Option<DateTime<Utc>> {
        Some(Utc.with_ymd_and_hms(2026, 12, day, 12, 0, 0).unwrap())
    }

    fn h(lead: i64, title: &str, day: u32) -> Headline {
        Headline {
            lead,
            words: words(title),
            at: at(day),
        }
    }

    #[test]
    fn words_drop_publisher_suffix_and_stopwords() {
        assert_eq!(
            words("Klassisches Outlook bleibt bis mindestens 2035 | heise online"),
            [
                "klassische",
                "outlook",
                "bleibt",
                "bis",
                "mindesten",
                "2035"
            ]
        );
        assert_eq!(
            words("Microsoft cuts jobs - Reuters"),
            ["microsoft", "cut", "job", "reuter"]
        );
        assert_eq!(words("A - B"), ["b"]);
    }

    #[test]
    fn syndicated_headlines_match_and_different_ones_do_not() {
        let a = words("Microsoft Outage Affects Cloud Services, a Month After Major Disruption");
        let b =
            words("Microsoft outage affects cloud services a month after major disruption - NYT");
        let c = words("Microsoft extends support for classic Outlook until 2035");
        assert_eq!(similarity(&a, &b), 1.0);
        assert!(similarity(&a, &c) < MIN_SIMILARITY);
    }

    #[test]
    fn short_headlines_need_the_same_words() {
        assert_eq!(similarity(&words("Azure down"), &words("Azure down!")), 1.0);
        assert_eq!(similarity(&words("Azure down"), &words("Azure up")), 0.0);
    }

    #[test]
    fn filings_never_share_a_story() {
        let mut stories = Vec::new();
        let title = "4: STATEMENT OF CHANGES IN BENEFICIAL OWNERSHIP OF SECURITIES";
        for lead in 1..=3 {
            let p = place(&mut stories, Headline::new(lead, title, at(1), true));
            assert!(matches!(p, Placement::Started { .. }));
        }
        let news = Headline::new(4, title, at(1), false);
        assert!(matches!(
            place(&mut stories, news),
            Placement::Started { story: 3 }
        ));
    }

    #[test]
    fn placement_respects_similarity_and_time() {
        let mut stories = Vec::new();
        let first = "Microsoft signs 10 billion dollar cloud deal with OpenAI rival";
        assert_eq!(
            place(&mut stories, h(1, first, 1)),
            Placement::Started { story: 0 }
        );
        let copy = "Microsoft signs $10 billion cloud deal with OpenAI rival";
        assert!(matches!(
            place(&mut stories, h(2, copy, 2)),
            Placement::Joined { story: 0, .. }
        ));
        assert_eq!(
            place(&mut stories, h(3, copy, 9)),
            Placement::Started { story: 1 }
        );
        let other = "GitHub Copilot adds support for interactive MCP apps";
        assert_eq!(
            place(&mut stories, h(4, other, 2)),
            Placement::Started { story: 2 }
        );
        assert_eq!(stories[0].members.len(), 2);
    }
}
