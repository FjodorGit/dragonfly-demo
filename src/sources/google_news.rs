//! Google News RSS search. No key. A response holds about 100 items whatever the date range,
//! so a full one is searched again in smaller ranges.

use std::collections::HashSet;
use std::time::Duration;

use chrono::{DateTime, Days, NaiveDate, TimeDelta, Utc};
use domain::lead::{EntryPoint, Lead, Query, site_of};
use serde::Deserialize;
use url::Url;

use super::http::{Found, Http, Pacer, Page, Result, SourceError};

const SEARCH_URL: &str = "https://news.google.com/rss/search";
/// A response with this many items was probably cut off.
const FULL: usize = 100;
/// Up to this age `when:<n>h` is used; it is exact, while `after:` only knows whole days.
const MAX_HOURS: i64 = 48;
/// A full search is split over at most this many recent days, so a first run stays affordable.
const MAX_SPLIT_DAYS: u64 = 7;

pub struct GoogleNews {
    http: Http,
    pacer: Pacer,
}

impl GoogleNews {
    pub fn new(http: Http) -> Self {
        GoogleNews {
            http,
            pacer: Pacer::new(Duration::from_secs(1)),
        }
    }

    pub async fn search(&self, query: &Query, pages: &mut Vec<Page>) -> Result<Found> {
        let terms = query.quoted_terms();
        let Some(since) = query.since else {
            return Ok(self.fetch(&terms, pages).await?.into());
        };
        let now = Utc::now();
        let range = DayRange::covering(since, now);
        let filter = hours_filter(since, now).unwrap_or_else(|| range.filter());
        let mut leads = self.fetch(&format!("{terms} {filter}"), pages).await?;
        if leads.len() < FULL {
            return Ok(leads.into());
        }
        let week = range.last_days(MAX_SPLIT_DAYS);
        let mut missed = Vec::new();
        if week.start > range.start {
            missed.push(format!("most results before {}", week.start));
        }

        let mut seen: HashSet<Url> = leads.iter().map(|l| l.url.clone()).collect();
        let mut todo = week.split();
        while let Some(range) = todo.pop() {
            let found = self
                .fetch(&format!("{terms} {}", range.filter()), pages)
                .await?;
            if found.len() >= FULL {
                if range.days() > 1 {
                    todo.extend(range.split());
                } else {
                    missed.push(format!("more than {FULL} results on {}", range.start));
                }
            }
            leads.extend(found.into_iter().filter(|l| seen.insert(l.url.clone())));
        }
        Ok(Found {
            leads,
            missed: (!missed.is_empty()).then(|| missed.join("; ")),
        })
    }

    async fn fetch(&self, q: &str, pages: &mut Vec<Page>) -> Result<Vec<Lead>> {
        let params = [("q", q), ("hl", "en-US"), ("gl", "US"), ("ceid", "US:en")];
        self.pacer.wait().await;
        let body = self
            .http
            .record(self.http.get(SEARCH_URL).query(&params), pages)
            .await?;
        parse(body)
    }
}

fn hours_filter(since: DateTime<Utc>, now: DateTime<Utc>) -> Option<String> {
    let hours = (now - since).num_minutes().max(1).div_euclid(60) + 1;
    (hours <= MAX_HOURS).then(|| format!("when:{hours}h"))
}

/// Whole days as Google counts them, in Pacific time. `end` is exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DayRange {
    start: NaiveDate,
    end: NaiveDate,
}

impl DayRange {
    /// Rounds outwards over the summer and winter offsets.
    fn covering(since: DateTime<Utc>, now: DateTime<Utc>) -> Self {
        DayRange {
            start: (since - TimeDelta::hours(8)).date_naive(),
            end: (now - TimeDelta::hours(7)).date_naive() + Days::new(1),
        }
    }

    fn days(self) -> u64 {
        (self.end - self.start).num_days().max(0) as u64
    }

    fn last_days(self, max: u64) -> Self {
        DayRange {
            start: self.start.max(self.end - Days::new(max)),
            ..self
        }
    }

    /// Two halves, or the day itself.
    fn split(self) -> Vec<Self> {
        if self.days() <= 1 {
            return vec![self];
        }
        let middle = self.start + Days::new(self.days() / 2);
        vec![
            DayRange {
                end: middle,
                ..self
            },
            DayRange {
                start: middle,
                ..self
            },
        ]
    }

    fn filter(self) -> String {
        format!("after:{} before:{}", self.start, self.end)
    }
}

#[derive(Deserialize)]
struct Rss {
    channel: Channel,
}

#[derive(Deserialize)]
struct Channel {
    #[serde(default)]
    item: Vec<Item>,
}

