//! Open questions proposed from what was read. A model proposes them from stored claims; code
//! keeps one only if several sources back it, it is new, and there is room for it.

use std::collections::{BTreeSet, HashMap};

use serde::{Deserialize, Serialize};

pub const RULE_VERSION: &str = "questions/1";
/// Questions a company can have open at once, its own and proposed ones together.
pub const MAX_ACTIVE: usize = 6;
pub const MAX_PROPOSALS: usize = 3;
/// Claims a proposal must cite, from at least `MIN_SOURCES` different sites.
pub const MIN_CLAIMS: usize = 3;
pub const MIN_SOURCES: usize = 2;
const MIN_CHARS: usize = 30;
const MAX_CHARS: usize = 300;
const MAX_WHY_CHARS: usize = 300;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RawProposals {
    pub questions: Vec<RawQuestion>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RawQuestion {
    pub text: String,
    pub why: String,
    pub claim_ids: Vec<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Proposal {
    pub text: String,
    pub why: String,
    /// Cited claims that were offered, once each.
    pub claim_ids: Vec<i64>,
    pub sources: usize,
    /// None if accepted.
    pub rejection: Option<&'static str>,
}

/// `evidence` maps each offered claim id to the site it came from; `existing` holds the
/// company's open questions.
pub fn decide(
    raw: &RawProposals,
    evidence: &HashMap<i64, String>,
    existing: &[String],
) -> Vec<Proposal> {
    let mut known: Vec<String> = existing.iter().map(|q| key(q)).collect();
    let mut room = MAX_ACTIVE.saturating_sub(existing.len());
    raw.questions
        .iter()
        .take(MAX_PROPOSALS)
        .map(|q| {
            let text = clip(&q.text, MAX_CHARS + 1);
            let claim_ids: Vec<i64> = q
                .claim_ids
                .iter()
                .copied()
                .filter(|id| evidence.contains_key(id))
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            let sources = claim_ids
                .iter()
                .map(|id| &evidence[id])
                .collect::<BTreeSet<_>>()
                .len();
            let rejection = if text.chars().count() < MIN_CHARS || text.chars().count() > MAX_CHARS
            {
                Some("question too short or too long")
            } else if !text.ends_with('?') {
                Some("not a question")
            } else if known.contains(&key(&text)) {
                Some("already open")
            } else if claim_ids.len() < MIN_CLAIMS {
                Some("too few claims cited")
            } else if sources < MIN_SOURCES {
                Some("claims from a single source")
            } else if room == 0 {
                Some("no room for more open questions")
            } else {
                None
            };
            if rejection.is_none() {
                room -= 1;
                known.push(key(&text));
            }
            Proposal {
                text,
                why: clip(&q.why, MAX_WHY_CHARS),
                claim_ids,
                sources,
                rejection,
            }
        })
        .collect()
}

fn key(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn clip(s: &str, max: usize) -> String {
    let s: String = s
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(max)
        .collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(text: &str, claim_ids: &[i64]) -> RawQuestion {
        RawQuestion {
            text: text.into(),
            why: "w".into(),
            claim_ids: claim_ids.to_vec(),
        }
    }

    fn evidence() -> HashMap<i64, String> {
        [(1, "a.com"), (2, "a.com"), (3, "b.com"), (4, "a.com")]
            .into_iter()
            .map(|(id, s)| (id, s.to_string()))
            .collect()
    }

    const NEW: &str = "Can Xbox content keep growing once Game Pass stops adding subscribers?";

    #[test]
    fn keeps_questions_several_sources_back() {
        let raw = RawProposals {
            questions: vec![
                q(NEW, &[1, 2, 3, 3, 99]),
                q(
                    "Will the gaming unit keep its margin as hardware sales fall?",
                    &[1, 2, 4],
                ),
                q("Is it good?", &[1, 2, 3]),
                q(
                    "Will Azure growth depend on OpenAI in the coming years",
                    &[1, 2, 3],
                ),
            ],
        };
        let p = decide(&raw, &evidence(), &[]);
        assert_eq!(p.len(), 3);
        assert_eq!(p[0].rejection, None);
        assert_eq!(p[0].claim_ids, vec![1, 2, 3]);
        assert_eq!(p[0].sources, 2);
        assert_eq!(p[1].rejection, Some("claims from a single source"));
        assert_eq!(p[2].rejection, Some("question too short or too long"));
    }

    #[test]
    fn no_repeats_and_no_more_than_fit() {
        let raw = RawProposals {
            questions: vec![q(NEW, &[1, 3, 4]), q(&NEW.to_uppercase(), &[1, 3, 4])],
        };
        let p = decide(&raw, &evidence(), &[]);
        assert_eq!(p[1].rejection, Some("already open"));
        let full: Vec<String> = (0..MAX_ACTIVE).map(|i| format!("q{i}")).collect();
        let p = decide(&raw, &evidence(), &full);
        assert_eq!(p[0].rejection, Some("no room for more open questions"));
    }
}
