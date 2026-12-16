//! Annual report (10-K) text and its sections. Pure functions; fetching lives in `edgar`.

use std::ops::Range;

const TEXT_WIDTH: usize = 1_000_000;

/// Byte ranges into the text returned by `html_to_text`. None when a section was not found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sections {
    /// Item 1, Business.
    pub business: Option<Range<usize>>,
    /// "Information about our Executive Officers" / "Executive Officers of the Registrant".
    pub executive_officers: Option<Range<usize>>,
    /// Item 1A, Risk Factors.
    pub risk_factors: Option<Range<usize>>,
}

/// Readable plain text: paragraphs separated by blank lines, whitespace collapsed within lines.
pub fn html_to_text(html: &str) -> String {
    let html = strip_ix_header(html);
    let raw = html2text::config::with_decorator(html2text::render::TrivialDecorator::new())
        .no_table_borders()
        .string_from_read(html.as_bytes(), TEXT_WIDTH)
        .unwrap_or_default();
    let mut out = String::with_capacity(raw.len());
    let mut blank = false;
    for line in raw.lines() {
        let line = collapse_spaces(line);
        if line.is_empty() {
            blank = true;
            continue;
        }
        if blank && !out.is_empty() {
            out.push('\n');
        }
        blank = false;
        out.push_str(&line);
        out.push('\n');
    }
    out
}

fn strip_ix_header(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut at = 0;
    while let Some(i) = lower[at..].find("<ix:header") {
        let start = at + i;
        let Some(j) = lower[start..].find("</ix:header>") else {
            break;
        };
        out.push_str(&html[at..start]);
        at = start + j + "</ix:header>".len();
    }
    out.push_str(&html[at..]);
    out
}

fn is_space(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{200b}' | '\u{feff}')
}

fn collapse_spaces(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    for word in line.split(is_space).filter(|w| !w.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

struct Line<'a> {
    start: usize,
    text: &'a str,
}

fn lines(text: &str) -> Vec<Line<'_>> {
    let mut at = 0;
    text.split_inclusive('\n')
        .map(|raw| {
            let start = at;
            at += raw.len();
            Line {
                start,
                text: raw.trim(),
            }
        })
        .collect()
}

/// "Item 1A. Risk Factors" -> ("1a", "Risk Factors"). Heading-like lines only.
fn item_heading(line: &str) -> Option<(String, &str)> {
    if line.len() > 120 {
        return None;
    }
    let head = line.get(..4)?;
    if !head.eq_ignore_ascii_case("item") {
        return None;
    }
    let rest = line[4..].trim_start();
    let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    if digits == 0 || digits > 2 {
        return None;
    }
    let mut id = rest[..digits].to_string();
    let mut rest = &rest[digits..];
    if let Some(c) = rest.chars().next()
        && c.is_ascii_alphabetic()
        && !rest[1..].starts_with(|n: char| n.is_alphanumeric())
    {
        id.push(c.to_ascii_lowercase());
        rest = &rest[1..];
    }
    if rest.starts_with(|c: char| c.is_alphanumeric()) {
        return None;
    }
    let title = rest
        .trim_start_matches(|c: char| {
            is_space(c) || matches!(c, '.' | ':' | '-' | '\u{2013}' | '\u{2014}' | '|')
        })
        .trim();
    Some((id, title))
}

fn starts_with_ci(s: &str, prefix: &str) -> bool {
    s.get(..prefix.len())
        .is_some_and(|h| h.eq_ignore_ascii_case(prefix))
}

/// Item heading with the title either on the line or on the next non-blank one.
fn titled_item(ls: &[Line], i: usize, id: &str, title: &str) -> bool {
    let Some((got, rest)) = item_heading(ls[i].text) else {
        return false;
    };
    if got != id {
        return false;
    }
    if rest.is_empty() {
        return ls[i + 1..]
            .iter()
            .find(|l| !l.text.is_empty())
            .is_some_and(|l| starts_with_ci(l.text, title) && l.text.len() < 80);
    }
    starts_with_ci(rest, title)
}

fn item_id_at(ls: &[Line], i: usize) -> Option<String> {
    item_heading(ls[i].text).map(|(id, _)| id)
}

/// Longest range from a start heading to its first end heading, skipping starts
/// that are followed by another start before any end (TOC rows, cross references).
fn longest_range(ls: &[Line], id: &str, title: &str, ends: &[&str]) -> Option<Range<usize>> {
    let starts: Vec<usize> = (0..ls.len())
        .filter(|&i| titled_item(ls, i, id, title))
        .collect();
    let mut best: Option<Range<usize>> = None;
    for (n, &s) in starts.iter().enumerate() {
        let Some(e) = (s + 1..ls.len())
            .find(|&j| item_id_at(ls, j).is_some_and(|x| ends.contains(&x.as_str())))
        else {
            continue;
        };
        if starts.get(n + 1).is_some_and(|&next| next < e) {
            continue;
        }
        let range = ls[s].start..ls[e].start;
        if best.as_ref().is_none_or(|b| range.len() > b.len()) {
            best = Some(range);
        }
    }
    best
}

