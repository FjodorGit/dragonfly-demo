//! Scoring the system's decisions against answers we worked out ourselves, without having seen
//! the system's. Labels are written by hand into files; this compares them with what the system
//! decided and lists every miss.

use std::collections::BTreeMap;
use std::fmt;

use serde::Serialize;

/// What we believe a set of figures for one quantity comes to, and so how it should be told.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum Verdict {
    /// They say the same, allowing for rounding, a bound ("more than") or precision: one figure,
    /// "about" if need be.
    Agree,
    /// They measure different things (regions, tiers, time spans, vulnerabilities): no conflict.
    Different,
    /// A later figure replaced the others: the latest, told as a change.
    Replaced,
    /// Sources as good as each other disagree: the range.
    Range,
    /// Only weak sources: the range, told as unverified.
    Unverified,
}

impl Verdict {
    pub fn parse(s: &str) -> Option<Verdict> {
        Some(match s.trim() {
            "agree" => Verdict::Agree,
            "different" => Verdict::Different,
            "replaced" => Verdict::Replaced,
            "range" => Verdict::Range,
            "unverified" => Verdict::Unverified,
            _ => return None,
        })
    }

    /// Whether the system told the figures the way we would.
    pub fn accepts(self, system: Told) -> bool {
        match self {
            // One figure either way: unflagged, or one chosen over the others.
            Verdict::Agree => matches!(system, Told::Unflagged | Told::OneFigure),
            Verdict::Different => system == Told::Unflagged,
            Verdict::Replaced => system == Told::OneFigure,
            Verdict::Range => system == Told::Range,
            Verdict::Unverified => system == Told::Unverified,
        }
    }
}

/// How the system tells a set of figures, from their standings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum Told {
    /// No conflict found: each figure stands alone.
    Unflagged,
    /// One figure current, the others replaced or outweighed.
    OneFigure,
    /// Shown as a range.
    Range,
    /// Shown as a range that only weak sources give.
    Unverified,
}

impl fmt::Display for Told {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Told::Unflagged => "no conflict",
            Told::OneFigure => "one figure",
            Told::Range => "range",
            Told::Unverified => "unverified",
        })
    }
}

/// From the standings of the live figures; `None` for a figure in no conflict.
pub fn told<'a>(standings: impl IntoIterator<Item = Option<&'a str>>) -> Told {
    let mut out = Told::Unflagged;
    for s in standings {
        match s {
            Some("disputed") => return Told::Range,
            Some("unverified") => out = Told::Unverified,
            Some("replaced" | "outweighed") if out == Told::Unflagged => out = Told::OneFigure,
            _ => {}
        }
    }
    out
}

pub use crate::tier::{Tier, Trust};

/// Agreement between our answers and the system's, with a confusion table.
#[derive(Debug, PartialEq)]
pub struct Score<K: Ord> {
    pub right: usize,
    pub total: usize,
    /// (ours, system's) → count.
    pub table: BTreeMap<(K, K), usize>,
}

impl<K: Ord> Default for Score<K> {
    fn default() -> Score<K> {
        Score {
            right: 0,
            total: 0,
            table: BTreeMap::new(),
        }
    }
}

impl<K: Ord + Copy> Score<K> {
    pub fn add(&mut self, ours: K, system: K) {
        self.total += 1;
        self.right += usize::from(ours == system);
        *self.table.entry((ours, system)).or_default() += 1;
    }

    pub fn rate(&self) -> Option<f64> {
        (self.total > 0).then(|| self.right as f64 / self.total as f64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verdicts_accept_how_the_system_told_them() {
        assert_eq!(
            told([None, Some("current"), Some("replaced")]),
            Told::OneFigure
        );
        assert_eq!(told([Some("replaced"), Some("disputed")]), Told::Range);
        assert_eq!(told([None, None]), Told::Unflagged);
        assert!(Verdict::Agree.accepts(Told::OneFigure));
        assert!(!Verdict::Different.accepts(Told::Range));
        assert!(!Verdict::Unverified.accepts(Told::Range));
        assert!(Verdict::Unverified.accepts(told([Some("unverified"), Some("outweighed")])));
        assert_eq!(Verdict::parse(""), None);
    }

    #[test]
    fn score_counts_agreement() {
        let mut s = Score::default();
        s.add(Trust::High, Trust::High);
        s.add(Trust::Low, Trust::Medium);
        assert_eq!((s.right, s.total), (1, 2));
        assert_eq!(s.table[&(Trust::Low, Trust::Medium)], 1);
        assert_eq!(Tier::parse("farm").unwrap().trust(), Trust::Low);
    }
}
