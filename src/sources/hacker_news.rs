//! Hacker News via the Algolia search API. No key.

use std::time::Duration;

use chrono::{DateTime, Utc};
use domain::lead::{EntryPoint, Lead, Query};
use serde::Deserialize;
use url::Url;

use super::http::{Http, Pacer, Page, Result, SourceError};

const SEARCH_URL: &str = "https://hn.algolia.com/api/v1/search_by_date";
const ITEM_URL: &str = "https://news.ycombinator.com/item?id=";
const MAX_PAGE: usize = 100;

pub struct HackerNews {
    http: Http,
    pacer: Pacer,
}

impl HackerNews {
    pub fn new(http: Http) -> Self {
        HackerNews {
            http,
            pacer: Pacer::new(Duration::from_millis(500)),
        }
    }

    pub async fn search(&self, query: &Query, pages: &mut Vec<Page>) -> Result<Vec<Lead>> {
        let mut params = vec![
            ("query", query.quoted_terms()),
            ("tags", "story".to_string()),
            ("hitsPerPage", query.limit.min(MAX_PAGE).to_string()),
        ];
        if let Some(since) = query.since {
            params.push((
                "numericFilters",
                format!("created_at_i>{}", since.timestamp()),
            ));
        }
        self.pacer.wait().await;
        let body = self
            .http
            .record(self.http.get(SEARCH_URL).query(&params), pages)
            .await?;
        parse(body)
    }
}

#[derive(Deserialize)]
struct Response {
    hits: Vec<Hit>,
}

#[derive(Deserialize)]
struct Hit {
    #[serde(rename = "objectID")]
    object_id: String,
    title: Option<String>,
    url: Option<String>,
    author: Option<String>,
    points: Option<u32>,
    created_at: Option<DateTime<Utc>>,
    story_text: Option<String>,
}

/// A story's lead is the page it links to; the HN thread is `via`.
/// Text posts (Ask HN) have no link, so the thread itself is the lead.
pub fn parse(body: &str) -> Result<Vec<Lead>> {
    let response: Response =
        serde_json::from_str(body).map_err(|e| SourceError::parse(SEARCH_URL, e))?;
    let mut leads = Vec::with_capacity(response.hits.len());
    for hit in response.hits {
        let thread = Url::parse(&format!("{ITEM_URL}{}", hit.object_id))
            .map_err(|e| SourceError::parse(SEARCH_URL, e))?;
        let linked = hit.url.as_deref().and_then(|u| Url::parse(u).ok());
        let mut lead = match linked {
            Some(url) => Lead {
                via: Some(thread),
                ..Lead::new(EntryPoint::HackerNews, url)
            },
            None => Lead::new(EntryPoint::HackerNews, thread),
        };
        lead.title = hit.title;
        lead.snippet = hit.story_text.filter(|t| !t.is_empty());
        lead.author = hit.author;
        lead.published_at = hit.created_at;
        lead.engagement = hit.points;
        leads.push(lead);
    }
    Ok(leads)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_fixture() {
        let leads = parse(include_str!("fixtures/hacker_news.json")).unwrap();
        assert!(!leads.is_empty());
        let linked = leads
            .iter()
            .find(|l| l.via.is_some())
            .expect("a story with a link");
        assert!(linked.via.as_ref().unwrap().as_str().starts_with(ITEM_URL));
        assert_ne!(linked.url.host_str(), Some("news.ycombinator.com"));
        assert!(
            leads
                .iter()
                .all(|l| l.title.is_some() && l.published_at.is_some())
        );
    }

    #[tokio::test]
    #[ignore = "live network"]
    async fn live_search() {
        let hn = HackerNews::new(crate::sources::http::test_http());
        let q = Query {
            phrase: "Microsoft".into(),
            since: None,
            limit: 5,
        };
        assert!(!hn.search(&q, &mut Vec::new()).await.unwrap().is_empty());
    }
}