#[derive(Deserialize)]
struct Item {
    title: Option<String>,
    link: String,
    #[serde(rename = "pubDate")]
    pub_date: Option<String>,
    source: Option<Source>,
}

#[derive(Deserialize, Default)]
struct Source {
    #[serde(rename = "@url")]
    url: Option<String>,
    #[serde(rename = "$text")]
    name: Option<String>,
}

/// The link is a Google redirect and is kept as-is; the real article URL needs a fetch.
pub fn parse(body: &str) -> Result<Vec<Lead>> {
    let rss: Rss = quick_xml::de::from_str(body).map_err(|e| SourceError::parse(SEARCH_URL, e))?;
    let mut leads = Vec::with_capacity(rss.channel.item.len());
    for item in rss.channel.item {
        let url = Url::parse(item.link.trim()).map_err(|e| SourceError::parse(SEARCH_URL, e))?;
        let mut lead = Lead::new(EntryPoint::GoogleNews, url);
        let source = item.source.unwrap_or_default();
        lead.site = source
            .url
            .as_deref()
            .and_then(|u| Url::parse(u).ok())
            .and_then(|u| site_of(&u));
        let publisher = source.name.filter(|n| !n.is_empty());
        lead.title = item.title.map(|t| match &publisher {
            Some(p) => t
                .strip_suffix(&format!(" - {p}"))
                .map(str::to_string)
                .unwrap_or(t),
            None => t,
        });
        lead.publisher = publisher;
        lead.published_at = item
            .pub_date
            .and_then(|d| DateTime::parse_from_rfc2822(&d).ok())
            .map(|d| d.with_timezone(&Utc));
        leads.push(lead);
    }
    Ok(leads)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_fixture() {
        let leads = parse(include_str!("fixtures/google_news.xml")).unwrap();
        assert!(!leads.is_empty());
        assert!(
            leads
                .iter()
                .all(|l| l.url.host_str() == Some("news.google.com"))
        );
        assert!(
            leads
                .iter()
                .all(|l| l.publisher.is_some() && l.published_at.is_some())
        );
        assert!(leads.iter().all(|l| l.via.is_none() && l.snippet.is_none()));
        let ars = leads
            .iter()
            .find(|l| l.publisher.as_deref() == Some("Ars Technica"))
            .unwrap();
        assert!(!ars.title.as_deref().unwrap().ends_with("Ars Technica"));
        assert_eq!(ars.site.as_deref(), Some("arstechnica.com"));
        assert!(
            leads
                .iter()
                .all(|l| l.site.as_deref() != Some("news.google.com"))
        );
    }

    fn at(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    #[test]
    fn recent_searches_use_hours() {
        let now = at("2026-12-16T15:00:00Z");
        assert_eq!(
            hours_filter(at("2026-12-16T10:00:00Z"), now).unwrap(),
            "when:6h"
        );
        assert_eq!(hours_filter(at("2026-12-09T10:00:00Z"), now), None);
    }

    #[test]
    fn days_are_pacific() {
        let r = DayRange::covering(at("2026-12-14T05:00:00Z"), at("2026-12-16T03:00:00Z"));
        assert_eq!(r.filter(), "after:2026-12-13 before:2026-12-16");
    }

    #[test]
    fn splitting_covers_every_day_once() {
        let r = DayRange::covering(at("2026-11-16T15:00:00Z"), at("2026-12-16T15:00:00Z"))
            .last_days(MAX_SPLIT_DAYS);
        let mut todo = r.split();
        let mut days = Vec::new();
        while let Some(r) = todo.pop() {
            if r.days() > 1 {
                todo.extend(r.split());
            } else {
                days.push(r.start.to_string());
            }
        }
        days.sort();
        assert_eq!(days.len(), 7);
        assert_eq!(
            (days[0].as_str(), days[6].as_str()),
            ("2026-12-10", "2026-12-16")
        );
    }

    #[tokio::test]
    #[ignore = "live network"]
    async fn live_split() {
        let gn = GoogleNews::new(crate::sources::http::test_http());
        let q = Query {
            phrase: "Microsoft".into(),
            since: Some(Utc::now() - TimeDelta::days(3)),
            limit: 1000,
        };
        let mut pages = Vec::new();
        let leads = gn.search(&q, &mut pages).await.unwrap().leads;
        println!("{} leads from {} requests", leads.len(), pages.len());
        assert!(leads.len() > 2 * FULL);
    }

    #[tokio::test]
    #[ignore = "live network"]
    async fn live_search() {
        let gn = GoogleNews::new(crate::sources::http::test_http());
        let q = Query {
            phrase: "Microsoft".into(),
            since: None,
            limit: 5,
        };
        assert!(
            !gn.search(&q, &mut Vec::new())
                .await
                .unwrap()
                .leads
                .is_empty()
        );
    }
}
