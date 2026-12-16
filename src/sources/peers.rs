//! The compensation peer group from the latest proxy statement (DEF 14A), matched against
//! the SEC ticker list. No model.

use std::collections::HashMap;

use domain::lead::FilingRef;
use url::Url;

use super::edgar::{Edgar, Registrant};
use super::http::Result;
use super::ten_k::html_to_text;

#[derive(Debug, Clone, PartialEq)]
pub struct PeerGroup {
    pub filing: FilingRef,
    pub url: Url,
    /// The whole statement as text (`ten_k::html_to_text`), stored as the source document.
    pub text: String,
    /// The passage listing the peers, verbatim from `text`.
    pub passage: String,
    pub peers: Vec<Peer>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Peer {
    /// As written in the passage, e.g. "Alphabet".
    pub name: String,
    pub registrant: Registrant,
}

/// None when the registrant has no proxy statement among its recent filings or no peer
/// group could be found confidently.
pub async fn peer_group(edgar: &Edgar, cik: u64) -> Result<Option<PeerGroup>> {
    let leads = edgar.filings(cik, None, &mut Vec::new()).await?;
    let Some((lead, filing)) = leads.into_iter().find_map(|mut l| {
        let f = l.filing.take()?;
        (f.form == "DEF 14A").then_some((l, f))
    }) else {
        return Ok(None);
    };
    let text = html_to_text(&edgar.document(&lead.url).await?);
    let registrants = edgar.registrants().await?;
    let Some((passage, peers)) = find_passage(&text, cik, registrants) else {
        return Ok(None);
    };
    Ok(Some(PeerGroup {
        filing,
        url: lead.url,
        text,
        passage,
        peers,
    }))
}

const ANCHORS: [&str; 6] = [
    "peer group",
    "peer compan",
    "comparator group",
    "consists of",
    "comprised of",
    "composed of",
];
const WINDOW: usize = 3000;
const MAX_GAP: usize = 200;
const MIN_PEERS: usize = 3;
const PREFIX_RANK_LIMIT: usize = 2500;
const TICKER_RANK_LIMIT: usize = 1000;
const MAX_PREFIX_WORDS: usize = 6;

const SUFFIXES: [&str; 14] = [
    "INC",
    "CORP",
    "CORPORATION",
    "CO",
    "COMPANY",
    "LTD",
    "LIMITED",
    "PLC",
    "LLC",
    "LP",
    "NV",
    "SA",
    "AG",
    "SE",
];

const BLOCKED: [&str; 7] = [
    "INDEX", "INDICES", "NASDAQ", "DOW", "JONES", "RUSSELL", "MSCI",
];

const STOP_WORDS: [&str; 62] = [
    "THE",
    "OUR",
    "WE",
    "COMPENSATION",
    "COMMITTEE",
    "PEOPLE",
    "INFORMATION",
    "TECHNOLOGY",
    "TECHNOLOGIES",
    "FINANCIAL",
    "GROUP",
    "COMPANY",
    "COMPANIES",
    "PEER",
    "TABLE",
    "CONTENTS",
    "BOARD",
    "DIRECTORS",
    "PROXY",
    "STATEMENT",
    "SUMMARY",
    "GOVERNANCE",
    "PROPOSALS",
    "OTHER",
    "FISCAL",
    "YEAR",
    "NAMED",
    "EXECUTIVE",
    "OFFICERS",
    "AUDIT",
    "FINANCE",
    "MATTERS",
    "MEETING",
    "MARKET",
    "REVENUE",
    "ANNUAL",
    "GLOBAL",
    "INTERNATIONAL",
    "AMERICAN",
    "UNITED",
    "NATIONAL",
    "FIRST",
    "GENERAL",
    "ENERGY",
    "HEALTH",
    "MEDIA",
    "SERVICES",
    "SYSTEMS",
    "SOFTWARE",
    "COMMUNICATIONS",
    "PRODUCTS",
    "JANUARY",
    "FEBRUARY",
    "MARCH",
    "APRIL",
    "MAY",
    "JUNE",
    "JULY",
    "AUGUST",
    "SEPTEMBER",
    "OCTOBER",
    "NOVEMBER",
];

const STOP_TICKERS: [&str; 24] = [
    "AND", "FOR", "ALL", "NOW", "ARE", "CEO", "CFO", "TSR", "NEO", "NEOS", "USD", "EPS", "ESG",
    "THE", "INC", "LOGO", "CAP", "ROE", "ROIC", "PSU", "RSU", "LTI", "STI", "GAAP",
];

fn normalize(name: &str) -> String {
    let upper = name.to_uppercase();
    let mut words: Vec<&str> = upper
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    if words.len() > 1 && words[0] == "THE" {
        words.remove(0);
    }
    while words.len() > 1 && words.last().is_some_and(|w| SUFFIXES.contains(w)) {
        words.pop();
    }
    words.join(" ")
}

struct Index<'a> {
    exact: HashMap<String, &'a Registrant>,
    prefix: HashMap<String, &'a Registrant>,
    tickers: HashMap<String, &'a Registrant>,
}

