use std::sync::Arc;

use domain::entity::CompanyProfile;
use domain::lead::{EntryPoint, Lead, Query};
use futures::future::join_all;

use super::bluesky::Bluesky;
use super::edgar::{Edgar, Registrant, SEC_INTERVAL};
use super::edgar_fts::EdgarFullText;
use super::gdelt::Gdelt;
use super::google_news::GoogleNews;
use super::hacker_news::HackerNews;
use super::http::{Found, Http, Pacer, Page, Result, SourceError};
use super::wikidata::Wikidata;

/// Entry points that return leads for a phrase. For EDGAR submissions the phrase is the CIK.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Search {
    EdgarSubmissions,
    EdgarFullText,
    Gdelt,
    GoogleNews,
    HackerNews,
    Bluesky,
}

impl Search {
    /// The free-text searches, which all accept a company or entity name.
    pub const TEXT: [Search; 5] = [
        Search::EdgarFullText,
        Search::Gdelt,
        Search::GoogleNews,
        Search::HackerNews,
        Search::Bluesky,
    ];

    pub fn entry_point(self) -> EntryPoint {
        match self {
            Search::EdgarSubmissions => EntryPoint::EdgarSubmissions,
            Search::EdgarFullText => EntryPoint::EdgarFullText,
            Search::Gdelt => EntryPoint::Gdelt,
            Search::GoogleNews => EntryPoint::GoogleNews,
            Search::HackerNews => EntryPoint::HackerNews,
            Search::Bluesky => EntryPoint::Bluesky,
        }
    }

    pub fn from_entry_point(entry_point: EntryPoint) -> Option<Search> {
        match entry_point {
            EntryPoint::Wikidata => None,
            EntryPoint::EdgarSubmissions => Some(Search::EdgarSubmissions),
            EntryPoint::EdgarFullText => Some(Search::EdgarFullText),
            EntryPoint::Gdelt => Some(Search::Gdelt),
            EntryPoint::GoogleNews => Some(Search::GoogleNews),
            EntryPoint::HackerNews => Some(Search::HackerNews),
            EntryPoint::Bluesky => Some(Search::Bluesky),
        }
    }

    pub fn from_name(name: &str) -> Option<Search> {
        EntryPoint::parse(name).and_then(Search::from_entry_point)
    }
}

/// Result of one search. A failure is reported, never fatal to the others.
/// `pages` holds every response received, also when parsing failed.
pub struct Outcome {
    pub search: Search,
    pub result: Result<Vec<Lead>>,
    /// What the source had but did not return, in words.
    pub missed: Option<String>,
    pub pages: Vec<Page>,
}

pub struct EntryPoints {
    pub wikidata: Wikidata,
    pub edgar: Edgar,
    pub edgar_full_text: EdgarFullText,
    pub gdelt: Gdelt,
    pub google_news: GoogleNews,
    pub hacker_news: HackerNews,
    pub bluesky: Bluesky,
}

impl EntryPoints {
    pub fn new(http: Http) -> Self {
        let sec = Arc::new(Pacer::new(SEC_INTERVAL));
        EntryPoints {
            wikidata: Wikidata::new(http.clone()),
            edgar: Edgar::new(http.clone(), sec.clone()),
            edgar_full_text: EdgarFullText::new(http.clone(), sec),
            gdelt: Gdelt::new(http.clone()),
            google_news: GoogleNews::new(http.clone()),
            hacker_news: HackerNews::new(http.clone()),
            bluesky: Bluesky::new(http),
        }
    }

    pub async fn run(&self, search: Search, query: &Query) -> Outcome {
        let mut pages = Vec::new();
        let mut missed = None;
        let result = self
            .dispatch(search, query, &mut pages)
            .await
            .map(|mut found| {
                let over = found.leads.len().saturating_sub(query.limit);
                found.leads.truncate(query.limit);
                let cut = (over > 0).then(|| format!("{over} lower-ranked results"));
                missed = match (found.missed, cut) {
                    (Some(a), Some(b)) => Some(format!("{a}; {b}")),
                    (a, b) => a.or(b),
                };
                found.leads
            });
        if let Err(e) = &result {
            tracing::error!(entry_point = search.entry_point().as_str(), phrase = %query.phrase, error = %e, "entry point failed");
        }
        Outcome {
            search,
            result,
            missed,
            pages,
        }
    }

    async fn dispatch(
        &self,
        search: Search,
        query: &Query,
        pages: &mut Vec<Page>,
    ) -> Result<Found> {
        match search {
            Search::EdgarSubmissions => {
                let cik = query
                    .phrase
                    .parse()
                    .map_err(|_| SourceError::NotFound(format!("CIK {:?}", query.phrase)))?;
                let since = query.since.map(|s| s.date_naive());
                Ok(self.edgar.filings(cik, since, pages).await?.into())
            }
            Search::EdgarFullText => self.edgar_full_text.search(query, pages).await,
            Search::Gdelt => self.gdelt.search(query, pages).await,
            Search::GoogleNews => self.google_news.search(query, pages).await,
            Search::HackerNews => self.hacker_news.search(query, pages).await,
            Search::Bluesky => self.bluesky.search(query, pages).await,
        }
    }

    pub async fn search_all(&self, query: &Query) -> Vec<Outcome> {
        join_all(Search::TEXT.map(|search| self.run(search, query))).await
    }

    /// Wikidata gives names and tickers; EDGAR confirms the registrant by ticker, then by name.
    pub async fn resolve(&self, name: &str) -> Result<CompanyProfile> {
        let (wikidata, edgar_by_name) =
            tokio::join!(self.wikidata.resolve(name), self.edgar.resolve(name));

        let mut profile = match wikidata {
            Ok(Some(p)) => p,
            Ok(None) => CompanyProfile {
                name: name.to_string(),
                ..Default::default()
            },
            Err(e) => {
                tracing::error!(entry_point = "wikidata", error = %e, "entry point failed");
                CompanyProfile {
                    name: name.to_string(),
                    ..Default::default()
                }
            }
        };

        let registrant = match edgar_by_name {
            Ok(by_name) => self.registrant(&profile.tickers, by_name).await,
            Err(e) => Err(e),
        };
        match registrant {
            Ok(Some(r)) => merge_registrant(&mut profile, r),
            Ok(None) => {}
            Err(e) => {
                tracing::error!(entry_point = "edgar_submissions", error = %e, "entry point failed")
            }
        }

        if profile.wikidata_id.is_none() && profile.cik.is_none() {
            return Err(SourceError::NotFound(format!("company {name:?}")));
        }
        Ok(profile)
    }

    /// A ticker match beats a name match: names are ambiguous, tickers are not.
    async fn registrant(
        &self,
        tickers: &[String],
        by_name: Option<Registrant>,
    ) -> Result<Option<Registrant>> {
        for ticker in tickers {
            if let Some(r) = self.edgar.by_ticker(ticker).await? {
                return Ok(Some(r));
            }
        }
        Ok(by_name)
    }
}

fn merge_registrant(profile: &mut CompanyProfile, r: Registrant) {
    profile.cik = Some(r.cik);
    if profile.name != r.name && !profile.aliases.contains(&r.name) {
        profile.aliases.push(r.name);
    }
    for t in r.tickers {
        if !profile.tickers.contains(&t) {
            profile.tickers.push(t);
        }
    }
}
