//! SEC EDGAR: company ticker list and per-registrant submissions. No key, User-Agent required.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use chrono::NaiveDate;
use domain::lead::{EntryPoint, FilingRef, Lead};
use serde::Deserialize;
use tokio::sync::OnceCell;
use url::Url;

use super::http::{Http, Pacer, Page, Result, SourceError};

/// SEC allows 10 requests per second per IP, across all its hosts.
pub const SEC_INTERVAL: Duration = Duration::from_millis(150);
const TICKERS_URL: &str = "https://www.sec.gov/files/company_tickers.json";
const SUBMISSIONS_URL: &str = "https://data.sec.gov/submissions";
const ARCHIVES_URL: &str = "https://www.sec.gov/Archives/edgar/data";
const LEGAL_SUFFIXES: [&str; 13] = [
    "INC",
    "CORP",
    "CORPORATION",
    "CO",
    "LTD",
    "PLC",
    "LLC",
    "HOLDINGS",
    "GROUP",
    "SA",
    "AG",
    "NV",
    "LP",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registrant {
    pub cik: u64,
    /// Position in the SEC ticker list, which is ordered by market value; 0 is largest.
    pub rank: usize,
    pub name: String,
    pub tickers: Vec<String>,
}

pub struct Edgar {
    http: Http,
    pacer: Arc<Pacer>,
    registrants: OnceCell<Vec<Registrant>>,
}

impl Edgar {
    pub fn new(http: Http, sec: Arc<Pacer>) -> Self {
        Edgar {
            http,
            pacer: sec,
            registrants: OnceCell::new(),
        }
    }

    /// Every registrant with a ticker, cached for the process.
    pub async fn registrants(&self) -> Result<&[Registrant]> {
        let list = self
            .registrants
            .get_or_try_init(|| async {
                self.pacer.wait().await;
                let body = self.http.text(self.http.get(TICKERS_URL)).await?;
                parse_tickers(&body)
            })
            .await?;
        Ok(list)
    }

    pub async fn by_ticker(&self, ticker: &str) -> Result<Option<Registrant>> {
        let list = self.registrants().await?;
        Ok(match_ticker(list, ticker).cloned())
    }

    /// Best registrant match for a company name. None when nothing matches well.
    pub async fn resolve(&self, name: &str) -> Result<Option<Registrant>> {
        let list = self.registrants().await?;
        Ok(match_name(list, name).cloned())
    }

    /// The registrant's own filings since a date, newest first, as leads with `filing` set; plus,
    /// whatever their date, its current periodic reports and recent earnings releases (see
    /// `primary_reports`), so a company always has its own figures to read.
    pub async fn filings(
        &self,
        cik: u64,
        since: Option<NaiveDate>,
        pages: &mut Vec<Page>,
    ) -> Result<Vec<Lead>> {
        let url = format!("{SUBMISSIONS_URL}/CIK{cik:010}.json");
        self.pacer.wait().await;
        let body = self
            .http
            .record(self.http.get(&url), pages)
            .await?
            .to_string();
        let filed = parse_submissions(&body, cik)?;
        let mut leads: Vec<Lead> = filed
            .iter()
            .filter(|f| since.is_none_or(|s| f.lead.filing.as_ref().is_some_and(|r| r.filed >= s)))
            .map(|f| f.lead.clone())
            .collect();
        for f in primary_reports(&filed) {
            if f.earnings() {
                leads.extend(self.exhibits(&f.lead, pages).await?);
            }
            leads.push(f.lead.clone());
        }
        let mut seen = std::collections::HashSet::new();
        leads.retain(|l| seen.insert(l.url.clone()));
        leads.sort_by_key(|l| std::cmp::Reverse(l.published_at));
        Ok(leads)
    }

    /// A filing's press-release exhibits (EX-99), as leads of their own.
    async fn exhibits(&self, filing: &Lead, pages: &mut Vec<Page>) -> Result<Vec<Lead>> {
        let Some(r) = &filing.filing else {
            return Ok(vec![]);
        };
        let folder = format!("{ARCHIVES_URL}/{}/{}", r.cik, r.accession.replace('-', ""));
        let index = format!("{folder}/index.json");
        self.pacer.wait().await;
        let body = self.http.record(self.http.get(&index), pages).await?;
        let mut out = Vec::new();
        for (name, form) in exhibit_names(body).map_err(|e| SourceError::parse(&index, e))? {
            let url = Url::parse(&format!("{folder}/{name}"))
                .map_err(|e| SourceError::parse(&index, e))?;
            let mut lead = Lead::new(EntryPoint::EdgarSubmissions, url);
            lead.title = Some(format!(
                "{form}: press release with {} filed {}",
                r.form, r.filed
            ));
            lead.publisher = filing.publisher.clone();
            lead.published_at = filing.published_at;
            lead.filing = Some(FilingRef { form, ..r.clone() });
            out.push(lead);
        }
        Ok(out)
    }

    /// Newest original 10-K (not 10-K/A) in the registrant's recent filings.
    pub async fn latest_annual_report(&self, cik: u64) -> Result<Option<AnnualReport>> {
        let url = format!("{SUBMISSIONS_URL}/CIK{cik:010}.json");
        self.pacer.wait().await;
        let body = self.http.text(self.http.get(&url)).await?;
        let leads = parse_submissions(&body, cik)?
            .into_iter()
            .map(|f| f.lead)
            .collect();
        Ok(newest_annual_report(leads))
    }

    /// A filing document's raw body, through the shared SEC pacer.
    pub async fn document(&self, url: &Url) -> Result<String> {
        self.pacer.wait().await;
        self.http.text(self.http.get(url.as_str())).await
    }
}

/// A filing's primary document; fetch its text with `Edgar::document`.
#[derive(Debug, Clone, PartialEq)]
pub struct AnnualReport {
    pub filing: FilingRef,
    pub url: Url,
}

pub fn newest_annual_report(leads: Vec<Lead>) -> Option<AnnualReport> {
    leads
        .into_iter()
        .filter_map(|l| {
            let filing = l.filing?;
            (filing.form == "10-K").then_some(AnnualReport { filing, url: l.url })
        })
        .max_by_key(|r| r.filing.filed)
}

#[derive(Deserialize)]
struct TickerRow {
    cik_str: u64,
    ticker: String,
    title: String,
}

pub fn parse_tickers(body: &str) -> Result<Vec<Registrant>> {
    let rows: BTreeMap<String, TickerRow> =
        serde_json::from_str(body).map_err(|e| SourceError::parse(TICKERS_URL, e))?;
    let mut by_cik: BTreeMap<u64, Registrant> = BTreeMap::new();
    for (key, row) in rows {
        let rank = key.parse().unwrap_or(usize::MAX);
        let r = by_cik.entry(row.cik_str).or_insert_with(|| Registrant {
            cik: row.cik_str,
            rank,
            name: row.title,
            tickers: vec![],
        });
        r.rank = r.rank.min(rank);
        r.tickers.push(row.ticker);
    }
    Ok(by_cik.into_values().collect())
}

pub fn match_ticker<'a>(list: &'a [Registrant], ticker: &str) -> Option<&'a Registrant> {
    list.iter().find(|r| {
        r.tickers
            .iter()
            .any(|t| t.eq_ignore_ascii_case(ticker.trim()))
    })
}

