//! The separate questions an open question asks, as a model split it, and the claims that help
//! answer each. Code checks both answers.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

pub const SPLIT_VERSION: &str = "split/1";
pub const LINK_VERSION: &str = "link/2";
pub const MAX_SUBQUESTIONS: usize = 5;
const MAX_CHARS: usize = 220;
const MAX_REASON_CHARS: usize = 240;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RawSplit {
    pub questions: Vec<Split>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct Split {
    pub question_id: i64,
    pub subquestions: Vec<String>,
}

/// One split per question; a question the answer leaves out or gets wrong stays one question.
pub fn check_split(raw: &RawSplit, questions: &[(i64, String)]) -> Vec<Split> {
    questions
        .iter()
        .map(|(id, text)| {
            let mut seen = HashSet::new();
            let given: Vec<String> = raw
                .questions
                .iter()
                .find(|q| q.question_id == *id)
                .into_iter()
                .flat_map(|q| &q.subquestions)
                .map(|s| clean(s, MAX_CHARS + 1))
                .filter(|s| seen.insert(s.to_lowercase()))
                .collect();
            let usable = (1..=MAX_SUBQUESTIONS).contains(&given.len())
                && given
                    .iter()
                    .all(|s| s.ends_with('?') && s.chars().count() <= MAX_CHARS);
            Split {
                question_id: *id,
                subquestions: if usable { given } else { vec![text.clone()] },
            }
        })
        .collect()
}

#[derive(Debug, Clone, Serialize)]
pub struct Subquestion {
    pub id: i64,
    pub text: String,
}

/// A claim as the model sees it.
#[derive(Debug, Clone, Serialize)]
pub struct Claim {
    pub id: i64,
    pub statement: String,
    pub quote: String,
    #[serde(rename = "type")]
    pub claim_type: String,
    pub attributed_to: String,
    pub period: Option<String>,
    pub published: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawLinks {
    pub claims: Vec<RawClaim>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawClaim {
    pub claim_id: i64,
    pub subquestions: Vec<Link>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Link {
    pub subquestion_id: i64,
    pub reason: String,
}

/// The offered claims the answer covers, each with the subquestions it helps answer. Claims left
/// out are offered again.
pub fn check_links(
    raw: &RawLinks,
    claims: &[&Claim],
    subquestions: &[Subquestion],
) -> Vec<(i64, Vec<Link>)> {
    claims
        .iter()
        .filter_map(|c| {
            let given = raw.claims.iter().find(|r| r.claim_id == c.id)?;
            let mut links: Vec<Link> = Vec::new();
            for l in &given.subquestions {
                if subquestions.iter().any(|s| s.id == l.subquestion_id)
                    && !links.iter().any(|x| x.subquestion_id == l.subquestion_id)
                {
                    links.push(Link {
                        subquestion_id: l.subquestion_id,
                        reason: clean(&l.reason, MAX_REASON_CHARS),
                    });
                }
            }
            Some((c.id, links))
        })
        .collect()
}

pub(crate) fn clean(s: &str, max: usize) -> String {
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

    #[test]
    fn a_bad_split_leaves_the_question_whole() {
        let split = |question_id, parts: &[&str]| Split {
            question_id,
            subquestions: parts.iter().map(|s| s.to_string()).collect(),
        };
        let raw = RawSplit {
            questions: vec![
                split(1, &["How big is A?", " How big is  B? ", "how big is a?"]),
                split(2, &["B grows."]),
                split(9, &["Who?"]),
            ],
        };
        let questions = [1, 2, 3].map(|id| (id, format!("Whole {id}?")));
        assert_eq!(
            check_split(&raw, &questions),
            vec![
                split(1, &["How big is A?", "How big is B?"]),
                split(2, &["Whole 2?"]),
                split(3, &["Whole 3?"]),
            ]
        );
    }

    #[test]
    fn links_only_offered_subquestions_once() {
        let claim = |id| Claim {
            id,
            statement: "s".into(),
            quote: "q".into(),
            claim_type: "result".into(),
            attributed_to: "X".into(),
            period: None,
            published: None,
        };
        let link = |subquestion_id| Link {
            subquestion_id,
            reason: "r".into(),
        };
        let raw = RawLinks {
            claims: vec![
                RawClaim {
                    claim_id: 1,
                    subquestions: vec![link(5), link(5), link(8)],
                },
                RawClaim {
                    claim_id: 2,
                    subquestions: vec![],
                },
            ],
        };
        let subquestions = [Subquestion {
            id: 5,
            text: "?".into(),
        }];
        assert_eq!(
            check_links(&raw, &[&claim(1), &claim(2), &claim(3)], &subquestions),
            vec![(1, vec![link(5)]), (2, vec![])]
        );
    }
}
