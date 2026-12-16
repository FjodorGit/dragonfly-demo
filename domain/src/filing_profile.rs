//! Entities a model extracted from an annual report, checked against the report's text.
//! An entity is accepted only if its quote occurs in the text and names it.

use serde::{Deserialize, Serialize};

use crate::entity::Relation;
use crate::selection::clean_text;

pub const MIN_QUOTE_CHARS: usize = 10;
pub const MAX_QUOTE_CHARS: usize = 400;
pub const MAX_PER_RELATION: usize = 40;

/// The model's answer, exactly as the output schema allows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawProfile {
    pub segments: Vec<RawItem>,
    pub products: Vec<RawItem>,
    pub competitors: Vec<RawItem>,
    pub partners: Vec<RawItem>,
    pub executives: Vec<RawItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawItem {
    pub name: String,
    /// Title for executives, segment for products, market for competitors; empty if none.
    pub detail: String,
    /// Verbatim from the report.
    pub quote: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FilingEntity {
    pub relation: Relation,
    pub name: String,
    pub detail: Option<String>,
    pub quote: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Verified {
    pub entities: Vec<FilingEntity>,
    pub rejected: Vec<String>,
}

pub fn verify(raw: &RawProfile, text: &str) -> Verified {
    let text = normalize(text);
    let groups = [
        (Relation::Segment, &raw.segments),
        (Relation::Product, &raw.products),
        (Relation::Competitor, &raw.competitors),
        (Relation::Partner, &raw.partners),
        (Relation::Executive, &raw.executives),
    ];
    let mut out = Verified::default();
    let mut seen = std::collections::HashSet::new();
    for (relation, items) in groups {
        if items.len() > MAX_PER_RELATION {
            out.rejected.push(format!(
                "{} {:?} items over the limit",
                items.len() - MAX_PER_RELATION,
                relation
            ));
        }
        for item in items.iter().take(MAX_PER_RELATION) {
            match check(item, &text) {
                Ok((name, quote)) => {
                    if seen.insert((relation, name.to_lowercase())) {
                        let detail = clean_text(&item.detail).ok();
                        out.entities.push(FilingEntity {
                            relation,
                            name,
                            detail,
                            quote,
                        });
                    }
                }
                Err(why) => out
                    .rejected
                    .push(format!("{relation:?} {:?}: {why}", item.name)),
            }
        }
    }
    out
}

fn check(item: &RawItem, text: &str) -> Result<(String, String), &'static str> {
    let name = clean_text(&item.name)?;
    let quote = normalize(&item.quote);
    let len = quote.chars().count();
    if len < MIN_QUOTE_CHARS {
        return Err("quote too short");
    }
    if len > MAX_QUOTE_CHARS {
        return Err("quote too long");
    }
    if !text.contains(&quote) {
        return Err("quote not in the report");
    }
    if !quote
        .to_lowercase()
        .contains(&normalize(&name).to_lowercase())
    {
        return Err("quote does not name it");
    }
    Ok((name, quote))
}

/// Whitespace and typographic variants differ between the HTML and what a model copies.
pub fn normalize(s: &str) -> String {
    let mapped: String = s
        .chars()
        .map(|c| match c {
            '\u{2018}' | '\u{2019}' | '\u{2032}' => '\'',
            '\u{201C}' | '\u{201D}' => '"',
            '\u{2010}'..='\u{2015}' | '\u{2212}' => '-',
            '\u{00A0}' | '\u{2009}' | '\u{202F}' => ' ',
            c => c,
        })
        .collect();
    mapped.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "Our Intelligent Cloud segment includes Azure and other cloud services.\n\n\
        Competitors include Amazon\u{2019}s AWS and Google Cloud Platform.\n\
        Amy E. Hood, Executive Vice President and Chief Financial Officer.";

    fn item(name: &str, quote: &str) -> RawItem {
        RawItem {
            name: name.into(),
            detail: String::new(),
            quote: quote.into(),
        }
    }

    fn raw() -> RawProfile {
        RawProfile {
            segments: vec![item(
                "Intelligent Cloud",
                "Our Intelligent Cloud segment includes Azure",
            )],
            products: vec![
                item("Azure", "segment includes  Azure and other cloud services."),
                item("Copilot", "Copilot is our AI companion"),
                item("Azure", "includes Azure and other"),
            ],
            competitors: vec![item("AWS", "Competitors include Amazon's AWS and Google")],
            partners: vec![item("Google Cloud Platform", "Competitors include Amazon")],
            executives: vec![item(
                "Amy Hood",
                "Amy E. Hood, Executive Vice President and Chief Financial Officer.",
            )],
        }
    }

    #[test]
    fn accepts_only_quoted_and_named_entities() {
        let v = verify(&raw(), TEXT);
        let names: Vec<&str> = v.entities.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["Intelligent Cloud", "Azure", "AWS"]);
        assert!(
            v.rejected
                .iter()
                .any(|r| r.contains("Copilot") && r.contains("not in the report"))
        );
        assert!(
            v.rejected
                .iter()
                .any(|r| r.contains("Google Cloud Platform") && r.contains("does not name"))
        );
        assert!(
            v.rejected
                .iter()
                .any(|r| r.contains("Amy Hood") && r.contains("does not name"))
        );
    }

    #[test]
    fn tolerates_whitespace_and_typography() {
        assert_eq!(
            normalize("Amazon\u{2019}s\u{00A0} AWS \n and"),
            "Amazon's AWS and"
        );
    }
}