fn normalize(name: &str) -> Vec<String> {
    let mut words: Vec<String> = name
        .to_uppercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect();
    while words.len() > 1
        && words
            .last()
            .is_some_and(|w| LEGAL_SUFFIXES.contains(&w.as_str()))
    {
        words.pop();
    }
    words
}

/// Exact normalized match wins; else the shortest title starting with the name as whole words.
pub fn match_name<'a>(list: &'a [Registrant], name: &str) -> Option<&'a Registrant> {
    let wanted = normalize(name);
    if wanted.is_empty() {
        return None;
    }
    let normalized: Vec<(Vec<String>, &Registrant)> =
        list.iter().map(|r| (normalize(&r.name), r)).collect();
    if let Some((_, r)) = normalized
        .iter()
        .filter(|(n, _)| *n == wanted)
        .min_by_key(|(_, r)| r.cik)
    {
        return Some(r);
    }
    normalized
        .iter()
        .filter(|(n, _)| n.starts_with(&wanted))
        .min_by_key(|(n, r)| (n.len(), r.name.len(), r.cik))
        .map(|(_, r)| *r)
}

#[derive(Deserialize)]
struct Submissions {
    name: String,
    filings: FilingsBlock,
}

#[derive(Deserialize)]
struct FilingsBlock {
    recent: Recent,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Recent {
    accession_number: Vec<String>,
    filing_date: Vec<String>,
    report_date: Vec<String>,
    form: Vec<String>,
    primary_document: Vec<String>,
    primary_doc_description: Vec<String>,
    /// 8-K item numbers, comma separated ("2.02,9.01").
    #[serde(default)]
    items: Vec<String>,
}

/// One filing from the submissions list, with its 8-K items.
#[derive(Debug, Clone)]
pub struct Filed {
    pub lead: Lead,
    pub items: String,
}

impl Filed {
    fn form(&self) -> &str {
        self.lead.filing.as_ref().map_or("", |f| f.form.as_str())
    }

