//! GDELT DOC 2.0 article search. No key; one request per 5 seconds.

use std::time::Duration;

use chrono::{DateTime, NaiveDateTime, Utc};
use domain::lead::{EntryPoint, Lead, Query};
use serde::Deserialize;
use url::Url;

use super::http::{Http, Pacer, Page, Result, SourceError};

const SEARCH_URL: &str = "https://api.gdeltproject.org/api/v2/doc/doc";
const MAX_RECORDS: usize = 250;
const SEEN_FORMAT: &str = "%Y%m%dT%H%M%SZ";
/// Longer windows for a common name are throttled (HTTP 429); GDELT is for recent news.
const MAX_LOOKBACK: chrono::Duration = chrono::Duration::days(7);

pub struct Gdelt {
    http: Http,
    pacer: Pacer,
}

/// GDELT often takes over 20 s to answer, beyond the shared client timeout.
const TIMEOUT: Duration = Duration::from_secs(90);

impl Gdelt {
    pub fn new(http: Http) -> Self {
        Gdelt {
            http,
            pacer: Pacer::new(Duration::from_secs(5)),
        }
    }

    pub async fn search(&self, query: &Query, pages: &mut Vec<Page>) -> Result<Vec<Lead>> {
        let mut params = vec![
            ("query", query.quoted_terms()),
            ("mode", "artlist".to_string()),
            ("format", "json".to_string()),
            ("sort", "datedesc".to_string()),
            ("maxrecords", query.limit.clamp(1, MAX_RECORDS).to_string()),
        ];
        match query.since {
            Some(since) => {
                let since = since.max(Utc::now() - MAX_LOOKBACK);
                params.push(("startdatetime", since.format("%Y%m%d%H%M%S").to_string()))
            }
            None => params.push(("timespan", "1w".to_string())),
        }
        self.pacer.wait().await;
        let body = self
            .http
            .record(
                self.http.get(SEARCH_URL).query(&params).timeout(TIMEOUT),
                pages,
            )
            .await?;
        parse(body)
    }
}

#[derive(Deserialize)]
struct Response {
    #[serde(default)]
    articles: Vec<Article>,
}

#[derive(Deserialize)]
struct Article {
    url: String,
    title: Option<String>,
    seendate: Option<String>,
    language: Option<String>,
}

/// GDELT reports errors as 200 plain text, and no results as `{}`.
pub fn parse(body: &str) -> Result<Vec<Lead>> {
    let trimmed = body.trim();
    if !trimmed.starts_with('{') {
        if trimmed.contains("limit requests") {
            return Err(SourceError::RateLimited(SEARCH_URL.to_string()));
        }
        return Err(SourceError::parse(
            SEARCH_URL,
            trimmed.chars().take(200).collect::<String>(),
        ));
    }
    let response: Response =
        serde_json::from_str(trimmed).map_err(|e| SourceError::parse(SEARCH_URL, e))?;
    let mut leads = Vec::with_capacity(response.articles.len());
    for article in response.articles {
        let Ok(url) = Url::parse(&article.url) else {
            continue;
        };
        let mut lead = Lead::new(EntryPoint::Gdelt, url);
        lead.title = article
            .title
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
        lead.language = article.language.filter(|l| !l.is_empty());
        lead.published_at = article.seendate.as_deref().and_then(|s| {
            NaiveDateTime::parse_from_str(s, SEEN_FORMAT)
                .ok()
                .map(|d| DateTime::from_naive_utc_and_offset(d, Utc))
        });
        leads.push(lead);
    }
    Ok(leads)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_fixture() {
        let leads = parse(include_str!("fixtures/gdelt.json")).unwrap();
        assert!(!leads.is_empty());
        assert!(
            leads
                .iter()
                .all(|l| l.title.is_some() && l.published_at.is_some() && l.site.is_some())
        );
        assert!(
            leads
                .iter()
                .all(|l| l.via.is_none() && l.language.is_some())
        );
    }

    #[test]
    fn empty_and_errors() {
        assert!(parse("{}").unwrap().is_empty());
        let limited = "Please limit requests to one every 5 seconds or contact";
        assert!(matches!(parse(limited), Err(SourceError::RateLimited(_))));
        assert!(matches!(
            parse("The specified phrase is too short."),
            Err(SourceError::Parse { .. })
        ));
    }

    #[tokio::test]
    #[ignore = "live network"]
    async fn live_search() {
        let gdelt = Gdelt::new(crate::sources::http::test_http());
        let q = Query {
            phrase: "Microsoft".into(),
            since: None,
            limit: 5,
        };
        assert!(!gdelt.search(&q, &mut Vec::new()).await.unwrap().is_empty());
    }
}
