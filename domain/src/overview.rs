//! The few sentences that open a primer: what matters most about the business right now. A model
//! writes them from offered sources; code keeps those that cite only offered sources and state no
//! figure the sources do not.

use serde::{Deserialize, Serialize};

use crate::claims::numbers;
use crate::verdict::unsupported;

pub const RULE_VERSION: &str = "overview/1";
pub const MAX_SENTENCES: usize = 4;
pub const MAX_SENTENCE_CHARS: usize = 320;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RawOverview {
    pub sentences: Vec<Sentence>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct Sentence {
    pub text: String,
    /// `n<id>` a business note, `e<id>` an entity, `c<id>` a claim.
    pub source_ids: Vec<String>,
}

/// Something the model was offered, with the text a figure in a sentence must come from.
pub struct Source {
    pub id: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Rejected {
    pub text: String,
    pub reason: String,
}

/// The sentences without a problem, in order, and why the others were dropped.
pub fn decide(raw: &RawOverview, sources: &[Source]) -> (Vec<Sentence>, Vec<Rejected>) {
    let mut kept = Vec::new();
    let mut rejected = Vec::new();
    for s in &raw.sentences {
        match problem(s, sources) {
            None if kept.len() < MAX_SENTENCES => kept.push(s.clone()),
            None => rejected.push(Rejected {
                text: s.text.clone(),
                reason: format!("over {MAX_SENTENCES} sentences"),
            }),
            Some(reason) => rejected.push(Rejected {
                text: s.text.clone(),
                reason,
            }),
        }
    }
    (kept, rejected)
}

fn problem(s: &Sentence, sources: &[Source]) -> Option<String> {
    let len = s.text.trim().chars().count();
    if len == 0 || len > MAX_SENTENCE_CHARS {
        return Some(format!("empty or over {MAX_SENTENCE_CHARS} characters"));
    }
    if s.source_ids.is_empty() {
        return Some("cites nothing".into());
    }
    let mut stated = Vec::new();
    for id in &s.source_ids {
        let Some(source) = sources.iter().find(|x| &x.id == id) else {
            return Some(format!("{id} was not offered"));
        };
        stated.extend(numbers(&source.text));
    }
    let bad = unsupported(&s.text, &stated);
    (!bad.is_empty()).then(|| format!("figures its sources do not state: {}", bad.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sentence(text: &str, ids: &[&str]) -> Sentence {
        Sentence {
            text: text.into(),
            source_ids: ids.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn keeps_sentences_their_sources_bear_out() {
        let sources = [
            Source {
                id: "c1".into(),
                text: "Azure grew 39% in the quarter.".into(),
            },
            Source {
                id: "n2".into(),
                text: "Azure faces competition from cloud service providers.".into(),
            },
        ];
        let raw = RawOverview {
            sentences: vec![
                sentence(
                    "Azure grew 39% and competes with cloud providers.",
                    &["c1", "n2"],
                ),
                sentence("Azure grew 45%.", &["c1"]),
                sentence("Azure is growing.", &[]),
                sentence("Azure is growing.", &["c9"]),
            ],
        };
        let (kept, rejected) = decide(&raw, &sources);
        assert_eq!(kept, vec![raw.sentences[0].clone()]);
        let reasons: Vec<&str> = rejected.iter().map(|r| r.reason.as_str()).collect();
        assert!(reasons[0].contains("45"));
        assert_eq!(reasons[1], "cites nothing");
        assert!(reasons[2].contains("c9"));
    }
}
