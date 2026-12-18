//! How a publisher gains attention and loses it.
//!
//! Health is shared by every company: after three refusals in a row (robots.txt, a block, a
//! paywall) a site's leads wait a day, and each further day it refuses us doubles the wait, up to
//! a week.
//! Following is per company: a site that gave two documents with original claims that help
//! answer a question is followed. Its stories rank higher, and its feed is polled. A followed
//! site with no such document for 30 days goes quiet, and polling stops until it earns two again.
//! A site rated a farm, social or relay is never followed, whatever it gave.

use chrono::{DateTime, Duration, Utc};

use crate::fetch::Outcome;
use crate::tier::{Tier, Trust};

pub const RULE_VERSION: &str = "sources/3";
pub const REFUSALS_TO_DEMOTE: i64 = 3;
pub const FIRST_WAIT: Duration = Duration::days(1);
pub const MAX_WAIT: Duration = Duration::days(7);
pub const USEFUL_TO_FOLLOW: usize = 2;
pub const QUIET_AFTER: Duration = Duration::days(30);

/// Hosts that carry many publishers' or people's content, or only redirect to it: never
/// followed. The company's own filings are followed by rule instead.
const PLATFORMS: &[&str] = &[
    "bsky.app",
    "x.com",
    "twitter.com",
    "linkedin.com",
    "lnkd.in",
    "reddit.com",
    "news.ycombinator.com",
    "youtube.com",
    "youtu.be",
    "github.com",
    "medium.com",
    "substack.com",
    "msn.com",
    "aol.com",
    "yahoo.com",
    "news.google.com",
    "buff.ly",
    "dlvr.it",
    "bit.ly",
    "ow.ly",
    "t.co",
    "ift.tt",
    "sec.gov",
];

pub fn is_refusal(o: Outcome) -> bool {
    matches!(o, Outcome::Robots | Outcome::Blocked | Outcome::Paywall)
}