    fn filed(&self) -> Option<NaiveDate> {
        self.lead.filing.as_ref().map(|f| f.filed)
    }

    /// An 8-K announcing results (item 2.02).
    pub fn earnings(&self) -> bool {
        self.form() == "8-K" && self.items.split(',').any(|i| i.trim() == "2.02")
    }
}

/// Earnings releases kept, newest first, and how far back they may go.
const EARNINGS_RELEASES: usize = 4;
const EARNINGS_DAYS: i64 = 400;
/// 10-Qs kept after the newest 10-K.
const QUARTERLY_REPORTS: usize = 3;

/// The filings that state the company's own figures and plans, whatever their date: the newest
/// 10-K, the 10-Qs filed since (at most 3), the newest proxy statement, and the earnings 8-Ks of
/// the last 400 days (at most 4). Amendments are left out.
pub fn primary_reports(filed: &[Filed]) -> Vec<&Filed> {
    let newest = |form: &str| {
        filed
            .iter()
            .filter(|f| f.form() == form)
            .max_by_key(|f| f.filed())
    };
    let annual = newest("10-K");
    let since_annual = annual.and_then(Filed::filed);
    let mut quarterly: Vec<&Filed> = filed
        .iter()
        .filter(|f| f.form() == "10-Q" && since_annual.is_none_or(|a| f.filed() > Some(a)))
        .collect();
    quarterly.sort_by_key(|f| std::cmp::Reverse(f.filed()));
    quarterly.truncate(QUARTERLY_REPORTS);
    let latest = filed.iter().filter_map(Filed::filed).max();
    let mut earnings: Vec<&Filed> = filed
        .iter()
        .filter(|f| f.earnings())
        .filter(|f| match (latest, f.filed()) {
            (Some(l), Some(d)) => (l - d).num_days() <= EARNINGS_DAYS,
            _ => false,
        })
        .collect();
    earnings.sort_by_key(|f| std::cmp::Reverse(f.filed()));
    earnings.truncate(EARNINGS_RELEASES);
    annual
        .into_iter()
        .chain(quarterly)
        .chain(newest("DEF 14A"))
        .chain(earnings)
        .collect()
}

/// Press-release exhibits in a filing folder's `index.json`, with the form they get: files
/// named like `msft-ex99_1.htm` become EX-99.1.
pub fn exhibit_names(index_json: &str) -> std::result::Result<Vec<(String, String)>, String> {
    let v: serde_json::Value = serde_json::from_str(index_json).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for item in v
        .pointer("/directory/item")
        .and_then(|i| i.as_array())
        .into_iter()
        .flatten()
    {
        let Some(name) = item.get("name").and_then(|n| n.as_str()) else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if !(lower.ends_with(".htm") || lower.ends_with(".html")) {
            continue;
        }
        let Some(at) = lower.find("ex99").or_else(|| lower.find("ex-99")) else {
            continue;
        };
        let rest = lower[at..]
            .trim_start_matches("ex-99")
            .trim_start_matches("ex99");
        let n: String = rest
            .trim_start_matches(['_', '-', '.'])
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        let form = if n.is_empty() {
            "EX-99".to_string()
        } else {
            format!("EX-99.{n}")
        };
        out.push((name.to_string(), form));
    }
    Ok(out)
}

#[cfg(test)]
fn parse_filings(body: &str, cik: u64, since: Option<NaiveDate>) -> Result<Vec<Lead>> {
    let mut leads: Vec<Lead> = parse_submissions(body, cik)?
        .into_iter()
        .map(|f| f.lead)
        .filter(|l| since.is_none_or(|s| l.filing.as_ref().is_some_and(|f| f.filed >= s)))
        .collect();
    leads.sort_by_key(|l| std::cmp::Reverse(l.published_at));
    Ok(leads)
}

/// Every filing in the submissions list, in its order.
pub fn parse_submissions(body: &str, cik: u64) -> Result<Vec<Filed>> {
    let err = |e: &dyn ToString| {
        SourceError::parse(
            format!("{SUBMISSIONS_URL}/CIK{cik:010}.json"),
            e.to_string(),
        )
    };
    let sub: Submissions = serde_json::from_str(body).map_err(|e| err(&e))?;
    let r = sub.filings.recent;
    let mut leads = Vec::new();
    for i in 0..r.accession_number.len() {
        let (Some(accession), Some(filed), Some(form), Some(doc)) = (
            r.accession_number.get(i),
            r.filing_date.get(i),
            r.form.get(i),
            r.primary_document.get(i),
        ) else {
            return Err(err(&"mismatched array lengths"));
        };
        if doc.is_empty() {
            continue;
        }
        let filed = NaiveDate::parse_from_str(filed, "%Y-%m-%d").map_err(|e| err(&e))?;
        let period = r
            .report_date
            .get(i)
            .and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok());
        let url = Url::parse(&format!(
            "{ARCHIVES_URL}/{cik}/{}/{doc}",
            accession.replace('-', "")
        ))
        .map_err(|e| err(&e))?;
        let description = r.primary_doc_description.get(i).filter(|d| !d.is_empty());
        let mut lead = Lead::new(EntryPoint::EdgarSubmissions, url);
        lead.title = Some(match description {
            Some(d) => format!("{form}: {d}"),
            None => form.clone(),
        });
        lead.publisher = Some(sub.name.clone());
        lead.published_at = filed.and_hms_opt(0, 0, 0).map(|t| t.and_utc());
        lead.filing = Some(FilingRef {
            cik,
            filer: sub.name.clone(),
            accession: accession.clone(),
            form: form.clone(),
            filed,
            period,
        });
        leads.push(Filed {
            lead,
            items: r.items.get(i).cloned().unwrap_or_default(),
        });
    }
    Ok(leads)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registrants() -> Vec<Registrant> {
        parse_tickers(include_str!("fixtures/edgar_tickers.json")).unwrap()
    }

