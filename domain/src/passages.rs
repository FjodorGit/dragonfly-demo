//! Which parts of a document a model reads. Chosen by document type, because names are
//! the right signal only where the company is a third party:
//!
//! - posts: whole; they are short and informal ("microsoft"), so names are no test
//! - articles: whole, up to a cap; past it, the paragraphs that name something
//! - other companies' filings: paragraphs that name the company or its entities
//! - the company's own filings: sections, with the financial statements and their notes, since they say "we", not the company's name
//! - ownership forms (3, 4, 5): none, they are structured and read by code
//!
//! A document outside the company's own filings that names nothing is off topic.

use std::ops::Range;

use serde::Serialize;

/// Past this, a whole document is cut to its named paragraphs, and those are capped too.
pub const MAX_CHARS: usize = 30_000;
/// Paragraphs kept on each side of one that names something.
const CONTEXT: usize = 1;
/// Opening paragraphs always kept: the lede says what the piece is about.
const LEDE: usize = 2;
const MAX_HEADING_CHARS: usize = 150;
const STRUCTURED_FORMS: &[&str] = &["3", "4", "5"];
/// Forms EDGAR lists under a company that someone else wrote about it: insiders, large holders,
/// shareholders with a proposal, bidders, and the SEC's own letters. Without any "/A".
pub const OTHERS_FORMS: &[&str] = &[
    "3",
    "4",
    "5",
    "144",
    "PX14A6G",
    "PX14A6N",
    "SC 13D",
    "SC 13G",
    "SCHEDULE 13D",
    "SCHEDULE 13G",
    "DFAN14A",
    "DEFN14A",
    "PREN14A",
    "SC TO-T",
    "UPLOAD",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Doc<'a> {
    Article,
    Post,
    /// `filer` is who filed it; its own names say nothing about the company we follow.
    Filing {
        form: &'a str,
        own: bool,
        filer: Option<&'a str>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    Whole,
    Named,
    Sections,
    /// Read by code, not a model.
    Structured,
    /// Names neither the company nor any of its entities.
    NoMention,
}

impl Method {
    pub fn as_str(self) -> &'static str {
        match self {
            Method::Whole => "whole",
            Method::Named => "named",
            Method::Sections => "sections",
            Method::Structured => "structured",
            Method::NoMention => "no_mention",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Selection {
    pub method: Method,
    /// Byte ranges into the document text, in order and not overlapping.
    pub spans: Vec<Range<usize>>,
}

impl Selection {
    pub fn chars(&self, text: &str) -> usize {
        self.spans
            .iter()
            .map(|s| text[s.clone()].chars().count())
            .sum()
    }

    /// The selected text, with a marker where something was left out.
    pub fn render(&self, text: &str) -> String {
        let mut out = String::new();
        let mut last = 0;
        for s in &self.spans {
            if s.start > last {
                out.push_str("[…]\n");
            }
            out.push_str(&text[s.clone()]);
            if !out.ends_with('\n') {
                out.push('\n');
            }
            last = s.end;
        }
        if last < text.len() && !self.spans.is_empty() {
            out.push_str("[…]\n");
        }
        out
    }
}

pub fn select(doc: Doc<'_>, text: &str, names: &[&str]) -> Selection {
    let long = || text.len() > MAX_CHARS && text.chars().count() > MAX_CHARS;
    match doc {
        Doc::Filing { form, .. } if STRUCTURED_FORMS.contains(&base_form(form)) => Selection {
            method: Method::Structured,
            spans: Vec::new(),
        },
        Doc::Filing {
            form, own: true, ..
        } => match sections(text, base_form(form)) {
            Some(spans) => Selection {
                method: Method::Sections,
                spans,
            },
            None if long() => named(text, names).unwrap_or_else(|| whole(text)),
            None => whole(text),
        },
        Doc::Filing {
            own: false, filer, ..
        } => named_excluding(text, names, filer).unwrap_or_else(no_mention),
        Doc::Post => whole(text),
        Doc::Article if long() => named(text, names).unwrap_or_else(no_mention),
        Doc::Article if mentions(text, names) => whole(text),
        Doc::Article => no_mention(),
    }
}

fn whole(text: &str) -> Selection {
    Selection {
        method: Method::Whole,
        spans: std::iter::once(0..text.len()).collect(),
    }
}

fn no_mention() -> Selection {
    Selection {
        method: Method::NoMention,
        spans: Vec::new(),
    }
}

fn base_form(form: &str) -> &str {
    form.trim().trim_end_matches("/A")
}

/// Non-empty lines with their byte ranges; texts here hold one paragraph per line.
fn paragraphs(text: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        let end = start + line.len();
        if !line.trim().is_empty() {
            out.push(start..end);
        }
        start = end;
    }
    out
}

/// A name as written or in capitals, not inside a longer word.
pub fn names_in(paragraph: &str, name: &str) -> bool {
    let upper = name.to_uppercase();
    [name, upper.as_str()].iter().any(|n| {
        paragraph.match_indices(n).any(|(i, m)| {
            let before = paragraph[..i].chars().next_back();
            let after = paragraph[i + m.len()..].chars().next();
            !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
        })
    })
}

/// Like `named`, without the names of whoever filed the document.
fn named_excluding(text: &str, names: &[&str], filer: Option<&str>) -> Option<Selection> {
    let filer = filer.unwrap_or_default().to_lowercase();
    let names: Vec<&str> = names
        .iter()
        .copied()
        .filter(|n| filer.is_empty() || !filer.contains(&n.to_lowercase()))
        .collect();
    named(text, &names)
}

fn mentions(text: &str, names: &[&str]) -> bool {
    names
        .iter()
        .any(|n| n.chars().any(char::is_uppercase) && names_in(text, n))
}

/// Paragraphs naming something, with their neighbours and the lede, capped at MAX_CHARS.
fn named(text: &str, names: &[&str]) -> Option<Selection> {
    let paras = paragraphs(text);
    let hits: Vec<usize> = paras
        .iter()
        .enumerate()
        .filter(|(_, p)| mentions(&text[(*p).clone()], names))
        .map(|(i, _)| i)
        .collect();
    if hits.is_empty() {
        return None;
    }
    let mut keep = vec![false; paras.len()];
    for k in keep.iter_mut().take(LEDE) {
        *k = true;
    }
    for &h in &hits {
        for k in keep
            .iter_mut()
            .take((h + CONTEXT + 1).min(paras.len()))
            .skip(h.saturating_sub(CONTEXT))
        {
            *k = true;
        }
    }
    let mut spans: Vec<Range<usize>> = Vec::new();
    let mut left = MAX_CHARS;
    for (i, p) in paras.into_iter().enumerate() {
        if !keep[i] {
            continue;
        }
        let last = spans.last_mut().filter(|_| i > 0 && keep[i - 1]);
        let start = last.as_ref().map_or(p.start, |s| s.end);
        let slice = &text[start..p.end];
        let end = slice
            .char_indices()
            .nth(left)
            .map_or(p.end, |(n, _)| start + n);
        match last {
            Some(s) => s.end = end,
            None => spans.push(start..end),
        }
        left -= text[start..end].chars().count();
        if left == 0 {
            break;
        }
    }
    Some(Selection {
        method: Method::Named,
        spans,
    })
}

/// "Item 7. Management's Discussion" -> ("7", "Management's Discussion"); "Item 2.02 Results"
/// -> ("2.02", "Results"). A heading needs a title, so bare page headers ("Item 1") are not one.
pub fn item_heading(line: &str) -> Option<(String, &str)> {
    let (id, title) = item_prefix(line)?;
    (title.chars().filter(|c| c.is_alphabetic()).count() >= 3).then_some((id, title))
}

/// Annual reports can put the title on the following line.
pub fn item_prefix(line: &str) -> Option<(String, &str)> {
    let line = line.trim();
    if !line.get(..4)?.eq_ignore_ascii_case("item") || line.chars().count() > MAX_HEADING_CHARS {
        return None;
    }
    let rest = line[4..].trim_start();
    let digits = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    if digits == 0 || digits > 2 {
        return None;
    }
    let mut id = rest[..digits].to_string();
    let mut rest = &rest[digits..];
    let sub = rest.strip_prefix('.').filter(|r| {
        r.get(..2)
            .is_some_and(|s| s.bytes().all(|b| b.is_ascii_digit()))
    });
    if let Some(r) = sub {
        id.push('.');
        id.push_str(&r[..2]);
        rest = &r[2..];
    } else if let Some(c) = rest.chars().next()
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
            c.is_whitespace() || matches!(c, '.' | ':' | '-' | '–' | '—' | '|')
        })
        .trim();
    Some((id, title))
}

