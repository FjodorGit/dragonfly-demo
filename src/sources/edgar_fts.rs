//! SEC EDGAR full-text search (efts). No key; requires a User-Agent.

use std::sync::Arc;

use chrono::{NaiveDate, Utc};
use domain::lead::{EntryPoint, FilingRef, Lead, Query};
use serde::Deserialize;
use url::Url;

use super::http::{Found, Http, Pacer, Page, Result, SourceError};

const SEARCH_URL: &str = "https://efts.sec.gov/LATEST/search-index";
const ARCHIVES_URL: &str = "https://www.sec.gov/Archives/edgar/data";
const PAGE_SIZE: usize = 100;
const MAX_PAGES: usize = 3;

pub struct EdgarFullText {
    http: Http,
    pacer: Arc<Pacer>,
}

impl EdgarFullText {
    pub fn new(http: Http, sec: Arc<Pacer>) -> Self {
        EdgarFullText { http, pacer: sec }
    }

    pub async fn search(&self, query: &Query, pages: &mut Vec<Page>) -> Result<Found> {
        let page_count = query.limit.div_ceil(PAGE_SIZE).clamp(1, MAX_PAGES);
        let mut leads: Vec<Lead> = Vec::new();
        let mut left = 0;
        for page in 0..page_count {
            let mut params = vec![
                ("q", query.quoted_terms()),
                ("from", (page * PAGE_SIZE).to_string()),
            ];
            if let Some(since) = query.since {
                params.push(("dateRange", "custom".to_string()));
                params.push(("startdt", since.format("%Y-%m-%d").to_string()));
                params.push(("enddt", Utc::now().format("%Y-%m-%d").to_string()));
            }
            self.pacer.wait().await;
            let body = self
                .http
                .record(self.http.get(SEARCH_URL).query(&params), pages)
                .await?;
            let (total, batch) = parse(body)?;
            let exhausted = batch.is_empty();
            left = total.saturating_sub((page + 1) * PAGE_SIZE);
            for lead in batch {
                if !leads.iter().any(|l| l.url == lead.url) {
                    leads.push(lead);
                }
            }
            if exhausted || left == 0 || leads.len() >= query.limit {
                break;
            }
        }
        Ok(Found {
            leads,
            missed: (left > 0).then(|| format!("{left} more documents")),
        })
    }
}

#[derive(Deserialize)]
struct Response {
    hits: Hits,
}

#[derive(Deserialize)]
struct Hits {
    total: Option<Total>,
    hits: Vec<Hit>,
}

#[derive(Deserialize)]
struct Total {
    value: usize,
}

#[derive(Deserialize)]
struct Hit {
    #[serde(rename = "_id")]
    id: String,
    #[serde(rename = "_source")]
    source: Source,
}

#[derive(Deserialize)]
struct Source {
    #[serde(default)]
    ciks: Vec<String>,
    #[serde(default)]
    display_names: Vec<String>,
    file_date: NaiveDate,
    form: String,
    adsh: String,
    period_ending: Option<NaiveDate>,
    file_description: Option<String>,
}

/// Hits are individual documents, so one filing can yield several leads.
/// Hits that cannot be turned into a document URL are skipped.
/// With how many match in all.
fn parse(body: &str) -> Result<(usize, Vec<Lead>)> {
    let response: Response =
        serde_json::from_str(body).map_err(|e| SourceError::parse(SEARCH_URL, e))?;
    let total = response.hits.total.map_or(0, |t| t.value);
    let mut leads: Vec<Lead> = Vec::with_capacity(response.hits.hits.len());
    for hit in response.hits.hits {
        let Some(lead) = lead_from(hit) else { continue };
        if !leads.iter().any(|l| l.url == lead.url) {
            leads.push(lead);
        }
    }
    Ok((total, leads))
}

fn lead_from(hit: Hit) -> Option<Lead> {
    let src = hit.source;
    let (_, filename) = hit.id.split_once(':')?;
    let cik: u64 = src.ciks.first()?.parse().ok()?;
    let url = Url::parse(&format!(
        "{ARCHIVES_URL}/{cik}/{}/{filename}",
        src.adsh.replace('-', "")
    ))
    .ok()?;
    let filer = clean_name(src.display_names.first()?);
    let mut lead = Lead::new(EntryPoint::EdgarFullText, url);
    lead.title = Some(
        match src.file_description.as_deref().filter(|d| !d.is_empty()) {
            Some(desc) => format!("{} by {filer} ({desc})", src.form),
            None => format!("{} by {filer}", src.form),
        },
    );
    lead.publisher = Some(filer.clone());
    lead.published_at = src.file_date.and_hms_opt(0, 0, 0).map(|t| t.and_utc());
    lead.filing = Some(FilingRef {
        cik,
        filer,
        accession: src.adsh,
        form: src.form,
        filed: src.file_date,
        period: src.period_ending,
    });
    Some(lead)
}

/// "MICROSOFT CORP  (MSFT)  (CIK 0000789019)" -> "MICROSOFT CORP"
fn clean_name(display: &str) -> String {
    let mut name = display.trim();
    while name.ends_with(')') {
        match name.rfind('(') {
            Some(i) => name = name[..i].trim_end(),
            None => break,
        }
    }
    name.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_fixture() {
        let (_, leads) = parse(include_str!("fixtures/edgar_fts.json")).unwrap();
        assert!(!leads.is_empty());
        for lead in &leads {
            let filing = lead.filing.as_ref().unwrap();
            assert!(
                lead.url
                    .as_str()
                    .starts_with("https://www.sec.gov/Archives/edgar/data/")
            );
            assert!(lead.url.path().contains(&filing.accession.replace('-', "")));
            assert!(!filing.filer.contains("CIK"));
            assert_eq!(lead.publisher.as_deref(), Some(filing.filer.as_str()));
            assert!(lead.title.is_some() && lead.published_at.is_some());
        }
    }

    #[test]
    fn cleans_names() {
        assert_eq!(
            clean_name("MICROSOFT CORP  (MSFT)  (CIK 0000789019)"),
            "MICROSOFT CORP"
        );
        assert_eq!(
            clean_name("Kurv ETF Trust  (CIK 0001782952)"),
            "Kurv ETF Trust"
        );
    }

    #[tokio::test]
    #[ignore = "live network"]
    async fn live_search() {
        let edgar = EdgarFullText::new(
            crate::sources::http::test_http(),
            Arc::new(Pacer::new(crate::sources::edgar::SEC_INTERVAL)),
        );
        let q = Query {
            phrase: "Microsoft".into(),
            since: None,
            limit: 5,
        };
        assert!(
            !edgar
                .search(&q, &mut Vec::new())
                .await
                .unwrap()
                .leads
                .is_empty()
        );
    }
}
