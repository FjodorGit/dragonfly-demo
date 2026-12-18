use std::sync::Arc;

use domain::entity::CompanyProfile;
use domain::lead::{EntryPoint as Search, Lead, Query};
use futures::future::join_all;

use super::bluesky::Bluesky;
use super::edgar::{Edgar, Registrant, SEC_INTERVAL};
use super::edgar_fts::EdgarFullText;
use super::feed::Feeds;
use super::gdelt::Gdelt;
use super::google_news::GoogleNews;
use super::hacker_news::HackerNews;
use super::http::{Found, Http, Pacer, Page, Result, SourceError};
use super::wikidata::Wikidata;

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
    wikidata: Wikidata,
    pub edgar: Edgar,
    edgar_full_text: EdgarFullText,
    gdelt: Gdelt,
    google_news: GoogleNews,
    hacker_news: HackerNews,
    bluesky: Bluesky,
    pub feeds: Feeds,
}

impl EntryPoints {
    pub fn new(contact: Http, open: Http) -> Self {
        let sec = Arc::new(Pacer::new(SEC_INTERVAL));
        EntryPoints {
            wikidata: Wikidata::new(contact.clone()),
            edgar: Edgar::new(contact.clone(), sec.clone()),
            edgar_full_text: EdgarFullText::new(contact.clone(), sec),
            gdelt: Gdelt::new(open.clone()),
            google_news: GoogleNews::new(open.clone()),
            hacker_news: HackerNews::new(open.clone()),
            bluesky: Bluesky::new(open.clone()),
            feeds: Feeds::new(open, contact),
        }
    }

    pub async fn run(&self, search: Search, query: &Query) -> Outcome {
        self.run_named(search, query, &[]).await
    }

    /// `names`: what a feed item must mention to be a lead; only feeds use them.
    pub async fn run_named(&self, search: Search, query: &Query, names: &[String]) -> Outcome {
        let mut pages = Vec::new();
        let mut missed = None;
        let result = self
            .dispatch(search, query, names, &mut pages)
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
            tracing::error!(entry_point = search.as_str(), phrase = %query.phrase, error = %e, "entry point failed");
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
        names: &[String],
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
            Search::Feed => self.feeds.poll(query, names, pages).await,
        }
    }

    pub async fn search_all(&self, query: &Query) -> Vec<Outcome> {
        join_all(Search::TEXT.map(|search| self.run(search, query))).await
    }

    /// Wikidata gives names and tickers; EDGAR confirms the registrant by ticker, then by name.
    pub async fn resolve(&self, name: &str) -> Result<CompanyProfile> {
        let (wikidata, edgar_by_name) =
            tokio::join!(self.wikidata.resolve(name), self.edgar.resolve(name));

        let mut profile = wikidata
            .unwrap_or_else(|e| {
                tracing::error!(entry_point = "wikidata", error = %e, "entry point failed");
                None
            })
            .unwrap_or_else(|| CompanyProfile {
                name: name.to_string(),
                ..Default::default()
            });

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
