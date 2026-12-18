//! Whether facts found since an answer change it. A model says what each new fact does to the
//! answer; code decides whether the answer is written again.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

pub const RULE_VERSION: &str = "review/1";
/// New facts offered per review; past this the newest are judged.
pub const MAX_FACTS: usize = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    /// Supports what the answer says.
    Confirms,
    /// Contradicts it, or makes a figure or statement in it outdated.
    Undermines,
    /// Bears on the question without changing the answer either way.
    Neutral,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct Judgement {
    pub claim_id: i64,
    pub effect: Effect,
    pub reason: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RawReview {
    pub judgements: Vec<Judgement>,
    /// What the new evidence changes, in a sentence for the reader.
    pub summary: String,
}

#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Tally {
    pub confirms: usize,
    pub undermines: usize,
    pub neutral: usize,
    /// Offered facts the model left out; they count for nothing.
    pub unjudged: Vec<i64>,
}

impl Tally {
    /// Only evidence leaning against the answer is worth a new one: mixed, confirming or
    /// neutral evidence leaves it standing.
    pub fn rewrite(&self) -> bool {
        self.undermines > 0 && self.undermines > self.confirms
    }
}

/// The first judgement of each offered claim, and the count of each effect.
pub fn tally(raw: &RawReview, offered: &[i64]) -> (Vec<Judgement>, Tally) {
    let mut seen = BTreeSet::new();
    let kept: Vec<Judgement> = raw
        .judgements
        .iter()
        .filter(|j| offered.contains(&j.claim_id) && seen.insert(j.claim_id))
        .cloned()
        .collect();
    let count = |e: Effect| kept.iter().filter(|j| j.effect == e).count();
    let tally = Tally {
        confirms: count(Effect::Confirms),
        undermines: count(Effect::Undermines),
        neutral: count(Effect::Neutral),
        unjudged: offered
            .iter()
            .copied()
            .filter(|id| !seen.contains(id))
            .collect(),
    };
    (kept, tally)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn review(effects: &[(i64, Effect)]) -> RawReview {
        RawReview {
            judgements: effects
                .iter()
                .map(|&(claim_id, effect)| Judgement {
                    claim_id,
                    effect,
                    reason: String::new(),
                })
                .collect(),
            summary: String::new(),
        }
    }

    #[test]
    fn rewrites_only_when_evidence_leans_against() {
        use Effect::*;
        let decide = |e: &[(i64, Effect)]| tally(&review(e), &[1, 2, 3]).1.rewrite();
        assert!(decide(&[(1, Undermines)]));
        assert!(decide(&[(1, Undermines), (2, Undermines), (3, Confirms)]));
        assert!(!decide(&[(1, Undermines), (2, Confirms)]));
        assert!(!decide(&[(1, Confirms), (2, Neutral)]));
        assert!(!decide(&[]));
    }

    #[test]
    fn unknown_and_repeated_judgements_count_once_or_not_at_all() {
        use Effect::*;
        let raw = review(&[(1, Undermines), (1, Confirms), (9, Undermines)]);
        let (kept, t) = tally(&raw, &[1, 2]);
        assert_eq!(kept.len(), 1);
        assert_eq!(
            t,
            Tally {
                confirms: 0,
                undermines: 1,
                neutral: 0,
                unjudged: vec![2],
            }
        );
    }
}
