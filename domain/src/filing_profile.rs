//! Entities and notes a model extracted from an annual report, checked against the report's
//! text. Each is accepted only if its quote occurs in the text; an entity's quote must also
//! name it.

use serde::{Deserialize, Serialize};

use crate::entity::Relation;
use crate::selection::clean_text;

pub const MIN_QUOTE_CHARS: usize = 10;
pub const MAX_QUOTE_CHARS: usize = 400;
pub const MAX_PER_RELATION: usize = 40;
pub const MAX_NOTES: usize = 15;

/// The model's answer, exactly as the output schema allows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawProfile {
    pub segments: Vec<RawItem>,
    pub products: Vec<RawItem>,
    pub competitors: Vec<RawItem>,
    pub partners: Vec<RawItem>,
    pub executives: Vec<RawItem>,
    pub revenue: Vec<RawNote>,
    pub competition: Vec<RawNote>,
    pub risks: Vec<RawNote>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawItem {
    pub name: String,
    /// What a segment sells, a product's segment, an executive's title, the market where a
    /// competitor competes; empty if none.
    pub detail: String,
    /// Verbatim from the report.
    pub quote: String,
}

/// A passage of the report under a short label: how it earns, whom a business competes with, or
/// what could hurt it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawNote {
    pub subject: String,
    /// Verbatim from the report.
    pub quote: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteKind {
    Revenue,
    Competition,
    Risk,
}

impl NoteKind {
    pub fn as_str(self) -> &'static str {
        match self {
            NoteKind::Revenue => "revenue",
            NoteKind::Competition => "competition",
            NoteKind::Risk => "risk",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Note {
    pub kind: NoteKind,
    pub subject: String,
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
    pub notes: Vec<Note>,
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
    let notes = [
        (NoteKind::Revenue, &raw.revenue),
        (NoteKind::Competition, &raw.competition),
        (NoteKind::Risk, &raw.risks),
    ];
    let mut quoted = std::collections::HashSet::new();
    for (kind, items) in notes {
        if items.len() > MAX_NOTES {
            out.rejected.push(format!(
                "{} {kind:?} notes over the limit",
                items.len() - MAX_NOTES
            ));
        }
        for item in items.iter().take(MAX_NOTES) {
            match check_note(item, &text) {
                Ok(note) => {
                    if quoted.insert((kind, note.1.clone())) {
                        out.notes.push(Note {
                            kind,
                            subject: note.0,
                            quote: note.1,
                        });
                    }
                }
                Err(why) => out
                    .rejected
                    .push(format!("{kind:?} {:?}: {why}", item.subject)),
            }
        }
    }
    out
}

fn check_note(note: &RawNote, text: &str) -> Result<(String, String), &'static str> {
    Ok((clean_text(&note.subject)?, quoted(&note.quote, text)?))
}

fn check(item: &RawItem, text: &str) -> Result<(String, String), &'static str> {
    let name = clean_text(&item.name)?;
    let quote = quoted(&item.quote, text)?;
    if !quote
        .to_lowercase()
        .contains(&normalize(&name).to_lowercase())
    {
        return Err("quote does not name it");
    }
    Ok((name, quote))
}

/// The quote, normalized, if it is a passage of the text of a sensible length.
fn quoted(quote: &str, text: &str) -> Result<String, &'static str> {
    let quote = normalize(quote);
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
    Ok(quote)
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

    fn note(subject: &str, quote: &str) -> RawNote {
        RawNote {
            subject: subject.into(),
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
            revenue: vec![],
            competition: vec![
                note("Cloud", "Competitors include Amazon's AWS"),
                note("Cloud again", "Competitors include  Amazon's AWS"),
                note("Made up", "We have no competitors at all."),
            ],
            risks: vec![note("", "Our Intelligent Cloud segment")],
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
    fn notes_need_a_quote_and_a_subject_and_are_kept_once() {
        let v = verify(&raw(), TEXT);
        let subjects: Vec<&str> = v.notes.iter().map(|n| n.subject.as_str()).collect();
        assert_eq!(subjects, ["Cloud"]);
        assert!(v.rejected.iter().any(|r| r.contains("Made up")));
        assert!(v.rejected.iter().any(|r| r.starts_with("Risk")));
    }

    #[test]
    fn tolerates_whitespace_and_typography() {
        assert_eq!(
            normalize("Amazon\u{2019}s\u{00A0} AWS \n and"),
            "Amazon's AWS and"
        );
    }
}
