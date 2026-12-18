//! What to fetch next and how a fetch went. Stories are ranked, each story gets its best
//! untried leads, and every response is classified before anything reads its text.

use std::collections::HashSet;

use chrono::{DateTime, Utc};
use serde::Serialize;
use url::Url;

use crate::relevance::{Followed, Lane, StoryScore, share};
use crate::sources::Health;

pub const RULE_VERSION: &str = "fetch/1";
/// Leads tried per story and run; the second only when the first fails.
pub const MAX_TRIES: usize = 2;
/// Less readable text than this is not an article.
pub const MIN_ARTICLE_CHARS: usize = 500;
/// A paywall teaser is short; past this, paywall words are page furniture.
const TEASER_CHARS: usize = 1500;
const GOOGLE_NEWS_HOST: &str = "news.google.com";

const BOT_CHECK: &[&str] = &[
    "cf-chl",
    "challenge-platform",
    "captcha",
    "are you a robot",
    "verify you are human",
    "access denied",
    "enable javascript and cookies",
    "datadome",
    "perimeterx",
];

const PAYWALL: &[&str] = &[
    "subscribe to continue",
    "subscribe to read",
    "subscribers only",
    "subscriber-only",
    "already a subscriber",
    "to continue reading",
    "sign in to continue",
    "log in to continue",
    "create a free account",
    "paywall",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    /// An article on the open web.
    Web,
    /// An SEC filing document.
    Filing,
    /// The lead is itself the content: a post or discussion thread whose text we already have.
    Inline,
    /// A Google News redirect; needs resolving before it can be fetched.
    Redirect,
}

impl Access {
    pub fn of(url: &Url, filing: bool, inline: bool) -> Access {
        if filing {
            Access::Filing
        } else if url.host_str() == Some(GOOGLE_NEWS_HOST) {
            Access::Redirect
        } else if inline {
            Access::Inline
        } else {
            Access::Web
        }
    }

    fn preference(self) -> u8 {
        match self {
            Access::Web | Access::Filing => 0,
            Access::Inline => 1,
            Access::Redirect => 2,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub lead: i64,
    pub access: Access,
    pub site: Option<String>,
    pub published_at: Option<DateTime<Utc>>,
    pub followed: Followed,
    /// Fetched before, whatever the outcome.
    pub attempted: bool,
    /// Of its site, shared by every company.
    pub health: Health,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StoryLeads {
    pub story: i64,
    pub members: Vec<Candidate>,
}

/// The lane a story counts for and its score there; None if it is not worth reading.
fn priority(members: &[Candidate]) -> Option<(Lane, usize)> {
    StoryScore::of(members.iter().map(|c| (c.site.as_deref(), &c.followed))).best()
}

/// Untried leads worth fetching, best first: an article or filing before a post, the
/// earliest report before later copies. A demoted site comes last, and only once its wait is over.
pub fn order(members: &[Candidate]) -> Vec<&Candidate> {
    let mut out: Vec<&Candidate> = members
        .iter()
        .filter(|c| {
            !c.attempted && c.access != Access::Redirect && !matches!(c.health, Health::Waiting(_))
        })
        .collect();
    out.sort_by_key(|c| {
        (
            c.health == Health::Retry,
            c.access.preference(),
            c.published_at.is_none(),
            c.published_at,
            c.lead,
        )
    });
    out
}

/// Both resolving and fetching share their budget across lanes, newest first on ties.
pub(crate) fn ranked<'a>(
    stories: impl Iterator<Item = &'a StoryLeads>,
    max: usize,
) -> Vec<&'a StoryLeads> {
    let mut ranked: Vec<_> = stories
        .filter_map(|s| {
            let (lane, score) = priority(&s.members)?;
            let newest = s.members.iter().filter_map(|c| c.published_at).max();
            Some((s, lane, score, newest))
        })
        .collect();
    ranked.sort_by(|a, b| b.3.cmp(&a.3).then(a.0.story.cmp(&b.0.story)));
    share(
        ranked
            .into_iter()
            .map(|(s, lane, score, _)| (s, lane, score)),
        max,
    )
}

pub(crate) fn fetchable(story: &StoryLeads) -> bool {
    !order(&story.members).is_empty()
}

/// Up to `MAX_TRIES` leads to try in turn for each selected story. A demoted site gets one lead
/// per run to test it.
pub fn plan(stories: &[StoryLeads], max: usize) -> Vec<(i64, Vec<i64>)> {
    let mut retried: HashSet<&str> = HashSet::new();
    ranked(stories.iter().filter(|s| fetchable(s)), max)
        .into_iter()
        .map(|s| {
            let picks = order(&s.members)
                .into_iter()
                .filter(|c| {
                    c.health != Health::Retry
                        || c.site.as_deref().is_none_or(|site| retried.insert(site))
                })
                .take(MAX_TRIES)
                .map(|c| c.lead)
                .collect();
            (s.story, picks)
        })
        .filter(|(_, picks): &(i64, Vec<i64>)| !picks.is_empty())
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Ok,
    Paywall,
    /// Refused: 401, 403, 429, 451, LinkedIn's 999, or a bot check.
    Blocked,
    /// 404 or 410.
    Gone,
    /// Not HTML, or too little readable text.
    NotArticle,
    /// robots.txt disallows us.
    Robots,
    /// Network failure, timeout or another HTTP status.
    Error,
}

impl Outcome {
    pub const ALL: [Outcome; 7] = [
        Outcome::Ok,
        Outcome::Paywall,
        Outcome::Blocked,
        Outcome::Gone,
        Outcome::NotArticle,
        Outcome::Robots,
        Outcome::Error,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Outcome::Ok => "ok",
            Outcome::Paywall => "paywall",
            Outcome::Blocked => "blocked",
            Outcome::Gone => "gone",
            Outcome::NotArticle => "not_article",
            Outcome::Robots => "robots",
            Outcome::Error => "error",
        }
    }
}

