//! Officers and directors from ownership reports (Forms 3 and 4): structured XML, no model.

use std::collections::HashSet;

use chrono::NaiveDate;
use domain::lead::FilingRef;
use futures::{StreamExt, TryStreamExt};
use quick_xml::Reader;
use quick_xml::events::Event;
use url::Url;

use super::edgar::Edgar;
use super::http::{Result, SourceError};

/// One person, from their newest ownership report for the issuer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Insider {
    /// As filed, e.g. "COOK TIMOTHY D".
    pub name_as_filed: String,
    /// Display form, e.g. "Timothy D. Cook".
    pub name: String,
    pub is_officer: bool,
    pub is_director: bool,
    /// Officer title as filed, trimmed; None for directors without one.
    pub title: Option<String>,
    pub filing: FilingRef,
    /// The raw XML document.
    pub url: Url,
    pub xml: String,
}

const FORMS: [&str; 4] = ["3", "4", "3/A", "4/A"];
const MAX_DOCUMENTS: usize = 80;
const MAX_STALE: usize = 25;
/// Reports fetched at once; the SEC pacer still spaces the requests.
const CONCURRENCY: usize = 6;
const SUFFIXES: [&str; 5] = ["jr", "sr", "ii", "iii", "iv"];

/// A reporting owner as it appears in one ownership document.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Owner {
    pub cik: Option<String>,
    pub name: String,
    pub is_officer: bool,
    pub is_director: bool,
    pub title: Option<String>,
}

impl Owner {
    fn key(&self) -> String {
        match &self.cik {
            Some(c) => c.trim_start_matches('0').to_string(),
            None => self.name.to_uppercase(),
        }
    }
}

/// People who filed a Form 3 or 4 for the issuer on or after `since`, newest report per person.
pub async fn insiders(edgar: &Edgar, cik: u64, since: NaiveDate) -> Result<Vec<Insider>> {
    Ok(collect(edgar, cik, since).await?.0)
}

