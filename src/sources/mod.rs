//! Fetch and parse external data without judging trust.

pub mod bluesky;
pub mod edgar;
pub mod edgar_fts;
pub mod entry;
pub mod feed;
pub mod gdelt;
pub mod google_news;
pub mod google_resolve;
pub mod hacker_news;
pub mod http;
pub mod insiders;
pub mod peers;
pub mod ten_k;
pub mod web;
pub mod wikidata;

/// Collapse spaces within lines and keep at most one blank line between paragraphs.
fn tidy(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut blank = false;
    for line in text.lines() {
        let mut words = line
            .split(|c: char| c.is_whitespace() || matches!(c, '\u{200b}' | '\u{feff}'))
            .filter(|s| !s.is_empty());
        let Some(first) = words.next() else {
            blank = true;
            continue;
        };
        if blank && !out.is_empty() {
            out.push('\n');
        }
        blank = false;
        out.push_str(first);
        for word in words {
            out.push(' ');
            out.push_str(word);
        }
        out.push('\n');
    }
    out
}