pub fn followable(site: &str) -> bool {
    !PLATFORMS
        .iter()
        .any(|p| site == *p || site.strip_suffix(p).is_some_and(|s| s.ends_with('.')))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Health {
    #[default]
    Good,
    /// Demoted, but its wait is over: one lead may test it.
    Retry,
    /// Demoted until then.
    Waiting(DateTime<Utc>),
}

/// When a site with these refusals since its last readable fetch, on this many days, may be tried
/// again. Pages refused together in one run count as one try.
pub fn retry_at(
    refusals: i64,
    refused_days: i64,
    last_refusal: DateTime<Utc>,
) -> Option<DateTime<Utc>> {
    (refusals >= REFUSALS_TO_DEMOTE).then(|| {
        let doublings = (refused_days - 1).clamp(0, 3) as u32;
        last_refusal + (FIRST_WAIT * 2i32.pow(doublings)).min(MAX_WAIT)
    })
}

pub fn health(
    refusals: i64,
    refused_days: i64,
    last_refusal: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> Health {
    match last_refusal.and_then(|l| retry_at(refusals, refused_days, l)) {
        None => Health::Good,
        Some(at) if now >= at => Health::Retry,
        Some(at) => Health::Waiting(at),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    Followed,
    Quiet,
}

impl Standing {
    pub fn as_str(self) -> &'static str {
        match self {
            Standing::Followed => "followed",
            Standing::Quiet => "quiet",
        }
    }

    pub fn parse(s: &str) -> Option<Standing> {
        match s {
            "followed" => Some(Standing::Followed),
            "quiet" => Some(Standing::Quiet),
            _ => None,
        }
    }
}

/// The new standing of a site for one company and why, if it changes. `useful` holds when each
/// useful document was stored; `current` the standing and since when.
pub fn follow(
    site: &str,
    tier: Option<Tier>,
    current: Option<(Standing, DateTime<Utc>)>,
    useful: &[DateTime<Utc>],
    now: DateTime<Utc>,
) -> Option<(Standing, String)> {
    if let Some(t) = tier.filter(|t| t.trust() == Trust::Low) {
        let followed = matches!(current, Some((Standing::Followed, _)));
        return followed.then(|| (Standing::Quiet, format!("rated {t}, so not followed")));
    }
    match current {
        Some((Standing::Followed, since)) => {
            let last = useful.iter().copied().max().map_or(since, |u| u.max(since));
            (now - last > QUIET_AFTER).then(|| {
                (
                    Standing::Quiet,
                    format!(
                        "no document with an original claim that helps answer a question since {}",
                        last.date_naive()
                    ),
                )
            })
        }
        _ if !followable(site) => None,
        current => {
            let since = current.map(|(_, s)| s);
            let n = useful
                .iter()
                .filter(|u| since.is_none_or(|s| **u > s))
                .count();
            (n >= USEFUL_TO_FOLLOW).then(|| {
                (
                    Standing::Followed,
                    format!(
                        "{n} documents with original claims that help answer a question{}",
                        if since.is_some() {
                            " since it went quiet"
                        } else {
                            ""
                        }
                    ),
                )
            })
        }
    }
}

/// The feed a page announces with `<link rel="alternate" type="application/rss+xml" href=…>`
/// (or Atom), resolved against the page's URL.
pub fn announced_feed(html: &str, page: &url::Url) -> Option<url::Url> {
    let lower = html.to_ascii_lowercase();
    let mut rest = 0;
    while let Some(i) = lower[rest..].find("<link") {
        let start = rest + i;
        let end = lower[start..].find('>').map_or(lower.len(), |e| start + e);
        let tag = &html[start..end];
        let tag_lower = &lower[start..end];
        rest = end;
        let is_feed = tag_lower.contains("alternate")
            && (tag_lower.contains("application/rss+xml")
                || tag_lower.contains("application/atom+xml"));
        if let Some(href) = is_feed.then(|| attribute(tag, tag_lower, "href")).flatten()
            && let Ok(u) = page.join(&href.replace("&amp;", "&"))
        {
            return Some(u);
        }
    }
    None
}

fn attribute(tag: &str, tag_lower: &str, name: &str) -> Option<String> {
    let mut from = 0;
    while let Some(i) = tag_lower[from..].find(name) {
        let at = from + i;
        from = at + name.len();
        let before_ok = at == 0 || tag_lower.as_bytes()[at - 1].is_ascii_whitespace();
        let after = tag_lower[from..].trim_start();
        if !before_ok || !after.starts_with('=') {
            continue;
        }
        let value_start = tag.len() - after.len() + 1;
        let value = tag[value_start..].trim_start();
        return match value.chars().next()? {
            q @ ('"' | '\'') => value[1..].split(q).next().map(str::to_string),
            _ => value.split_whitespace().next().map(str::to_string),
        };
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn day(d: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, d, 12, 0, 0).unwrap()
    }

    #[test]
    fn three_refusals_demote_and_each_refused_day_doubles_the_wait() {
        assert_eq!(health(2, 1, Some(day(1)), day(1)), Health::Good);
        assert_eq!(health(3, 1, Some(day(1)), day(1)), Health::Waiting(day(2)));
        assert_eq!(health(3, 1, Some(day(1)), day(2)), Health::Retry);
        assert_eq!(health(4, 2, Some(day(2)), day(3)), Health::Waiting(day(4)));
        assert_eq!(retry_at(5, 3, day(4)), Some(day(8)));
        assert_eq!(retry_at(40, 30, day(1)), Some(day(8)));
        assert!(is_refusal(Outcome::Robots) && !is_refusal(Outcome::Gone));
    }

    #[test]
    fn a_burst_of_refusals_is_one_try() {
        assert_eq!(retry_at(17, 1, day(1)), Some(day(2)));
    }

    #[test]
    fn platforms_are_never_followed() {
        assert!(!followable("bsky.app"));
        assert!(!followable("m.youtube.com"));
        assert!(!followable("finance.yahoo.com"));
        assert!(followable("heise.de"));
        assert!(followable("notyoutube.com"));
    }

    #[test]
    fn two_useful_documents_follow_and_a_silent_month_goes_quiet() {
        assert_eq!(follow("heise.de", None, None, &[day(1)], day(2)), None);
        let (s, _) = follow("heise.de", None, None, &[day(1), day(2)], day(3)).unwrap();
        assert_eq!(s, Standing::Followed);
        assert_eq!(
            follow("bsky.app", None, None, &[day(1), day(2)], day(3)),
            None
        );

        let followed = Some((Standing::Followed, day(3)));
        assert_eq!(
            follow("heise.de", None, followed, &[day(1), day(2)], day(20)),
            None
        );
        let later = day(3) + Duration::days(31);
        let (s, why) = follow("heise.de", None, followed, &[day(1), day(2)], later).unwrap();
        assert_eq!(s, Standing::Quiet);
        assert!(why.contains("2026-12-03"), "{why}");

        let quiet = Some((Standing::Quiet, later));
        let old_and_one = [day(1), day(2), later + Duration::days(1)];
        assert_eq!(
            follow(
                "heise.de",
                None,
                quiet,
                &old_and_one,
                later + Duration::days(2)
            ),
            None
        );
        let two = [later + Duration::days(1), later + Duration::days(2)];
        let (s, why) = follow("heise.de", None, quiet, &two, later + Duration::days(3)).unwrap();
        assert_eq!(s, Standing::Followed);
        assert!(why.ends_with("since it went quiet"));
    }

    #[test]
    fn low_trust_sites_are_never_followed() {
        let useful = [day(1), day(2)];
        assert_eq!(
            follow("a.site", Some(Tier::Farm), None, &useful, day(3)),
            None
        );
        let (s, _) = follow("a.site", Some(Tier::Outlet), None, &useful, day(3)).unwrap();
        assert_eq!(s, Standing::Followed);

        let followed = Some((Standing::Followed, day(3)));
        let (s, why) = follow("a.site", Some(Tier::Farm), followed, &useful, day(4)).unwrap();
        assert_eq!(
            (s, why.as_str()),
            (Standing::Quiet, "rated farm, so not followed")
        );
        let quiet = Some((Standing::Quiet, day(4)));
        assert_eq!(
            follow("a.site", Some(Tier::Social), quiet, &useful, day(5)),
            None
        );
    }

    #[test]
    fn the_announced_feed_is_found_and_resolved() {
        let page = url::Url::parse("https://www.heise.de/news/").unwrap();
        let html = r#"<head><link rel="stylesheet" href="/a.css">
            <LINK type='application/rss+xml' rel=alternate title="News" href='/rss/heise.rdf?x=1&amp;y=2'>"#;
        assert_eq!(
            announced_feed(html, &page).unwrap().as_str(),
            "https://www.heise.de/rss/heise.rdf?x=1&y=2"
        );
        assert_eq!(
            announced_feed("<link rel=alternate hreflang=de href=/de>", &page),
            None
        );
    }
}
