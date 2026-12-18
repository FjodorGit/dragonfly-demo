use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use url::Url;

/// Sources of leads. Wikidata resolves names, but never returns leads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryPoint {
    EdgarSubmissions,
    EdgarFullText,
    Gdelt,
    GoogleNews,
    HackerNews,
    Bluesky,
    /// A followed source's own feed; the phrase is the feed's URL.
    Feed,
}

impl EntryPoint {
    pub const TEXT: [EntryPoint; 5] = [
        EntryPoint::EdgarFullText,
        EntryPoint::Gdelt,
        EntryPoint::GoogleNews,
        EntryPoint::HackerNews,
        EntryPoint::Bluesky,
    ];

    pub fn parse(name: &str) -> Option<EntryPoint> {
        Self::TEXT
            .into_iter()
            .chain([Self::EdgarSubmissions, Self::Feed])
            .find(|e| e.as_str() == name)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            EntryPoint::EdgarSubmissions => "edgar_submissions",
            EntryPoint::EdgarFullText => "edgar_full_text",
            EntryPoint::Gdelt => "gdelt",
            EntryPoint::GoogleNews => "google_news",
            EntryPoint::HackerNews => "hacker_news",
            EntryPoint::Bluesky => "bluesky",
            EntryPoint::Feed => "feed",
        }
    }
}

/// One query sent to a search entry point.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Query {
    /// One or more terms joined by `TERM_SEPARATOR`; all must appear, each as an exact phrase.
    pub phrase: String,
    pub since: Option<DateTime<Utc>>,
    pub limit: usize,
}

pub const TERM_SEPARATOR: &str = " + ";

impl Query {
    pub fn terms(&self) -> Vec<&str> {
        terms(&self.phrase)
    }

    /// `"Microsoft" "OpenAI"`: the form every text search here reads as "all of these phrases".
    pub fn quoted_terms(&self) -> String {
        self.terms()
            .iter()
            .map(|t| format!("\"{t}\""))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

pub fn terms(phrase: &str) -> Vec<&str> {
    phrase
        .split(TERM_SEPARATOR.trim())
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .collect()
}

pub fn join_terms(terms: &[&str]) -> String {
    terms.join(TERM_SEPARATOR)
}

/// A pointer to something worth reading. Not evidence: claims are credited to
/// whoever publishes `url`, never to the entry point that found it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lead {
    pub entry_point: EntryPoint,
    /// The thing to follow: article, filing document, linked blog post, or the post itself.
    pub url: Url,
    /// Where it was found, when that differs from `url` (HN thread, Bluesky post, redirect).
    pub via: Option<Url>,
    pub title: Option<String>,
    pub snippet: Option<String>,
    /// Publisher's host without "www.", the key that maps a lead to a source.
    pub site: Option<String>,
    /// Publisher's display name, when the entry point reports one.
    pub publisher: Option<String>,
    pub author: Option<String>,
    pub published_at: Option<DateTime<Utc>>,
    pub language: Option<String>,
    /// Points, likes or similar, when the entry point reports them.
    pub engagement: Option<u32>,
    pub filing: Option<FilingRef>,
}

impl Lead {
    pub fn new(entry_point: EntryPoint, url: Url) -> Self {
        Lead {
            entry_point,
            via: None,
            title: None,
            snippet: None,
            site: site_of(&url),
            url,
            publisher: None,
            author: None,
            published_at: None,
            language: None,
            engagement: None,
            filing: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilingRef {
    pub cik: u64,
    pub filer: String,
    /// Accession number with dashes, e.g. 0000950170-24-087843.
    pub accession: String,
    pub form: String,
    pub filed: NaiveDate,
    pub period: Option<NaiveDate>,
}

pub fn site_of(url: &Url) -> Option<String> {
    let host = url.host_str()?.to_ascii_lowercase();
    Some(
        host.strip_prefix("www.")
            .map(str::to_string)
            .unwrap_or(host),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terms_are_quoted_separately() {
        let q = |phrase: &str| Query {
            phrase: phrase.into(),
            since: None,
            limit: 10,
        };
        assert_eq!(
            q("Microsoft + OpenAI").quoted_terms(),
            r#""Microsoft" "OpenAI""#
        );
        assert_eq!(q("Microsoft Teams").quoted_terms(), r#""Microsoft Teams""#);
        assert_eq!(terms(" A+B + "), ["A", "B"]);
        assert_eq!(
            join_terms(&["Microsoft", "Anthropic"]),
            "Microsoft + Anthropic"
        );
    }
}