/// The sections that carry news in each periodic form, by item id.
fn wanted(form: &str) -> Option<Wanted> {
    match form {
        "10-K" => Some(Wanted::Items(&["1a", "7", "8"])),
        "10-Q" => Some(Wanted::Items(&["1", "1a", "2"])),
        "8-K" | "6-K" => Some(Wanted::AllBut(&["9.01"])),
        _ => None,
    }
}

enum Wanted {
    Items(&'static [&'static str]),
    AllBut(&'static [&'static str]),
}

/// For each wanted item, the longest run from its heading to the next heading: tables of
/// contents list every item on consecutive lines, so their runs are short.
fn sections(text: &str, form: &str) -> Option<Vec<Range<usize>>> {
    let wanted = wanted(form)?;
    let headings: Vec<(usize, String)> = paragraphs(text)
        .into_iter()
        .filter_map(|p| item_heading(&text[p.clone()]).map(|(id, _)| (p.start, id)))
        .collect();
    let mut best: Vec<(String, Range<usize>)> = Vec::new();
    for (n, (start, id)) in headings.iter().enumerate() {
        let take = match wanted {
            Wanted::Items(ids) => ids.contains(&id.as_str()),
            Wanted::AllBut(ids) => !ids.contains(&id.as_str()),
        };
        if !take {
            continue;
        }
        let end = headings.get(n + 1).map_or(text.len(), |(s, _)| *s);
        let range = *start..end;
        match best.iter_mut().find(|(i, _)| i == id) {
            Some((_, r)) if range.len() > r.len() => *r = range,
            Some(_) => {}
            None => best.push((id.clone(), range)),
        }
    }
    let mut spans: Vec<Range<usize>> = best.into_iter().map(|(_, r)| r).collect();
    spans.sort_by_key(|r| r.start);
    let mut merged: Vec<Range<usize>> = Vec::new();
    for r in spans {
        match merged.last_mut() {
            Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
            _ => merged.push(r),
        }
    }
    (!merged.is_empty()).then_some(merged)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMES: &[&str] = &["Microsoft", "Azure", "Satya Nadella"];

    fn para(s: &str) -> String {
        format!("{s} {}\n", "filler words ".repeat(20))
    }

    #[test]
    fn names_need_word_boundaries_and_case() {
        assert!(names_in("Microsoft said", "Microsoft"));
        assert!(names_in("MICROSOFT CORPORATION", "Microsoft"));
        assert!(names_in("(Azure)", "Azure"));
        assert!(!names_in("Microsofts", "Microsoft"));
        assert!(!names_in("an azure sky", "Azure"));
        let text = para("We sell software.");
        assert_eq!(
            select(Doc::Article, &text, &["software"]).method,
            Method::NoMention
        );
    }

    #[test]
    fn short_articles_are_whole_and_unnamed_ones_off_topic() {
        let text = para("Microsoft cut prices.") + &para("Analysts reacted.");
        assert_eq!(
            select(Doc::Article, &text, NAMES),
            Selection {
                method: Method::Whole,
                spans: std::iter::once(0..text.len()).collect()
            }
        );
        assert_eq!(
            select(Doc::Article, "A sketch #art", NAMES).method,
            Method::NoMention
        );
        assert_eq!(
            select(Doc::Post, "our microsoft patches", NAMES).method,
            Method::Whole
        );
    }

    #[test]
    fn long_articles_keep_lede_and_named_paragraphs_with_neighbours() {
        let mut text = para("Lede one.") + &para("Lede two.");
        for i in 0..200 {
            text += &para(&format!("Unrelated paragraph {i}."));
        }
        text += &para("Before.");
        text += &para("Satya Nadella spoke.");
        text += &para("After.");
        text += &para("Far after.");
        let s = select(Doc::Article, &text, NAMES);
        assert_eq!(s.method, Method::Named);
        let kept = s.render(&text);
        assert!(kept.starts_with("Lede one."));
        assert!(
            kept.contains("Before.")
                && kept.contains("Satya Nadella spoke.")
                && kept.contains("After.")
        );
        assert!(!kept.contains("Unrelated paragraph 100") && !kept.contains("Far after."));
        assert_eq!(kept.matches("[…]").count(), 2);
    }

    #[test]
    fn other_filings_by_name_own_filings_by_section_forms_by_code() {
        let text: String = [
            "Cover.",
            "Intro.",
            "Gap one.",
            "Gap two.",
            "Before.",
            "We hold Microsoft shares.",
            "After.",
            "Tail.",
        ]
        .iter()
        .map(|p| para(p))
        .collect();
        let s = select(
            Doc::Filing {
                form: "424B4",
                own: false,
                filer: None,
            },
            &text,
            NAMES,
        );
        assert_eq!(s.method, Method::Named);
        let kept = s.render(&text);
        assert!(kept.contains("Cover.") && kept.contains("Before.") && kept.contains("After."));
        assert!(!kept.contains("Gap one.") && !kept.contains("Tail."));
        assert_eq!(
            select(
                Doc::Filing {
                    form: "4",
                    own: true,
                    filer: None,
                },
                &text,
                NAMES
            )
            .method,
            Method::Structured
        );
        assert_eq!(
            select(
                Doc::Filing {
                    form: "4/A",
                    own: false,
                    filer: None,
                },
                &text,
                NAMES
            )
            .method,
            Method::Structured
        );
    }

    #[test]
    fn the_filer_naming_itself_does_not_count() {
        let text: String = [
            "Cover.",
            "Intro.",
            "Anthropic grew revenue.",
            "Gap.",
            "Gap again.",
            "Anthropic runs on Azure.",
            "Tail one.",
            "Tail two.",
        ]
        .iter()
        .map(|p| para(p))
        .collect();
        let names = ["Microsoft", "Azure", "Anthropic"];
        let doc = Doc::Filing {
            form: "424B4",
            own: false,
            filer: Some("Anthropic, PBC"),
        };
        let kept = select(doc, &text, &names).render(&text);
        assert!(
            kept.contains("Anthropic runs on Azure.") && !kept.contains("Anthropic grew revenue.")
        );
        let doc = Doc::Filing {
            form: "424B4",
            own: false,
            filer: Some("Alphabet Inc."),
        };
        assert!(
            select(doc, &text, &names)
                .render(&text)
                .contains("Anthropic grew revenue.")
        );
    }

    #[test]
    fn eight_k_keeps_items_but_not_the_cover_or_exhibits() {
        let text = "FORM 8-K\nCover page boilerplate\nItem 5.07. Submission of Matters to a Vote of Security Holders\n\
                    The shareholders voted.\nItem 9.01. Financial Statements and Exhibits\nExhibit list\nSIGNATURE\n";
        let s = select(
            Doc::Filing {
                form: "8-K",
                own: true,
                filer: None,
            },
            text,
            NAMES,
        );
        assert_eq!(s.method, Method::Sections);
        let kept = s.render(text);
        assert!(kept.contains("The shareholders voted."));
        assert!(!kept.contains("Cover page") && !kept.contains("Exhibit list"));
    }

    #[test]
    fn ten_k_takes_the_real_sections_not_the_contents() {
        let mut text = String::from(
            "Item 1A. Risk Factors 14\nItem 1B. Unresolved Staff Comments 29\nItem 7. Management's Discussion and Analysis 34\nItem 7A. Market Risk 49\n",
        );
        text += "ITEM 1A. RISK FACTORS\n";
        text += &para("Competition is intense.").repeat(5);
        text += "Item 1\n";
        text += &para("More risk.");
        text += "ITEM 1B. UNRESOLVED STAFF COMMENTS\nNone.\n";
        text += "ITEM 7. MANAGEMENT'S DISCUSSION AND ANALYSIS\n";
        text += &para("Revenue increased 16%.").repeat(5);
        text += "ITEM 7A. QUANTITATIVE AND QUALITATIVE DISCLOSURES\nRates.\n";
        let s = select(
            Doc::Filing {
                form: "10-K",
                own: true,
                filer: None,
            },
            &text,
            NAMES,
        );
        assert_eq!(s.method, Method::Sections);
        let kept = s.render(&text);
        assert!(kept.contains("Competition is intense.") && kept.contains("More risk."));
        assert!(kept.contains("Revenue increased 16%."));
        assert!(
            !kept.contains("Unresolved")
                && !kept.contains("Rates.")
                && !kept.contains("Risk Factors 14")
        );
    }

    #[test]
    fn notes_to_the_financial_statements_are_read() {
        let text = String::from("PART I\nITEM 1. FINANCIAL STATEMENTS\n")
            + &para("NOTE 4. Revenue from OpenAI was $10.0 billion.").repeat(3)
            + "Item 1\n"
            + &para("NOTE 12. Leases not yet commenced.")
            + "ITEM 2. MANAGEMENT'S DISCUSSION\n"
            + &para("Revenue increased.")
            + "ITEM 3. MARKET RISK\nRates.\nPART II\nITEM 1. LEGAL PROCEEDINGS\nSee Note 13.\n";
        let doc = |form| Doc::Filing {
            form,
            own: true,
            filer: None,
        };
        let kept = select(doc("10-Q"), &text, NAMES).render(&text);
        assert!(kept.contains("Revenue from OpenAI") && kept.contains("Leases not yet commenced"));
        assert!(kept.contains("Revenue increased.") && !kept.contains("Rates."));

        let text = String::from("ITEM 8. FINANCIAL STATEMENTS AND SUPPLEMENTARY DATA\n")
            + &para("NOTE 1. Policies.")
            + "ITEM 9. CHANGES IN ACCOUNTANTS\nNone.\n";
        let kept = select(doc("10-K"), &text, NAMES).render(&text);
        assert!(kept.contains("Policies.") && !kept.contains("None."));
    }

    #[test]
    fn multibyte_passages_count_characters_and_never_cut_a_codepoint() {
        let mut text = format!("Azure {}", "ü".repeat(MAX_CHARS - 6));
        assert_eq!(select(Doc::Article, &text, NAMES).method, Method::Whole);
        text.push('€');
        let selected = select(Doc::Article, &text, NAMES);
        assert_eq!(selected.chars(&text), MAX_CHARS);
        assert!(selected.render(&text).starts_with("Azure "));
    }

    #[test]
    fn item_headings() {
        assert_eq!(
            item_heading("Item 7.—Discussion"),
            Some(("7".into(), "Discussion"))
        );
        assert_eq!(
            item_heading("Item 2.02 Results of Operations"),
            Some(("2.02".into(), "Results of Operations"))
        );
        assert_eq!(
            item_heading("ITEM 1A. RISK FACTORS"),
            Some(("1a".into(), "RISK FACTORS"))
        );
        assert_eq!(item_heading("Item 1"), None);
        assert_eq!(item_heading("Items 1 and 2"), None);
        assert_eq!(item_heading("Item 1Apple"), None);
    }
}
