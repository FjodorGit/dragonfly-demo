//! Rules behind the tools agents read the database with: one result envelope, when evidence is
//! stale, how a result is limited, and how for and against are balanced. No I/O.

use chrono::{DateTime, NaiveDate, TimeDelta, Utc};
use serde::Serialize;

use crate::claims::{ClaimType, Stance};

/// Claims one call returns at most.
pub const MAX_CLAIMS: usize = 20;
/// Labels one vocabulary call returns at most.
pub const MAX_LABELS: usize = 100;
pub const MAX_TEXT_CHARS: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Ok,
    /// Data, but a part that was asked for is absent (e.g. no evidence against).
    Partial,
    /// Data, all of it older than its kind stays current.
    Stale,
    Missing,
    Error,
}

#[derive(Debug, Clone, Serialize)]
pub struct Envelope<T: Serialize> {
    pub status: Status,
    pub data: Vec<T>,
    /// The newest evidence in `data`.
    pub as_of: Option<DateTime<Utc>>,
    pub truncated: bool,
    pub note: Option<String>,
}

impl<T: Serialize> Envelope<T> {
    pub fn error(note: impl Into<String>) -> Self {
        Envelope {
            status: Status::Error,
            data: vec![],
            as_of: None,
            truncated: false,
            note: Some(note.into()),
        }
    }

    pub fn missing(note: impl Into<String>) -> Self {
        Envelope {
            status: Status::Missing,
            ..Self::error(note)
        }
    }
}

/// How long a claim of this type stays current. Reported figures and guidance last about a
/// quarter; events and opinions age faster.
pub fn max_age(t: ClaimType) -> TimeDelta {
    TimeDelta::days(match t {
        ClaimType::Result | ClaimType::Guidance | ClaimType::Plan => 100,
        ClaimType::Event => 45,
        ClaimType::Assessment | ClaimType::Opinion => 30,
        ClaimType::Rumor => 14,
    })
}

/// A claim without a date counts as stale: nothing shows it is current.
pub fn is_stale(t: ClaimType, published: Option<DateTime<Utc>>, now: DateTime<Utc>) -> bool {
    published.is_none_or(|p| now - p > max_age(t))
}

/// Missing when empty, stale when every item is, else ok.
pub fn status(stale: &[bool]) -> Status {
    if stale.is_empty() {
        Status::Missing
    } else if stale.iter().all(|s| *s) {
        Status::Stale
    } else {
        Status::Ok
    }
}

/// Up to `max` items taken in turn by stance (supports, contradicts, informs), each stance in
/// the order given, so evidence against is never crowded out by evidence for.
pub fn balance<T: Copy>(items: &[(T, Stance)], max: usize) -> Vec<T> {
    let by: Vec<Vec<T>> = Stance::ALL
        .iter()
        .map(|s| {
            items
                .iter()
                .filter(|(_, x)| x == s)
                .map(|(i, _)| *i)
                .collect()
        })
        .collect();
    let mut out = Vec::new();
    for round in 0.. {
        if out.len() == max || by.iter().all(|v| v.len() <= round) {
            break;
        }
        for v in &by {
            if let Some(i) = v.get(round)
                && out.len() < max
            {
                out.push(*i);
            }
        }
    }
    out
}

/// Claims from one document beyond the first `per` move behind all others, order otherwise
/// kept, so one long article does not fill a result.
pub fn spread<T: Copy, K: Eq + std::hash::Hash>(items: &[(T, K)], per: usize) -> Vec<T> {
    let mut seen: std::collections::HashMap<&K, usize> = std::collections::HashMap::new();
    let (mut first, mut rest) = (Vec::new(), Vec::new());
    for (item, key) in items {
        let n = seen.entry(key).or_default();
        *n += 1;
        if *n <= per {
            first.push(*item)
        } else {
            rest.push(*item)
        }
    }
    first.extend(rest);
    first
}

/// A note naming the stances a question search found nothing for, if any.
pub fn missing_sides(found: &[Stance]) -> Option<String> {
    let absent: Vec<&str> = [
        (Stance::Supports, "support"),
        (Stance::Contradicts, "contradict"),
    ]
    .into_iter()
    .filter(|(s, _)| !found.contains(s))
    .map(|(_, verb)| verb)
    .collect();
    (!absent.is_empty()).then(|| {
        format!(
            "no stored claims that {} this question",
            absent.join(" or ")
        )
    })
}

pub fn date(s: &str) -> Result<DateTime<Utc>, String> {
    NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d")
        .map(|d| d.and_hms_opt(0, 0, 0).unwrap().and_utc())
        .map_err(|_| format!("'{s}' is not a date like 2026-12-01"))
}

/// A search text: trimmed, not empty, not too long.
pub fn text(s: &str) -> Result<String, String> {
    let t = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.is_empty() {
        Err("empty text".into())
    } else if t.chars().count() > MAX_TEXT_CHARS {
        Err(format!("text longer than {MAX_TEXT_CHARS} characters"))
    } else {
        Ok(t)
    }
}

pub fn limit(n: Option<i64>, max: usize) -> Result<usize, String> {
    match n {
        None => Ok(max),
        Some(n) if n >= 1 && n as usize <= max => Ok(n as usize),
        Some(n) => Err(format!("limit {n} outside 1 to {max}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Stance::*;

    #[test]
    fn staleness_depends_on_the_kind_of_claim() {
        let now = date("2026-12-17").unwrap();
        let two_months = Some(date("2026-10-17").unwrap());
        assert!(!is_stale(ClaimType::Result, two_months, now));
        assert!(is_stale(ClaimType::Opinion, two_months, now));
        assert!(is_stale(ClaimType::Result, None, now));
        assert_eq!(status(&[]), Status::Missing);
        assert_eq!(status(&[true, true]), Status::Stale);
        assert_eq!(status(&[true, false]), Status::Ok);
    }

    #[test]
    fn evidence_against_is_not_crowded_out() {
        let items = [
            (1, Supports),
            (2, Supports),
            (3, Supports),
            (4, Contradicts),
            (5, Informs),
        ];
        assert_eq!(balance(&items, 3), vec![1, 4, 5]);
        assert_eq!(balance(&items, 10), vec![1, 4, 5, 2, 3]);
        assert_eq!(
            missing_sides(&[Supports, Informs]).unwrap(),
            "no stored claims that contradict this question"
        );
        assert_eq!(missing_sides(&[Supports, Contradicts]), None);
    }

    #[test]
    fn one_document_does_not_fill_a_result() {
        let items = [(1, 'a'), (2, 'a'), (3, 'a'), (4, 'b'), (5, 'a')];
        assert_eq!(spread(&items, 2), vec![1, 2, 4, 3, 5]);
    }

    #[test]
    fn arguments() {
        assert!(date("Dec 1").is_err());
        assert_eq!(text("  azure   growth ").unwrap(), "azure growth");
        assert!(text(" ").is_err());
        assert_eq!(limit(None, 20), Ok(20));
        assert!(limit(Some(21), 20).is_err());
        assert!(limit(Some(0), 20).is_err());
    }
}
