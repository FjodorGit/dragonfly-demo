//! GDELT 2.1 Global Knowledge Graph, from the files published every 15 minutes. No key and
//! no rate-limited API: each file lists the English web articles GDELT processed in that
//! window, with the organisations, people and names they mention and the page title.

use std::io::{Cursor, Read};
use std::time::Duration;

use chrono::{DateTime, DurationRound, NaiveDateTime, Utc};
use domain::lead::{EntryPoint, Lead, Query};
use futures::{StreamExt, TryStreamExt};
use reqwest::StatusCode;
use url::Url;

use super::http::{Found, Http, Pacer, Page, Result, SourceError};

const BASE_URL: &str = "https://data.gdeltproject.org/gdeltv2/";
const DATE_FORMAT: &str = "%Y%m%d%H%M%S";
/// Each file is about 6 MB zipped; a day is 96 files.
const MAX_LOOKBACK: chrono::Duration = chrono::Duration::days(1);
/// A file appears a few minutes after the window it covers.
const PUBLISH_DELAY: chrono::Duration = chrono::Duration::minutes(5);
const TIMEOUT: Duration = Duration::from_secs(120);
/// Files downloaded at once. They are static files; each unzips to some tens of MB.
const CONCURRENCY: usize = 8;

const COL_DATE: usize = 1;
const COL_COLLECTION: usize = 2;
const COL_URL: usize = 4;
const COL_PERSONS: usize = 12;
/// Word-count scores, about 70% of a row; not stored.
const COL_GCAM: usize = 17;
const COL_ORGANIZATIONS: usize = 14;
const COL_ALL_NAMES: usize = 23;
const COL_EXTRAS: usize = 26;
/// Source collection 1 is the open web; the others have no URL.
const WEB: &str = "1";

fn window() -> chrono::Duration {
    chrono::Duration::minutes(15)
}

pub struct Gdelt {
    http: Http,
    pacer: Pacer,
}

impl Gdelt {
    pub fn new(http: Http) -> Self {
        Gdelt {
            http,
            pacer: Pacer::new(Duration::from_millis(100)),
        }
    }

    /// Scans every file since `query.since` (at most a day back). Leads are ranked by how
    /// often the article mentions the terms; `pages` keeps only the matching rows per file, without the GCAM scores.
    pub async fn search(&self, query: &Query, pages: &mut Vec<Page>) -> Result<Found> {
        let now = Utc::now();
        let oldest = now - MAX_LOOKBACK;
        let missed = query.since.filter(|s| *s < oldest).map(|s| {
            format!(
                "articles from {} to {}",
                s.format("%F %H:%M"),
                oldest.format("%F %H:%M")
            )
        });
        let since = query.since.unwrap_or(oldest).max(oldest);
        let terms: Vec<String> = query.terms().iter().map(|t| t.to_lowercase()).collect();
        let mut found: Vec<(usize, Lead)> = Vec::new();
        let mut files = futures::stream::iter(slots(since, now))
            .map(|slot| self.file(slot, &terms))
            .buffered(CONCURRENCY);
        while let Some((url, matched)) = files.try_next().await? {
            if !matched.is_empty() {
                pages.push(Page {
                    url,
                    body: matched
                        .iter()
                        .map(|m| m.row.as_str())
                        .collect::<Vec<_>>()
                        .join("\n"),
                });
            }
            found.extend(matched.into_iter().map(|m| (m.mentions, m.lead)));
        }
        found.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.published_at.cmp(&a.1.published_at)));
        Ok(Found {
            leads: found.into_iter().map(|(_, lead)| lead).collect(),
            missed,
        })
    }

    /// The matching rows of one 15-minute file; none when GDELT has no such file.
    async fn file(&self, slot: DateTime<Utc>, terms: &[String]) -> Result<(String, Vec<Match>)> {
        let url = format!("{BASE_URL}{}.gkg.csv.zip", slot.format(DATE_FORMAT));
        self.pacer.wait().await;
        let zipped = match self.http.bytes(self.http.get(&url).timeout(TIMEOUT)).await {
            Ok(b) => b,
            // GDELT skips a window now and then, and the newest may not be out yet.
            Err(SourceError::Status { status, .. }) if status == StatusCode::NOT_FOUND => {
                tracing::debug!(%url, "no GKG file");
                return Ok((url, Vec::new()));
            }
            Err(e) => return Err(e),
        };
        let (terms, file) = (terms.to_vec(), url.clone());
        let matched = tokio::task::spawn_blocking(move || {
            let text = unzip(&zipped).map_err(|e| SourceError::parse(&file, e))?;
            Ok::<_, SourceError>(parse(&text, &terms))
        })
        .await
        .map_err(|e| SourceError::parse(&url, e))??;
        Ok((url, matched))
    }
}

/// Start times of the 15-minute files from `since` up to the newest that should exist.
pub fn slots(since: DateTime<Utc>, now: DateTime<Utc>) -> Vec<DateTime<Utc>> {
    let Ok(mut t) = since.duration_trunc(window()) else {
        return Vec::new();
    };
    let Ok(last) = (now - PUBLISH_DELAY).duration_trunc(window()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    while t <= last {
        out.push(t);
        t += window();
    }
    out
}

fn unzip(bytes: &[u8]) -> std::result::Result<String, String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| e.to_string())?;
    let mut entry = archive.by_index(0).map_err(|e| e.to_string())?;
    let mut raw = Vec::new();
    entry.read_to_end(&mut raw).map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&raw).into_owned())
}