const EXEC_CAP: usize = 15_000;
const SMALL_WORDS: [&str; 14] = [
    "of", "and", "the", "for", "in", "to", "a", "our", "on", "at", "by", "or", "with", "about",
];

fn is_exec_heading(line: &str) -> bool {
    if line.len() > 80 {
        return false;
    }
    let title = item_heading(line).map_or(line, |(_, t)| t);
    let t = title.trim_end_matches([':', '.']).to_lowercase();
    [
        "information about our executive officers",
        "information about executive officers",
        "executive officers of the registrant",
        "executive officers of the company",
        "executive officers of our company",
        "our executive officers",
        "executive officers",
    ]
    .iter()
    .any(|p| t == *p || (t.starts_with(p) && t.len() < p.len() + 25 && !t.ends_with('.')))
        && !t.chars().any(|c| c.is_ascii_digit())
}

fn is_part_ii(line: &str) -> bool {
    starts_with_ci(line, "part ii")
        && line.len() <= 40
        && !line[7..].starts_with(|c: char| c.is_alphanumeric())
}

fn is_heading_like(line: &str) -> bool {
    if line.is_empty() || line.len() > 60 || starts_with_ci(line, "name") {
        return false;
    }
    if line.ends_with(['.', ',', ';', ':']) || line.chars().any(|c| c.is_ascii_digit()) {
        return false;
    }
    if line.eq_ignore_ascii_case("table of contents") {
        return false;
    }
    if !line.starts_with(|c: char| c.is_uppercase()) {
        return false;
    }
    line.split(' ').all(|w| {
        let lw = w.to_lowercase();
        SMALL_WORDS.contains(&lw.as_str())
            || w.starts_with(|c: char| !c.is_alphabetic() || c.is_uppercase())
    })
}

fn executive_officers(text: &str, ls: &[Line], from: usize) -> Option<Range<usize>> {
    let stop = (from..ls.len())
        .find(|&i| is_part_ii(ls[i].text))
        .unwrap_or(ls.len());
    for h in from..stop {
        if !is_exec_heading(ls[h].text) {
            continue;
        }
        let end = (h + 1..ls.len())
            .find(|&j| {
                let t = ls[j].text;
                is_heading_like(t) || is_part_ii(t) || item_heading(t).is_some()
            })
            .map_or(text.len(), |j| ls[j].start);
        let start = ls[h].start;
        let end = text[start..]
            .char_indices()
            .nth(EXEC_CAP)
            .map_or(end, |(i, _)| end.min(start + i));
        if text[start..end].trim().len() >= 100 {
            return Some(start..end);
        }
    }
    None
}