    #[test]
    fn groups_tickers_by_cik() {
        let list = registrants();
        let alphabet = list.iter().find(|r| r.cik == 1652044).unwrap();
        assert!(alphabet.tickers.len() > 1);
        assert_eq!(list.iter().filter(|r| r.cik == 1652044).count(), 1);
    }

    #[test]
    fn ticker_is_case_insensitive_and_exact() {
        let list = registrants();
        assert_eq!(match_ticker(&list, "msft").unwrap().cik, 789019);
        assert_eq!(match_ticker(&list, "goog").unwrap().cik, 1652044);
        assert!(match_ticker(&list, "MSF").is_none());
    }

    #[test]
    fn resolves_names() {
        let list = registrants();
        assert_eq!(
            match_name(&list, "Microsoft").unwrap().name,
            "MICROSOFT CORP"
        );
        assert_eq!(
            match_name(&list, "Microsoft Corporation").unwrap().cik,
            789019
        );
        assert_eq!(match_name(&list, "Apple").unwrap().name, "Apple Inc.");
        assert_eq!(match_name(&list, "Apple Hospitality").unwrap().cik, 1418121);
        assert!(match_name(&list, "Zzyzx Qwerty").is_none());
        assert!(match_name(&list, "App").is_none());
    }

    #[test]
    fn parses_submissions_fixture() {
        let leads = parse_filings(
            include_str!("fixtures/edgar_submissions.json"),
            789019,
            None,
        )
        .unwrap();
        assert!(leads.len() >= 6);
        assert!(
            leads
                .windows(2)
                .all(|w| w[0].published_at >= w[1].published_at)
        );
        let first = &leads[0];
        let f = first.filing.as_ref().unwrap();
        assert_eq!(first.publisher.as_deref(), Some("MICROSOFT CORP"));
        assert_eq!(f.cik, 789019);
        let tail = format!("/{}/", f.accession.replace('-', ""));
        assert!(
            first
                .url
                .as_str()
                .starts_with("https://www.sec.gov/Archives/edgar/data/789019/")
        );
        assert!(first.url.as_str().contains(&tail));
        assert!(
            first
                .title
                .as_ref()
                .unwrap()
                .starts_with(&format!("{}: ", f.form))
        );
    }

    fn submissions_with_forms(forms: &[(&str, &str)]) -> String {
        let n = forms.len();
        let acc: Vec<String> = (0..n).map(|i| format!("0000000000-26-{i:06}")).collect();
        let filed: Vec<&str> = forms.iter().map(|f| f.1).collect();
        let form: Vec<&str> = forms.iter().map(|f| f.0).collect();
        serde_json::json!({
            "name": "ACME CORP",
            "filings": {"recent": {
                "accessionNumber": acc,
                "filingDate": filed,
                "reportDate": vec![""; n],
                "form": form,
                "primaryDocument": vec!["a.htm"; n],
                "primaryDocDescription": vec![""; n],
            }}
        })
        .to_string()
    }