fn keep_best<'a>(map: &mut HashMap<String, &'a Registrant>, key: String, r: &'a Registrant) {
    let entry = map.entry(key).or_insert(r);
    if (r.rank, r.cik) < (entry.rank, entry.cik) {
        *entry = r;
    }
}

impl<'a> Index<'a> {
    fn new(list: &'a [Registrant]) -> Self {
        let mut idx = Index {
            exact: HashMap::new(),
            prefix: HashMap::new(),
            tickers: HashMap::new(),
        };
        for r in list {
            let name = normalize(&r.name);
            let words: Vec<&str> = name.split(' ').collect();
            for k in 1..=words.len().min(MAX_PREFIX_WORDS) {
                keep_best(&mut idx.prefix, words[..k].join(" "), r);
            }
            keep_best(&mut idx.exact, name, r);
            for t in &r.tickers {
                keep_best(&mut idx.tickers, t.to_uppercase(), r);
            }
        }
        idx
    }
}

struct Token<'t> {
    start: usize,
    end: usize,
    raw: &'t str,
}

fn tokenize(text: &str) -> Vec<Token<'_>> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices().chain([(text.len(), ' ')]) {
        match (c.is_whitespace(), start) {
            (false, None) => start = Some(i),
            (true, Some(s)) => {
                out.push(Token {
                    start: s,
                    end: i,
                    raw: &text[s..i],
                });
                start = None;
            }
            _ => {}
        }
    }
    out
}

fn is_suffix(tok: &Token) -> bool {
    let letters: String = tok
        .raw
        .to_uppercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect();
    SUFFIXES.contains(&letters.as_str())
}

fn breaks_after(text: &str, toks: &[Token], i: usize) -> bool {
    let Some(next) = toks.get(i + 1) else {
        return true;
    };
    let t = &toks[i];
    if text[t.end..next.start].matches('\n').count() >= 2 {
        return true;
    }
    if t.raw.ends_with([',', ';', ':']) {
        return !is_suffix(next);
    }
    t.raw.ends_with(')')
}

fn core_words(name: &str) -> usize {
    normalize(name)
        .split(' ')
        .filter(|w| !SUFFIXES.contains(w))
        .count()
}

fn all_caps_line(text: &str, at: usize) -> bool {
    let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
    let end = text[at..].find('\n').map_or(text.len(), |i| at + i);
    !text[start..end].chars().any(char::is_lowercase)
}