/// Insiders plus the number of documents fetched.
pub async fn collect(edgar: &Edgar, cik: u64, since: NaiveDate) -> Result<(Vec<Insider>, usize)> {
    let mut leads = edgar.filings(cik, Some(since), &mut Vec::new()).await?;
    leads.retain(|l| {
        l.filing
            .as_ref()
            .is_some_and(|f| FORMS.contains(&f.form.as_str()))
    });
    leads.sort_by_key(|l| std::cmp::Reverse(l.filing.as_ref().map(|f| f.filed)));

    let mut seen = HashSet::new();
    let mut found: Vec<Insider> = Vec::new();
    let mut stale = 0;
    let mut fetched = 0;
    let reports = leads
        .into_iter()
        .filter_map(|l| Some((raw_url(&l.url), l.filing?)))
        .take(MAX_DOCUMENTS);
    // In order, so the newest report per person comes first.
    let mut reports = futures::stream::iter(reports)
        .map(|(url, filing)| async move {
            let xml = edgar.document(&url).await?;
            Ok::<_, SourceError>((url, filing, xml))
        })
        .buffered(CONCURRENCY);
    while stale < MAX_STALE
        && let Some((url, filing, xml)) = reports.try_next().await?
    {
        fetched += 1;
        let mut fresh = false;
        for owner in parse_owners(&xml, &url).unwrap_or_default() {
            if !(owner.is_officer || owner.is_director) || !seen.insert(owner.key()) {
                continue;
            }
            fresh = true;
            found.push(Insider {
                name: display_name(&owner.name),
                name_as_filed: owner.name,
                is_officer: owner.is_officer,
                is_director: owner.is_director,
                title: owner.title,
                filing: filing.clone(),
                url: url.clone(),
                xml: xml.clone(),
            });
        }
        stale = if fresh { 0 } else { stale + 1 };
    }
    found.sort_by(|a, b| {
        rank(a)
            .cmp(&rank(b))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok((found, fetched))
}

/// The raw XML next to the XSL-rendered primary document.
fn raw_url(url: &Url) -> Url {
    let segments: Vec<&str> = url.path_segments().map(|s| s.collect()).unwrap_or_default();
    if segments.len() <= 5 {
        return url.clone();
    }
    let mut raw = url.clone();
    raw.set_path(&format!(
        "/{}/{}",
        segments[..5].join("/"),
        segments[segments.len() - 1]
    ));
    raw
}

fn rank(i: &Insider) -> u8 {
    if !i.is_officer {
        return 4;
    }
    let t = i.title.as_deref().unwrap_or("").to_lowercase();
    let has = |w: &str| t.split(|c: char| !c.is_alphanumeric()).any(|x| x == w);
    if t.contains("chief executive") || has("ceo") {
        0
    } else if t.contains("chief financial") || has("cfo") {
        1
    } else if t.contains("chief operating")
        || has("coo")
        || (t.contains("president") && !t.contains("vice president"))
    {
        2
    } else {
        3
    }
}

/// Reporting owners of one ownership document.
pub fn parse_owners(xml: &str, url: &Url) -> Result<Vec<Owner>> {
    let mut reader = Reader::from_str(xml);
    let mut owners = Vec::new();
    let mut current: Option<Owner> = None;
    let mut field: Option<String> = None;
    let mut text = String::new();
    loop {
        let event = reader
            .read_event()
            .map_err(|e| SourceError::parse(url.as_str(), e))?;
        match event {
            Event::Start(e) => {
                let name = e.local_name().as_ref().to_string();
                if name == "reportingOwner" {
                    current = Some(Owner::default());
                }
                text.clear();
                field = Some(name);
            }
            Event::Text(t) => text.push_str(&t.xml10_content()),
            Event::GeneralRef(r) => match r.resolve_char_ref() {
                Ok(Some(c)) => text.push(c),
                _ => match &*r {
                    "amp" => text.push('&'),
                    "lt" => text.push('<'),
                    "gt" => text.push('>'),
                    "quot" => text.push('"'),
                    "apos" => text.push('\''),
                    _ => {}
                },
            },
            Event::End(e) => {
                let name = e.local_name().as_ref().to_string();
                if name == "reportingOwner" {
                    owners.extend(current.take().filter(|o| !o.name.is_empty()));
                } else if let (Some(o), Some(f)) = (current.as_mut(), field.as_deref())
                    && f == name
                {
                    let v = text.split_whitespace().collect::<Vec<_>>().join(" ");
                    let flag = matches!(v.to_lowercase().as_str(), "1" | "true");
                    match f {
                        "rptOwnerCik" if !v.is_empty() => o.cik = Some(v),
                        "rptOwnerName" => o.name = v,
                        "isOfficer" => o.is_officer = flag,
                        "isDirector" => o.is_director = flag,
                        "officerTitle" if !v.is_empty() => o.title = Some(v),
                        _ => {}
                    }
                }
                field = None;
                text.clear();
            }
            Event::Eof => break,
            _ => {}
        }
    }
    for o in &mut owners {
        if !o.is_officer {
            o.title = None;
        }
    }
    Ok(owners)
}

fn bare(token: &str) -> String {
    token
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase()
}

fn is_suffix(token: &str) -> bool {
    SUFFIXES.contains(&bare(token).as_str())
}

fn suffix_display(token: &str) -> String {
    match bare(token).as_str() {
        "jr" => "Jr.".into(),
        "sr" => "Sr.".into(),
        t => t.to_uppercase(),
    }
}

fn title_case(word: &str) -> String {
    let all_upper = !word.chars().any(|c| c.is_lowercase());
    let all_lower = !word.chars().any(|c| c.is_uppercase());
    if !(all_upper || all_lower) {
        return word.to_string();
    }
    word.split_inclusive(['-', '\''])
        .map(|part| {
            let mut cs = part.chars();
            let Some(first) = cs.next() else {
                return String::new();
            };
            let s: String = first
                .to_uppercase()
                .chain(cs.as_str().to_lowercase().chars())
                .collect();
            match s.strip_prefix("Mc") {
                Some(tail)
                    if tail.chars().count() > 1 && tail.chars().all(|c| c.is_alphabetic()) =>
                {
                    let mut t = tail.chars();
                    let head: String = t.next().unwrap().to_uppercase().collect();
                    format!("Mc{head}{}", t.as_str())
                }
                _ => s,
            }
        })
        .collect()
}

/// "COOK TIMOTHY D" or "Cook, Timothy D" to "Timothy D. Cook".
pub fn display_name(raw: &str) -> String {
    let (last, rest) = match raw.split_once(',') {
        Some((l, r)) => (l.trim().to_string(), r.replace(',', " ")),
        None => match raw.trim().split_once(char::is_whitespace) {
            Some((l, r)) => (l.to_string(), r.to_string()),
            None => return title_case(raw.trim()),
        },
    };
    let mut suffixes = Vec::new();
    let mut given = Vec::new();
    for t in rest.split_whitespace() {
        if is_suffix(t) {
            suffixes.push(suffix_display(t));
        } else if t.chars().count() == 1 && t.chars().all(|c| c.is_alphabetic()) {
            given.push(format!("{}.", t.to_uppercase()));
        } else {
            given.push(title_case(t));
        }
    }
    let mut surname = Vec::new();
    for t in last.split_whitespace() {
        if is_suffix(t) {
            suffixes.push(suffix_display(t));
        } else {
            surname.push(title_case(t));
        }
    }
    given
        .into_iter()
        .chain(surname)
        .chain(suffixes)
        .collect::<Vec<_>>()
        .join(" ")
}

fn name_tokens(name: &str) -> Vec<String> {
    name.split_whitespace()
        .filter(|t| !is_suffix(t))
        .map(bare)
        .filter(|t| !t.is_empty())
        .collect()
}

/// "Tim Cook" and "Timothy D. Cook" are the same person: same surname, compatible first name.
pub fn same_person(a: &str, b: &str) -> bool {
    let (a, b) = (name_tokens(a), name_tokens(b));
    let (Some((sa, fa)), Some((sb, fb))) = (a.split_last(), b.split_last()) else {
        return false;
    };
    let (Some(fa), Some(fb)) = (fa.first(), fb.first()) else {
        return false;
    };
    sa == sb && (fa.starts_with(fb.as_str()) || fb.starts_with(fa.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MULTI: &str = include_str!("fixtures/insiders_form4_multi.xml");
    const DIRECTOR: &str = include_str!("fixtures/insiders_form4_director.xml");

    fn url() -> Url {
        Url::parse("https://www.sec.gov/Archives/edgar/data/320193/1/x.xml").unwrap()
    }

    #[test]
    fn multi_owner_with_numeric_booleans() {
        let owners = parse_owners(MULTI, &url()).unwrap();
        assert_eq!(owners.len(), 3);
        assert_eq!(owners[0].name, "COOK TIMOTHY D");
        assert_eq!(owners[0].cik.as_deref(), Some("0001214156"));
        assert!(owners[0].is_officer && owners[0].is_director);
        assert_eq!(owners[0].title.as_deref(), Some("Chief Executive Officer"));
        assert_eq!(owners[1].name, "Smith & Sons Family Trust");
        assert!(!owners[1].is_officer && !owners[1].is_director);
        assert_eq!(owners[2].name, "O'BRIEN DEIRDRE");
        assert!(owners[2].is_officer && !owners[2].is_director);
    }

    #[test]
    fn director_with_text_booleans_and_empty_title() {
        let owners = parse_owners(DIRECTOR, &url()).unwrap();
        assert_eq!(owners.len(), 1);
        assert!(owners[0].is_director && !owners[0].is_officer);
        assert_eq!(owners[0].title, None);
    }

    #[test]
    fn raw_url_drops_xsl_directory() {
        let u = Url::parse(
            "https://www.sec.gov/Archives/edgar/data/320193/000114036125001/xslF345X05/wk-form4_1.xml",
        )
        .unwrap();
        assert_eq!(
            raw_url(&u).as_str(),
            "https://www.sec.gov/Archives/edgar/data/320193/000114036125001/wk-form4_1.xml"
        );
        assert_eq!(raw_url(&raw_url(&u)), raw_url(&u));
    }

    #[test]
    fn display_names() {
        for (raw, want) in [
            ("COOK TIMOTHY D", "Timothy D. Cook"),
            ("Ternus John", "John Ternus"),
            ("O'BRIEN DEIRDRE", "Deirdre O'Brien"),
            ("Borders Ben", "Ben Borders"),
            ("Smith, John A", "John A. Smith"),
            ("SMITH JOHN A JR", "John A. Smith Jr."),
            ("Smith, John III", "John Smith III"),
            ("MCDONALD RONALD", "Ronald McDonald"),
            ("SMITH-JONES MARY ANN", "Mary Ann Smith-Jones"),
            ("Huang Jen-Hsun", "Jen-Hsun Huang"),
            ("HUANG JEN-HSUN", "Jen-Hsun Huang"),
            ("Madonna", "Madonna"),
        ] {
            assert_eq!(display_name(raw), want, "{raw}");
        }
    }

    #[test]
    fn same_person_rules() {
        assert!(same_person("Tim Cook", "Timothy D. Cook"));
        assert!(same_person("Satya Nadella", "Satya Nadella"));
        assert!(same_person("Amy Hood", "Amy E. Hood"));
        assert!(same_person("amy hood", "AMY E. HOOD"));
        assert!(same_person("T. Cook", "Tim Cook"));
        assert!(same_person("John Smith Jr.", "John A. Smith"));
        assert!(!same_person("Tim Cook", "Tim Cooke"));
        assert!(!same_person("Kevin Parekh", "Kevan Parekh"));
        assert!(!same_person("Cook", "Tim Cook"));
    }

    fn insider(title: Option<&str>, officer: bool) -> Insider {
        Insider {
            name_as_filed: "n".into(),
            name: "n".into(),
            is_officer: officer,
            is_director: !officer,
            title: title.map(Into::into),
            filing: FilingRef {
                cik: 1,
                filer: "x".into(),
                accession: "a".into(),
                form: "4".into(),
                filed: NaiveDate::from_ymd_opt(2025, 1, 1).unwrap(),
                period: None,
            },
            url: url(),
            xml: String::new(),
        }
    }

    #[test]
    fn ranking() {
        let r = |t: &str| rank(&insider(Some(t), true));
        assert_eq!(r("Chief Executive Officer"), 0);
        assert_eq!(r("Executive Vice President, Chief Financial Officer"), 1);
        assert_eq!(r("Chief Operating Officer"), 2);
        assert_eq!(r("President"), 2);
        assert_eq!(r("Senior Vice President"), 3);
        assert_eq!(rank(&insider(None, false)), 4);
    }

    #[tokio::test]
    #[ignore = "live SEC"]
    async fn live_insiders() {
        use crate::sources::http::Pacer;
        use std::sync::Arc;
        use std::time::{Duration, Instant};

        let edgar = Edgar::new(
            crate::sources::http::test_http(),
            Arc::new(Pacer::new(Duration::from_millis(150))),
        );
        let since = chrono::Utc::now().date_naive() - chrono::Months::new(24);
        let cases: [(u64, Vec<Vec<&str>>); 3] = [
            (320193, vec![vec!["John Ternus"]]),
            (
                789019,
                vec![vec!["Satya Nadella"], vec!["Amy E. Hood", "Amy Hood"]],
            ),
            (1045810, vec![vec!["Jen-Hsun Huang", "Jensen Huang"]]),
        ];
        for (cik, wants) in cases {
            let t = Instant::now();
            let (list, docs) = collect(&edgar, cik, since).await.unwrap();
            println!(
                "== {cik}: {} insiders, {docs} documents, {:?}",
                list.len(),
                t.elapsed()
            );
            for i in &list {
                println!(
                    "{:<28} officer={:<5} director={:<5} {:<50} {}",
                    i.name,
                    i.is_officer,
                    i.is_director,
                    i.title.as_deref().unwrap_or("-"),
                    i.filing.filed
                );
            }
            for alts in wants {
                assert!(
                    list.iter()
                        .any(|i| alts.iter().any(|w| same_person(&i.name, w))),
                    "{cik} missing {alts:?}"
                );
            }
            if cik == 320193 {
                assert!(list.iter().any(|i| i.name == "John Ternus"
                    && i.is_officer
                    && i.title.as_deref().is_some_and(|t| t.contains("CEO"))));
            }
        }
    }
}
