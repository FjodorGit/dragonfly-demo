//! The few figures that open a primer. A model ranks stored claims by how much they would
//! surprise the reader; code keeps those whose figure and caption the source bears out.

use serde::{Deserialize, Serialize};

use crate::claims::{numbers, states};
use crate::verdict::unsupported;

pub const RULE_VERSION: &str = "headline/3";
pub const MAX_CAPTION_CHARS: usize = 160;
pub const MAX_FIGURES: usize = 3;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RawPicks {
    pub picks: Vec<Pick>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct Pick {
    pub claim_id: i64,
    /// Reads on from the figure, which is shown above it.
    pub caption: String,
    pub why: String,
}

/// A claim the model was offered.
pub struct Offer {
    pub id: i64,
    pub value: f64,
    pub statement: String,
    pub quote: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Rejected {
    pub claim_id: i64,
    pub reason: String,
}

/// The picks without a problem, best first and one per claim, and why the others were dropped.
pub fn decide(raw: &RawPicks, offers: &[Offer]) -> (Vec<Pick>, Vec<Rejected>) {
    let mut kept: Vec<Pick> = Vec::new();
    let mut rejected = Vec::new();
    for p in &raw.picks {
        let reason = if kept.iter().any(|k| k.claim_id == p.claim_id) {
            Some("picked twice".into())
        } else {
            problem(p, offers)
        };
        match reason {
            None => kept.push(p.clone()),
            Some(reason) => rejected.push(Rejected {
                claim_id: p.claim_id,
                reason,
            }),
        }
    }
    kept.truncate(MAX_FIGURES);
    (kept, rejected)
}

fn problem(p: &Pick, offers: &[Offer]) -> Option<String> {
    let Some(o) = offers.iter().find(|o| o.id == p.claim_id) else {
        return Some("not an offered claim".into());
    };
    if !states(&o.quote, o.value) {
        return Some("the quote does not state the figure".into());
    }
    if p.caption.trim().is_empty() || p.caption.chars().count() > MAX_CAPTION_CHARS {
        return Some(format!(
            "caption empty or over {MAX_CAPTION_CHARS} characters"
        ));
    }
    let mut stated = numbers(&o.statement);
    stated.extend(numbers(&o.quote));
    let bad = unsupported(&p.caption, &stated);
    (!bad.is_empty()).then(|| format!("figures the claim does not state: {}", bad.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pick(claim_id: i64, caption: &str) -> Pick {
        Pick {
            claim_id,
            caption: caption.into(),
            why: "w".into(),
        }
    }

    #[test]
    fn only_picks_their_source_bears_out_are_kept() {
        let offers = [
            Offer {
                id: 1,
                value: 364.6,
                statement: "Leases of $364.6 billion run up to 20 years.".into(),
                quote: "$364.6 billion in additional leases".into(),
            },
            Offer {
                id: 2,
                value: 45.0,
                statement: "A share of 45%.".into(),
                quote: "nearly half".into(),
            },
        ];
        let raw = RawPicks {
            picks: vec![
                pick(9, "unknown"),
                pick(2, "a figure the quote lacks"),
                pick(1, "up 70% in a year"),
                pick(1, "in leases of up to 20 years, not yet begun"),
                pick(1, "in leases, again"),
            ],
        };
        let (kept, rejected) = decide(&raw, &offers);
        assert_eq!(kept, vec![raw.picks[3].clone()]);
        assert_eq!(rejected.len(), 4);
        assert!(rejected[2].reason.contains("70"));
    }
}
