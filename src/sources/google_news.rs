//! Google News RSS search. No key.

use std::time::Duration;

use chrono::{DateTime, Utc};
use domain::lead::{EntryPoint, Lead, Query, site_of};
use serde::Deserialize;
use url::Url;

use super::http::{Http, Pacer, Page, Result, SourceError};

const SEARCH_URL: &str = "https://news.google.com/rss/search";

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

    pub async fn search(&self, query: &Query, pages: &mut Vec<Page>) -> Result<Vec<Lead>> {
        let mut q = query.quoted_terms();
        if let Some(since) = query.since {
            q.push_str(&format!(" after:{}", since.format("%Y-%m-%d")));
        }
        let params = [
            ("q", q.as_str()),
            ("hl", "en-US"),
            ("gl", "US"),
            ("ceid", "US:en"),
        ];
        self.pacer.wait().await;
        let body = self
            .http
            .record(self.http.get(SEARCH_URL).query(&params), pages)
            .await?;
        parse(body)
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

    #[tokio::test]
    #[ignore = "live network"]
    async fn live_search() {
        let gn = GoogleNews::new(crate::sources::http::test_http());
        let q = Query {
            phrase: "Microsoft".into(),
            since: None,
            limit: 5,
        };
        assert!(!gn.search(&q, &mut Vec::new()).await.unwrap().is_empty());
    }
}