pub fn sections(text: &str) -> Sections {
    let ls = lines(text);
    let business = longest_range(&ls, "1", "business", &["1a", "1b", "1c", "2"]);
    let risk_factors = longest_range(&ls, "1a", "risk factors", &["1b", "1c", "2"]);
    let from = business
        .as_ref()
        .and_then(|b| ls.iter().position(|l| l.start == b.start))
        .unwrap_or(0);
    Sections {
        executive_officers: executive_officers(text, &ls, from),
        business,
        risk_factors,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MSFT: &str = include_str!("fixtures/ten_k_msft.html");
    const NVDA: &str = include_str!("fixtures/ten_k_nvda.html");
    const PLAIN: &str = include_str!("fixtures/ten_k_plain.html");

    fn cut<'a>(t: &'a str, r: &Option<Range<usize>>) -> &'a str {
        &t[r.clone().expect("section found")]
    }

    #[test]
    fn text_is_clean_and_deterministic() {
        let t = html_to_text(MSFT);
        assert_eq!(t, html_to_text(MSFT));
        assert!(!t.contains("HIDDENCONTEXT"));
        assert!(!t.contains("0000789019"));
        assert!(!t.contains("ix:") && !t.contains('<') && !t.contains("  "));
        assert!(!t.contains("\n\n\n") && !t.contains('\u{a0}'));
        assert!(t.contains("FORM 10-K"));
        assert!(t.lines().all(|l| l == l.trim()));
        assert!(!t.contains('[') && !t.contains("**"));
    }

    #[test]
    fn microsoft_like_picks_real_sections_over_toc() {
        let t = html_to_text(MSFT);
        let s = sections(&t);
        let biz = cut(&t, &s.business);
        assert!(biz.starts_with("ITEM 1. BUSINESS"));
        assert!(biz.len() > 5_000 && biz.contains("Business paragraph 40"));
        assert!(!biz.contains("Risk paragraph"));
        let risk = cut(&t, &s.risk_factors);
        assert!(risk.starts_with("ITEM 1A. RISK FACTORS"));
        assert!(risk.contains("Risk paragraph 60") && !risk.contains("UNRESOLVED"));
        let exec = cut(&t, &s.executive_officers);
        assert!(exec.starts_with("INFORMATION ABOUT OUR EXECUTIVE OFFICERS"));
        assert!(exec.contains("Satya Nadella") && exec.contains("Ms. Hood"));
        assert!(!exec.contains("RISK FACTORS"));
    }

    #[test]
    fn nvidia_like_handles_split_heading_and_page_break() {
        let t = html_to_text(NVDA);
        let s = sections(&t);
        let biz = cut(&t, &s.business);
        assert!(biz.starts_with("Item 1 .") && biz.contains("Business") && biz.len() > 5_000);
        assert!(biz.contains("Jen-Hsun Huang"));
        let risk = cut(&t, &s.risk_factors);
        assert!(risk.starts_with("ITEM 1A. RISK FACTORS"));
        assert!(risk.contains("Risk paragraph 60") && !risk.contains("Santa Clara"));
        let exec = cut(&t, &s.executive_officers);
        assert!(exec.contains("Jen-Hsun Huang") && exec.contains("Colette M. Kress joined"));
        assert!(!exec.contains("Available Information"));
    }

    #[test]
    fn missing_executive_officers_is_none() {
        let t = html_to_text(PLAIN);
        let s = sections(&t);
        assert!(cut(&t, &s.business).starts_with("Item 1. Business"));
        assert!(cut(&t, &s.risk_factors).starts_with("Item 1A."));
        assert_eq!(s.executive_officers, None);
    }

    #[test]
    fn toc_only_yields_nothing() {
        let t = "Item 1. Business 3\nItem 1A. Risk Factors 14\nItem 1B. Unresolved Staff Comments 29\nItem 2. Properties 31\n";
        let s = sections(t);
        assert!(s.business.as_ref().is_none_or(|r| r.len() < 40));
        assert_eq!(sections("no headings at all"), Sections::default());
    }

    #[test]
    fn item_headings_tolerate_variants() {
        assert_eq!(item_heading("ITEM 1."), Some(("1".into(), "")));
        assert_eq!(
            item_heading("Item 1 . Business"),
            Some(("1".into(), "Business"))
        );
        assert_eq!(
            item_heading("Item 1A Risk Factors"),
            Some(("1a".into(), "Risk Factors"))
        );
        assert_eq!(
            item_heading("Item 1C Cybersecurity"),
            Some(("1c".into(), "Cybersecurity"))
        );
        assert_eq!(item_heading("Items 1 and 2"), None);
        assert_eq!(item_heading("Item 1Apple"), None);
    }

    #[test]
    fn utf8_safe_with_multibyte_text() {
        let body = "é".repeat(8_000);
        let t = format!("Item 1. Business\n{body}\nItem 1A. Risk Factors\n{body}\nItem 1B. X\n");
        let s = sections(&t);
        let b = s.business.unwrap();
        assert!(t.is_char_boundary(b.start) && t.is_char_boundary(b.end));
    }

    #[tokio::test]
    #[ignore = "live network"]
    async fn live_latest_annual_reports() {
        use crate::sources::edgar::{Edgar, SEC_INTERVAL};
        use crate::sources::http::{Pacer, test_http};
        use std::sync::Arc;

        let edgar = Edgar::new(test_http(), Arc::new(Pacer::new(SEC_INTERVAL)));
        for (cik, ceo) in [
            (789019, "Satya Nadella"),
            (320193, "Tim Cook"),
            (1045810, "Jensen Huang"),
        ] {
            let report = edgar.latest_annual_report(cik).await.unwrap().unwrap();
            let text = html_to_text(&edgar.document(&report.url).await.unwrap());
            let s = sections(&text);
            for (k, r) in [
                ("business", &s.business),
                ("executive_officers", &s.executive_officers),
                ("risk_factors", &s.risk_factors),
            ] {
                match r {
                    Some(r) => println!(
                        "{cik} {k} {} {:?}",
                        r.len(),
                        &text[r.start..][..80.min(r.len())]
                    ),
                    None => println!("{cik} {k} NONE"),
                }
            }
            let biz = cut(&text, &s.business);
            let risk = cut(&text, &s.risk_factors);
            assert!((20_000..400_000).contains(&biz.chars().count()), "{cik}");
            assert!((20_000..400_000).contains(&risk.chars().count()), "{cik}");
            assert!(biz[..200.min(biz.len())].to_lowercase().contains("item 1"));
            match &s.executive_officers {
                Some(r) => {
                    assert!(text[r.clone()].chars().count() < 15_000);
                    let name = ceo.split(' ').next_back().unwrap();
                    println!("{cik} ceo {ceo}: {}", text[r.clone()].contains(name));
                    assert!(text[r.clone()].contains(name), "{cik}");
                }
                None => println!("{cik} no executive officers section"),
            }
        }
    }
}