/// What came back, with the length of the text extraction found in it.
#[derive(Debug, Clone, Copy, Default)]
pub struct Response<'a> {
    /// None when no response arrived.
    pub status: Option<u16>,
    pub content_type: Option<&'a str>,
    pub body: &'a str,
    pub text_chars: usize,
}

pub fn classify(r: &Response<'_>) -> (Outcome, String) {
    let Some(status) = r.status else {
        return (Outcome::Error, "no response".into());
    };
    match status {
        401 | 403 | 407 | 429 | 451 | 999 => return (Outcome::Blocked, format!("HTTP {status}")),
        404 | 410 => return (Outcome::Gone, format!("HTTP {status}")),
        200..=299 => {}
        _ => return (Outcome::Error, format!("HTTP {status}")),
    }
    let content_type = r.content_type.unwrap_or_default().to_ascii_lowercase();
    let textual = content_type.is_empty()
        || content_type.contains("html")
        || content_type.contains("xml")
        || content_type.starts_with("text/");
    if !textual {
        return (Outcome::NotArticle, content_type);
    }
    let short = r.text_chars < MIN_ARTICLE_CHARS;
    let teaser = r.text_chars < TEASER_CHARS;
    if short || teaser {
        let lower = r.body.to_lowercase();
        if short && let Some(m) = BOT_CHECK.iter().find(|m| lower.contains(*m)) {
            return (Outcome::Blocked, format!("bot check ({m})"));
        }
        if let Some(m) = PAYWALL.iter().find(|m| lower.contains(*m)) {
            return (
                Outcome::Paywall,
                format!("{} characters, \"{m}\"", r.text_chars),
            );
        }
    }
    if short {
        return (
            Outcome::NotArticle,
            format!("{} characters of text", r.text_chars),
        );
    }
    (Outcome::Ok, format!("{} characters", r.text_chars))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at(day: u32) -> Option<DateTime<Utc>> {
        Some(Utc.with_ymd_and_hms(2026, 12, day, 12, 0, 0).unwrap())
    }

    fn c(lead: i64, access: Access, day: u32, general: Option<bool>) -> Candidate {
        Candidate {
            lead,
            access,
            site: Some(format!("site{lead}.com")),
            published_at: at(day),
            followed: Followed {
                primary: general.is_none(),
                general: general.unwrap_or(false),
                questions: vec![],
                source: false,
            },
            attempted: false,
            health: Health::Good,
        }
    }

    #[test]
    fn access_from_url() {
        let u = |s: &str| Url::parse(s).unwrap();
        assert_eq!(
            Access::of(&u("https://news.google.com/rss/articles/x"), false, false),
            Access::Redirect
        );
        assert_eq!(
            Access::of(&u("https://www.sec.gov/x.htm"), true, false),
            Access::Filing
        );
        assert_eq!(
            Access::of(&u("https://bsky.app/profile/a/post/b"), false, true),
            Access::Inline
        );
        assert_eq!(
            Access::of(&u("https://example.com/a"), false, false),
            Access::Web
        );
    }

    #[test]
    fn order_prefers_articles_then_the_earliest() {
        let mut members = vec![
            c(1, Access::Inline, 1, Some(true)),
            c(2, Access::Web, 3, Some(true)),
            c(3, Access::Web, 2, Some(true)),
            c(4, Access::Redirect, 1, Some(true)),
            c(5, Access::Web, 1, Some(true)),
        ];
        members[4].attempted = true;
        let ids: Vec<i64> = order(&members).iter().map(|c| c.lead).collect();
        assert_eq!(ids, vec![3, 2, 1]);
    }

    #[test]
    fn plan_shares_out_lanes_and_drops_what_is_not_worth_reading() {
        let q = |lead, day, question| {
            let mut x = c(lead, Access::Web, day, Some(false));
            x.followed.questions = vec![question];
            x
        };
        let story = |story, members| StoryLeads { story, members };
        let stories = [
            story(10, vec![c(1, Access::Web, 1, Some(true))]),
            story(11, vec![q(2, 1, 1)]),
            story(12, vec![q(3, 1, 1), q(4, 2, 1), q(5, 3, 1)]),
            story(13, vec![q(6, 1, 2)]),
            story(
                14,
                vec![
                    c(7, Access::Web, 1, Some(true)),
                    c(8, Access::Web, 2, Some(true)),
                ],
            ),
            story(
                15,
                vec![
                    c(9, Access::Redirect, 1, Some(true)),
                    c(10, Access::Redirect, 1, Some(true)),
                ],
            ),
            story(16, vec![c(11, Access::Filing, 1, None)]),
        ];
        let p = plan(&stories, 4);
        assert_eq!(
            p,
            vec![
                (12, vec![3, 4]),
                (13, vec![6]),
                (16, vec![11]),
                (11, vec![2])
            ]
        );
        let all: Vec<i64> = plan(&stories, 10).into_iter().map(|(s, _)| s).collect();
        assert_eq!(all, vec![12, 13, 16, 11, 14]);
    }

    #[test]
    fn a_demoted_site_waits_then_gets_one_test_per_run() {
        let demoted = |lead, day, health| Candidate {
            site: Some("theregister.com".into()),
            health,
            ..c(lead, Access::Web, day, Some(true))
        };
        let wait = Health::Waiting(at(30).unwrap());
        let story = |story, members| StoryLeads { story, members };
        let stories = [
            story(
                1,
                vec![demoted(1, 1, wait), c(2, Access::Web, 2, Some(true))],
            ),
            story(2, vec![demoted(3, 1, wait), demoted(4, 1, wait)]),
        ];
        assert_eq!(plan(&stories, 10), vec![(1, vec![2])]);

        let retry = |lead| demoted(lead, 1, Health::Retry);
        let stories = [
            story(1, vec![retry(1), c(2, Access::Web, 2, Some(true))]),
            story(2, vec![retry(3), c(5, Access::Web, 3, Some(true))]),
            story(3, vec![retry(4), retry(6)]),
        ];
        assert_eq!(plan(&stories, 10), vec![(2, vec![5, 3]), (1, vec![2])]);
    }

    fn response(status: Option<u16>, body: &str, text_chars: usize) -> Response<'_> {
        Response {
            status,
            content_type: Some("text/html; charset=utf-8"),
            body,
            text_chars,
        }
    }

    #[test]
    fn classification() {
        let kind = |r: Response<'_>| classify(&r).0;
        assert_eq!(kind(response(None, "", 0)), Outcome::Error);
        assert_eq!(kind(response(Some(403), "", 0)), Outcome::Blocked);
        assert_eq!(kind(response(Some(999), "", 0)), Outcome::Blocked);
        assert_eq!(kind(response(Some(404), "", 0)), Outcome::Gone);
        assert_eq!(kind(response(Some(500), "", 0)), Outcome::Error);
        assert_eq!(
            kind(response(Some(200), "<div id=challenge-platform>", 40)),
            Outcome::Blocked
        );
        assert_eq!(
            kind(response(Some(200), "Subscribe to continue reading", 800)),
            Outcome::Paywall
        );
        assert_eq!(
            kind(response(Some(200), "<p>menu</p>", 120)),
            Outcome::NotArticle
        );
        assert_eq!(
            kind(response(Some(200), "footer: paywall-free since 1999", 5000)),
            Outcome::Ok
        );
        assert_eq!(
            kind(response(Some(200), "captcha in a long article", 3000)),
            Outcome::Ok
        );
        let pdf = Response {
            content_type: Some("application/pdf"),
            ..response(Some(200), "", 0)
        };
        assert_eq!(kind(pdf), Outcome::NotArticle);
    }
}