    #[test]
    fn picks_newest_original_10k() {
        let body = submissions_with_forms(&[
            ("10-K/A", "2026-09-01"),
            ("8-K", "2026-08-01"),
            ("10-K", "2026-07-30"),
            ("10-K", "2025-07-30"),
        ]);
        let leads = parse_filings(&body, 1, None).unwrap();
        let got = newest_annual_report(leads).unwrap();
        assert_eq!(got.filing.accession, "0000000000-26-000002");
        assert!(got.url.as_str().ends_with("/000000000026000002/a.htm"));
    }

    #[test]
    fn no_annual_report_without_original_10k() {
        let body = submissions_with_forms(&[("10-K/A", "2026-09-01"), ("8-K", "2026-08-01")]);
        let leads = parse_filings(&body, 1, None).unwrap();
        assert!(newest_annual_report(leads).is_none());
    }

    #[test]
    fn since_filters_filings() {
        let body = include_str!("fixtures/edgar_submissions.json");
        let all = parse_filings(body, 789019, None).unwrap();
        let since = NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();
        let recent = parse_filings(body, 789019, Some(since)).unwrap();
        assert!(recent.len() < all.len());
        assert!(
            recent
                .iter()
                .all(|l| l.filing.as_ref().unwrap().filed >= since)
        );
    }

    #[tokio::test]
    #[ignore = "live network"]
    async fn live_resolve_and_filings() {
        let edgar = Edgar::new(
            crate::sources::http::test_http(),
            Arc::new(Pacer::new(SEC_INTERVAL)),
        );
        let msft = edgar.by_ticker("msft").await.unwrap().unwrap();
        assert_eq!(msft.cik, 789019);
        assert_eq!(
            edgar.resolve("Microsoft").await.unwrap().unwrap().cik,
            789019
        );
        assert_eq!(edgar.resolve("Apple").await.unwrap().unwrap().cik, 320193);
        let since = chrono::Utc::now().date_naive() - chrono::Duration::days(60);
        assert!(
            !edgar
                .filings(msft.cik, Some(since), &mut Vec::new())
                .await
                .unwrap()
                .is_empty()
        );
    }

    fn filed(form: &str, date: &str, items: &str) -> Filed {
        let url = Url::parse(&format!("https://www.sec.gov/{form}-{date}.htm")).unwrap();
        let mut lead = Lead::new(EntryPoint::EdgarSubmissions, url);
        lead.filing = Some(FilingRef {
            cik: 1,
            filer: "F".into(),
            accession: format!("a-{date}"),
            form: form.into(),
            filed: NaiveDate::parse_from_str(date, "%Y-%m-%d").unwrap(),
            period: None,
        });
        Filed {
            lead,
            items: items.into(),
        }
    }

    #[test]
    fn primary_reports_are_the_current_ones() {
        let all = vec![
            filed("8-K", "2026-12-09", "5.07"),
            filed("10-Q", "2026-10-28", ""),
            filed("8-K", "2026-10-28", "2.02,9.01"),
            filed("DEF 14A", "2026-10-21", ""),
            filed("10-K", "2026-07-29", ""),
            filed("8-K", "2026-07-29", "2.02,9.01"),
            filed("10-Q", "2026-04-29", ""),
            filed("8-K", "2026-04-29", "2.02,9.01"),
            filed("8-K", "2025-07-30", "2.02,9.01"),
            filed("DEF 14A", "2025-10-20", ""),
        ];
        let got: Vec<String> = primary_reports(&all)
            .iter()
            .map(|f| format!("{} {}", f.form(), f.filed().unwrap()))
            .collect();
        assert_eq!(
            got,
            [
                "10-K 2026-07-29",
                "10-Q 2026-10-28",
                "DEF 14A 2026-10-21",
                "8-K 2026-10-28",
                "8-K 2026-07-29",
                "8-K 2026-04-29"
            ]
        );
    }

    #[test]
    fn exhibits_by_file_name() {
        let index = r#"{"directory":{"item":[{"name":"msft-20261028.htm"},{"name":"msft-ex99_1.htm"},
            {"name":"ex-99.htm"},{"name":"d1ex992.htm"},{"name":"R1.htm"},{"name":"ex99_1.xml"}]}}"#;
        let got = exhibit_names(index).unwrap();
        assert_eq!(
            got,
            vec![
                ("msft-ex99_1.htm".to_string(), "EX-99.1".to_string()),
                ("ex-99.htm".to_string(), "EX-99".to_string()),
                ("d1ex992.htm".to_string(), "EX-99.2".to_string()),
            ]
        );
    }
}