fn matches_at<'a>(
    text: &str,
    toks: &[Token],
    i: usize,
    idx: &Index<'a>,
) -> Option<(usize, &'a Registrant)> {
    let raw = toks[i].raw.trim_end_matches([',', ';', ':']);
    let wrapped = raw.starts_with('(') && raw.ends_with(')');
    let first = raw.trim_matches(|c: char| !c.is_alphanumeric() && c != '&');
    if !first.chars().next().is_some_and(char::is_uppercase) {
        return None;
    }
    let mut maxn = 1;
    while maxn < 4 && i + maxn < toks.len() && !breaks_after(text, toks, i + maxn - 1) {
        maxn += 1;
    }
    for n in (1..=maxn).rev() {
        let span = &text[toks[i].start..toks[i + n - 1].end];
        let norm = normalize(span);
        if span.to_lowercase().contains("s&p") || norm.split(' ').any(|w| BLOCKED.contains(&w)) {
            continue;
        }
        let single = !norm.contains(' ');
        if single && STOP_WORDS.contains(&norm.as_str()) {
            continue;
        }
        if let Some(r) = idx.exact.get(&norm) {
            return Some((n, r));
        }
        if n == 1 && first.chars().all(|c| c.is_ascii_uppercase()) {
            let len_ok = if wrapped {
                (1..=5).contains(&first.len())
            } else {
                (3..=5).contains(&first.len()) && !all_caps_line(text, toks[i].start)
            };
            if len_ok
                && !STOP_TICKERS.contains(&first)
                && let Some(r) = idx.tickers.get(first)
                && (wrapped || r.rank < TICKER_RANK_LIMIT)
            {
                return Some((1, r));
            }
        }
        if norm.len() >= 4
            && let Some(r) = idx.prefix.get(&norm)
            && (!single || (r.rank < PREFIX_RANK_LIMIT && core_words(&r.name) <= 2))
        {
            return Some((n, r));
        }
    }
    None
}

struct Hit<'a> {
    start: usize,
    end: usize,
    name: String,
    registrant: &'a Registrant,
}

fn hits_in<'a>(text: &str, issuer: u64, idx: &Index<'a>) -> Vec<Hit<'a>> {
    let toks = tokenize(text);
    let mut hits = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        let Some((n, r)) = matches_at(text, &toks, i, idx) else {
            i += 1;
            continue;
        };
        if r.cik != issuer {
            let (start, end) = (toks[i].start, toks[i + n - 1].end);
            hits.push(Hit {
                start,
                end,
                name: text[start..end]
                    .trim_end_matches([',', ';', ':'])
                    .to_string(),
                registrant: r,
            });
        }
        i += n;
    }
    hits
}

struct Run {
    start: usize,
    end: usize,
    peers: Vec<Peer>,
}

fn has_anchor(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    ANCHORS.iter().any(|a| lower.contains(a))
}

fn best_run(text: &str, from: usize, issuer: u64, idx: &Index) -> Option<Run> {
    let mut to = (from + WINDOW).min(text.len());
    while !text.is_char_boundary(to) {
        to -= 1;
    }
    let mut best: Option<Run> = None;
    let mut cur: Option<Run> = None;
    let close = |run: Option<Run>, best: &mut Option<Run>| {
        if let Some(c) = run
            && best.as_ref().is_none_or(|b| c.peers.len() > b.peers.len())
        {
            *best = Some(c);
        }
    };
    for h in hits_in(&text[from..to], issuer, idx) {
        let (start, end) = (from + h.start, from + h.end);
        if cur
            .as_ref()
            .is_some_and(|c| start - c.end > MAX_GAP || has_anchor(&text[c.end..start]))
        {
            close(cur.take(), &mut best);
        }
        let c = cur.get_or_insert(Run {
            start,
            end,
            peers: Vec::new(),
        });
        c.end = end;
        if !c.peers.iter().any(|p| p.registrant.cik == h.registrant.cik) {
            c.peers.push(Peer {
                name: h.name,
                registrant: h.registrant.clone(),
            });
        }
    }
    close(cur, &mut best);
    best
}