pub struct Match {
    pub lead: Lead,
    /// How often the article names a term, the title counting once.
    pub mentions: usize,
    pub row: String,
}

/// Rows where every term occurs in a mentioned name or in the title, case-insensitively.
pub fn parse(text: &str, terms: &[String]) -> Vec<Match> {
    let mut out = Vec::new();
    if terms.is_empty() {
        return out;
    }
    for row in text.lines() {
        let cols: Vec<&str> = row.split('\t').collect();
        if cols.len() <= COL_EXTRAS || cols[COL_COLLECTION] != WEB {
            continue;
        }
        let title = page_title(cols[COL_EXTRAS]);
        let title_lower = title.as_deref().unwrap_or_default().to_lowercase();
        let names: Vec<String> = [COL_ORGANIZATIONS, COL_PERSONS, COL_ALL_NAMES]
            .iter()
            .flat_map(|&c| names(cols[c]))
            .map(str::to_lowercase)
            .collect();
        let mut mentions = 0;
        let mut all = true;
        for term in terms {
            let in_names = names.iter().filter(|n| n.contains(term.as_str())).count();
            let in_title = usize::from(title_lower.contains(term.as_str()));
            if in_names + in_title == 0 {
                all = false;
                break;
            }
            mentions += in_names + in_title;
        }
        if !all {
            continue;
        }
        let Ok(url) = Url::parse(cols[COL_URL]) else {
            continue;
        };
        let mut lead = Lead::new(EntryPoint::Gdelt, url);
        lead.title = title;
        lead.published_at = NaiveDateTime::parse_from_str(cols[COL_DATE], DATE_FORMAT)
            .ok()
            .map(|d| DateTime::from_naive_utc_and_offset(d, Utc));
        let mut kept = cols.clone();
        kept[COL_GCAM] = "";
        out.push(Match {
            lead,
            mentions,
            row: kept.join("\t"),
        });
    }
    out
}

/// Names from a `Name,offset;Name,offset` column.
fn names(col: &str) -> impl Iterator<Item = &str> {
    col.split(';')
        .filter_map(|e| e.rsplit_once(',').map(|(name, _)| name))
        .filter(|n| !n.is_empty())
}

fn page_title(extras: &str) -> Option<String> {
    let start = extras.find("<PAGE_TITLE>")? + "<PAGE_TITLE>".len();
    let end = start + extras[start..].find("</PAGE_TITLE>")?;
    let title = extras[start..end]
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">");
    let title = title.trim();
    (!title.is_empty()).then(|| title.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    const FIXTURE: &str = include_str!("fixtures/gdelt_gkg.csv");

    fn terms(t: &[&str]) -> Vec<String> {
        t.iter().map(|s| s.to_lowercase()).collect()
    }

    #[test]
    fn matches_names_and_titles_and_ranks_by_mentions() {
        let found = parse(FIXTURE, &terms(&["Microsoft"]));
        assert_eq!(found.len(), 3);
        let register = found
            .iter()
            .find(|m| m.lead.site.as_deref() == Some("theregister.com"))
            .unwrap();
        assert_eq!(
            register.lead.title.as_deref(),
            Some("Microsoft extends classic Outlook's life support to at least 2035")
        );
        assert_eq!(register.mentions, 9);
        assert_eq!(
            register.lead.published_at,
            Some(Utc.with_ymd_and_hms(2026, 12, 16, 14, 30, 0).unwrap())
        );
        let passing = found
            .iter()
            .find(|m| m.lead.site.as_deref() == Some("irishsun.com"))
            .unwrap();
        assert_eq!(passing.mentions, 1);
        assert!(found.iter().all(|m| m.row.contains("Microsoft")));
    }

    #[test]
    fn every_term_must_match() {
        assert_eq!(parse(FIXTURE, &terms(&["Microsoft", "Outlook"])).len(), 1);
        assert!(parse(FIXTURE, &terms(&["Microsoft", "Anthropic"])).is_empty());
        assert!(parse(FIXTURE, &[]).is_empty());
    }

    #[test]
    fn slots_cover_the_window_and_wait_for_publication() {
        let at = |h, m| Utc.with_ymd_and_hms(2026, 12, 16, h, m, 0).unwrap();
        let s = slots(at(13, 50), at(14, 33));
        assert_eq!(s, vec![at(13, 45), at(14, 0), at(14, 15)]);
        assert_eq!(slots(at(14, 36), at(14, 37)), vec![at(14, 30)]);
        assert!(slots(at(14, 46), at(14, 47)).is_empty());
    }

    #[test]
    fn titles_are_unescaped() {
        let extras = "<PAGE_LINKS>x</PAGE_LINKS><PAGE_TITLE> Q&amp;A: &quot;AI&quot; </PAGE_TITLE>";
        assert_eq!(page_title(extras).as_deref(), Some("Q&A: \"AI\""));
        assert_eq!(page_title("<PAGE_TITLE></PAGE_TITLE>"), None);
    }

    #[tokio::test]
    #[ignore = "live network"]
    async fn live_search() {
        let gdelt = Gdelt::new(crate::sources::http::test_http());
        let q = Query {
            phrase: "Microsoft".into(),
            since: Some(Utc::now() - chrono::Duration::minutes(40)),
            limit: 5,
        };
        let mut pages = Vec::new();
        assert!(!gdelt.search(&q, &mut pages).await.unwrap().leads.is_empty());
        assert!(!pages.is_empty());
    }
}