fn find_passage(
    text: &str,
    issuer: u64,
    registrants: &[Registrant],
) -> Option<(String, Vec<Peer>)> {
    let idx = Index::new(registrants);
    let lower = text.to_ascii_lowercase();
    let mut anchors: Vec<usize> = ANCHORS
        .iter()
        .flat_map(|a| lower.match_indices(a).map(|(i, _)| i))
        .collect();
    anchors.sort_unstable();
    let mut best: Option<Run> = None;
    for &a in &anchors {
        let Some(run) = best_run(text, a, issuer, &idx) else {
            continue;
        };
        let wins = best.as_ref().is_none_or(|b| {
            run.peers.len() > b.peers.len()
                || (run.peers.len() == b.peers.len() && run.start < b.start)
        });
        if wins {
            best = Some(run);
        }
    }
    let run = best.filter(|r| r.peers.len() >= MIN_PEERS)?;
    let anchor = anchors.iter().rev().find(|&&a| a <= run.start).copied()?;
    let line_start = text[..anchor].rfind('\n').map_or(0, |i| i + 1);
    let start = if anchor - line_start < 120 {
        line_start
    } else {
        anchor
    };
    Some((text[start..run.end].to_string(), run.peers))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reg(cik: u64, rank: usize, name: &str, tickers: &[&str]) -> Registrant {
        Registrant {
            cik,
            rank,
            name: name.into(),
            tickers: tickers.iter().map(|t| t.to_string()).collect(),
        }
    }

    fn list() -> Vec<Registrant> {
        vec![
            reg(789019, 1, "MICROSOFT CORP", &["MSFT"]),
            reg(320193, 2, "Apple Inc.", &["AAPL"]),
            reg(1045810, 3, "NVIDIA CORP", &["NVDA"]),
            reg(1652044, 4, "Alphabet Inc.", &["GOOGL", "GOOG"]),
            reg(1018724, 5, "AMAZON COM INC", &["AMZN"]),
            reg(1326801, 6, "Meta Platforms, Inc.", &["META"]),
            reg(1730168, 7, "Broadcom Inc.", &["AVGO"]),
            reg(1341439, 8, "ORACLE CORP", &["ORCL"]),
            reg(1108524, 9, "Salesforce, Inc.", &["CRM"]),
            reg(51143, 10, "INTERNATIONAL BUSINESS MACHINES CORP", &["IBM"]),
            reg(858877, 11, "CISCO SYSTEMS, INC.", &["CSCO"]),
            reg(50863, 12, "INTEL CORP", &["INTC"]),
            reg(804328, 13, "QUALCOMM INC/DE", &["QCOM"]),
            reg(796343, 14, "ADOBE INC.", &["ADBE"]),
            reg(1065280, 15, "NETFLIX INC", &["NFLX"]),
            reg(1403161, 16, "VISA INC.", &["V"]),
            reg(1141391, 17, "Mastercard Inc", &["MA"]),
            reg(732712, 18, "VERIZON COMMUNICATIONS INC", &["VZ"]),
            reg(732717, 19, "AT&T INC.", &["T"]),
            reg(1166691, 20, "COMCAST CORP", &["CMCSA"]),
            reg(1437107, 21, "Warner Bros. Discovery, Inc.", &["WBD"]),
            reg(1744489, 22, "Walt Disney Co", &["DIS"]),
            reg(1045000, 23, "NASDAQ, INC.", &["NDAQ"]),
            reg(1890000, 24, "Information Services Group Inc", &["III"]),
            reg(1900000, 25, "Compensation Technologies Inc", &["CTI"]),
            reg(1910000, 26, "Metal Corp", &["MTL"]),
            reg(1920000, 27, "Apple Hospitality REIT, Inc.", &["APLE"]),
            reg(1319161, 28, "Warner Music Group Corp.", &["WMG"]),
        ]
    }

    fn names(peers: &[Peer]) -> Vec<&str> {
        peers.iter().map(|p| p.name.as_str()).collect()
    }

    #[test]
    fn two_column_list_of_short_names() {
        let text = include_str!("fixtures/peers_msft.txt");
        let (passage, peers) = find_passage(text, 789019, &list()).unwrap();
        assert!(passage.starts_with("Fiscal Year 2026 Peer Group"));
        assert!(passage.ends_with("Qualcomm"));
        let mut got = names(&peers);
        got.sort();
        assert_eq!(
            got,
            [
                "Adobe",
                "Alphabet",
                "Amazon",
                "Apple",
                "Broadcom",
                "Cisco Systems",
                "IBM",
                "Intel",
                "Meta",
                "NVIDIA",
                "Oracle",
                "Qualcomm",
                "Salesforce"
            ]
        );
        let apple = peers.iter().find(|p| p.name == "Apple").unwrap();
        assert_eq!(apple.registrant.cik, 320193);
    }

    #[test]
    fn heading_after_prose_and_issuer_excluded() {
        let text = include_str!("fixtures/peers_aapl.txt");
        let (passage, peers) = find_passage(text, 320193, &list()).unwrap();
        assert!(passage.starts_with("2025 Primary Peer Group"));
        assert!(passage.ends_with("Salesforce"));
        let got = names(&peers);
        assert!(!got.contains(&"Apple"));
        for n in [
            "Alphabet",
            "Amazon",
            "AT&T",
            "Broadcom",
            "Cisco",
            "Comcast",
            "Mastercard",
            "Meta",
            "Microsoft",
            "Netflix",
            "NVIDIA",
            "Oracle",
            "Qualcomm",
            "Visa",
            "Verizon",
            "Intel",
            "Warner Bros. Discovery",
            "Salesforce",
        ] {
            assert!(got.contains(&n), "missing {n}: {got:?}");
        }
        assert!(!got.contains(&"Disney"));
    }

    #[test]
    fn full_names_with_tickers_skip_prose_mentions() {
        let text = include_str!("fixtures/peers_nvda.txt");
        let (passage, peers) = find_passage(text, 1045810, &list()).unwrap();
        assert!(passage.starts_with("Fiscal 2026 Peer Group"));
        let got = names(&peers);
        assert_eq!(got.len(), 14, "{got:?}");
        assert!(got.contains(&"Meta Platforms, Inc."));
        assert!(got.contains(&"International Business Machines Corporation"));
        assert!(got.contains(&"Cisco Systems, Inc."));
        assert!(!got.iter().any(|n| n.contains("NVIDIA")));
        assert!(!got.iter().any(|n| n.contains("Adobe")));
    }

    #[test]
    fn index_names_and_sentence_words_do_not_match() {
        let text = "Our peer group performance is compared with the S&P 500 Information \
                    Technology Index and the Nasdaq Composite. The Compensation Committee \
                    met in October. Metal and Apple Hospitality were discussed.";
        assert_eq!(find_passage(text, 1, &list()), None);
    }

    #[test]
    fn unlisted_long_name_does_not_fall_back_to_a_first_word() {
        let mut l = list();
        l.retain(|r| r.cik != 1437107);
        let idx = Index::new(&l);
        assert!(hits_in("Warner Bros. Discovery", 1, &idx).is_empty());
    }

    #[test]
    fn needs_three_matches() {
        let text = "Peer group:\n\nAdobe Intel\n";
        assert_eq!(find_passage(text, 1, &list()), None);
    }

    #[test]
    fn prefers_best_rank_among_prefix_matches() {
        let idx_list = list();
        let idx = Index::new(&idx_list);
        let hits = hits_in("Apple Alphabet Adobe", 1, &idx);
        assert_eq!(hits[0].registrant.cik, 320193);
        assert_eq!(hits.len(), 3);
    }

    #[tokio::test]
    #[ignore = "live network"]
    async fn live_peer_groups() {
        use crate::sources::edgar::SEC_INTERVAL;
        use crate::sources::http::{Pacer, test_http};
        use std::sync::Arc;

        let edgar = Edgar::new(test_http(), Arc::new(Pacer::new(SEC_INTERVAL)));
        for cik in [789019u64, 320193, 1045810] {
            let g = peer_group(&edgar, cik).await.unwrap().unwrap();
            println!("{cik} {} {}", g.filing.form, g.filing.filed);
            println!("{}", g.passage.chars().take(600).collect::<String>());
            for p in &g.peers {
                println!(
                    "  {:?} -> {} ({})",
                    p.name, p.registrant.name, p.registrant.cik
                );
            }
            assert!(g.peers.iter().all(|p| p.registrant.cik != cik));
            if cik == 789019 {
                let mut got: Vec<u64> = g.peers.iter().map(|p| p.registrant.cik).collect();
                got.sort();
                let mut want = vec![
                    796343, 1652044, 1018724, 320193, 1730168, 858877, 51143, 50863, 1326801,
                    1045810, 1341439, 804328, 1108524,
                ];
                want.sort();
                assert_eq!(got, want);
            } else {
                assert!(g.peers.len() >= 5);
            }
        }
    }
}
