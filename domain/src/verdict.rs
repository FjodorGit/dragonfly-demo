//! An analyst's verdict on one open question: the case for and against, each point resting on
//! cited claims. Code checks every citation and figure, and measures how strong each side's
//! evidence is; the model only argues.

use std::collections::{BTreeSet, HashMap};

use serde::{Deserialize, Serialize};

use crate::claims::numbers;

pub const RULE_VERSION: &str = "verdict/1";
pub const MAX_POINTS: usize = 6;
pub const MAX_POINT_CHARS: usize = 600;
pub const MAX_GAPS: usize = 5;

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct RawVerdict {
    pub question_id: i64,
    /// Where the evidence leans and how strongly; never buy or sell.
    pub balance: Point,
    /// Evidence that makes the worry or premise in the question more likely.
    pub supports: Vec<Point>,
    /// Evidence that makes it less likely.
    pub contradicts: Vec<Point>,
    /// Missing or stale evidence that would change the answer.
    pub gaps: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct Point {
    pub text: String,
    pub claim_ids: Vec<i64>,
}

/// What a point may cite: a claim the agent was shown, with the numbers it states.
pub struct Citable {
    pub numbers: Vec<f64>,
}

impl Citable {
    pub fn new(statement: &str, quote: &str, value: Option<f64>) -> Citable {
        let mut numbers = numbers(statement);
        numbers.extend(crate::claims::numbers(quote));
        numbers.extend(value);
        Citable { numbers }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Problem {
    /// `balance`, `supports[2]`, `contradicts[0]`.
    pub at: String,
    pub reason: String,
}

/// Every problem with the verdict: a point that cites nothing, a claim the agent was not shown,
/// a figure no cited claim states, a point too long, or too many points.
pub fn check(v: &RawVerdict, question: i64, shown: &HashMap<i64, Citable>) -> Vec<Problem> {
    let mut out = Vec::new();
    if v.question_id != question {
        out.push(Problem {
            at: "question_id".into(),
            reason: format!("must be {question}"),
        });
    }
    let mut point = |at: String, p: &Point| {
        if p.claim_ids.is_empty() {
            out.push(Problem {
                at: at.clone(),
                reason: "cites no claim".into(),
            });
        }
        let unknown: Vec<String> = p
            .claim_ids
            .iter()
            .filter(|id| !shown.contains_key(id))
            .map(|id| id.to_string())
            .collect();
        if !unknown.is_empty() {
            out.push(Problem {
                at: at.clone(),
                reason: format!("cites claims no tool returned: {}", unknown.join(", ")),
            });
        }
        if p.text.chars().count() > MAX_POINT_CHARS {
            out.push(Problem {
                at: at.clone(),
                reason: format!("longer than {MAX_POINT_CHARS} characters"),
            });
        }
        let stated: Vec<f64> = p
            .claim_ids
            .iter()
            .filter_map(|id| shown.get(id))
            .flat_map(|c| c.numbers.iter().copied())
            .collect();
        let unsupported = unsupported(&p.text, &stated);
        if !unsupported.is_empty() {
            out.push(Problem {
                at,
                reason: format!("figures no cited claim states: {}", unsupported.join(", ")),
            });
        }
    };
    point("balance".into(), &v.balance);
    for (side, points) in [("supports", &v.supports), ("contradicts", &v.contradicts)] {
        for (i, p) in points.iter().enumerate() {
            point(format!("{side}[{i}]"), p);
        }
    }
    for (side, points) in [("supports", &v.supports), ("contradicts", &v.contradicts)] {
        if points.len() > MAX_POINTS {
            out.push(Problem {
                at: side.into(),
                reason: format!("more than {MAX_POINTS} points"),
            });
        }
    }
    if v.gaps.len() > MAX_GAPS {
        out.push(Problem {
            at: "gaps".into(),
            reason: format!("more than {MAX_GAPS} gaps"),
        });
    }
    out
}

/// The verdict without the points that have problems; None if the balance itself has one.
pub fn without_problems(v: &RawVerdict, problems: &[Problem]) -> Option<RawVerdict> {
    let bad = |at: String| problems.iter().any(|p| p.at == at);
    if bad("balance".into()) || bad("question_id".into()) {
        return None;
    }
    let keep = |side: &str, points: &[Point]| -> Vec<Point> {
        points
            .iter()
            .enumerate()
            .filter(|(i, _)| !bad(format!("{side}[{i}]")))
            .map(|(_, p)| p.clone())
            .take(MAX_POINTS)
            .collect()
    };
    Some(RawVerdict {
        question_id: v.question_id,
        balance: v.balance.clone(),
        supports: keep("supports", &v.supports),
        contradicts: keep("contradicts", &v.contradicts),
        gaps: v.gaps.iter().take(MAX_GAPS).cloned().collect(),
    })
}

/// Figures in the text that none of the stated numbers match.
pub fn unsupported(text: &str, stated: &[f64]) -> Vec<String> {
    figures(text)
        .into_iter()
        .filter(|f| !stated.iter().any(|s| same(*s, *f)))
        .map(|f| f.to_string())
        .collect()
}

/// Figures in a point that must come from a claim: every number but single digits and years,
/// which are counts, ordinals ("two analysts", "Q3") and dates more often than data, and form
/// names ("10-Q", "8-K", "S-1").
fn figures(text: &str) -> Vec<f64> {
    let whole = |v: f64, lo: f64, hi: f64| v.fract() == 0.0 && v >= lo && v <= hi;
    let mut out: Vec<f64> = numbers(&without_form_names(text))
        .into_iter()
        .filter(|v| *v >= 0.0 && !whole(*v, 0.0, 9.0) && !whole(*v, 1990.0, 2100.0))
        .collect();
    out.sort_by(f64::total_cmp);
    out.dedup();
    out
}

/// The text with SEC form names blanked: digits joined by a hyphen to a capital letter
/// ("10-Q", "8-K", "20-F"), or a capital joined to digits ("S-1", "DEF 14A" stays a figure).
fn without_form_names(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = chars.clone();
    let boundary = |i: Option<usize>| {
        i.and_then(|i| chars.get(i))
            .is_none_or(|c| !c.is_alphanumeric())
    };
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '-' && i > 0 && i + 1 < chars.len() {
            let (mut a, mut b) = (i, i + 1);
            let left_digits = chars[i - 1].is_ascii_digit();
            let right_upper = chars[i + 1].is_ascii_uppercase();
            let left_upper = chars[i - 1].is_ascii_uppercase();
            let right_digits = chars[i + 1].is_ascii_digit();
            if (left_digits && right_upper) || (left_upper && right_digits) {
                while a > 0 && chars[a - 1].is_ascii_alphanumeric() {
                    a -= 1;
                }
                while b < chars.len() && chars[b].is_ascii_alphanumeric() {
                    b += 1;
                }
                let short = b - a <= 6;
                if short && boundary(a.checked_sub(1)) && boundary(Some(b)) {
                    for c in &mut out[a..b] {
                        *c = ' ';
                    }
                }
                i = b;
                continue;
            }
        }
        i += 1;
    }
    out.into_iter().collect()
}

fn same(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * a.abs().max(b.abs()).max(1.0)
}

/// How strong one side's evidence is, measured by code from the claims it cites.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Strength {
    pub claims: usize,
    pub sites: usize,
    /// Filings, and the company's own reports.
    pub primary: usize,
    /// Opinions and rumours.
    pub weak: usize,
    pub stale: usize,
}

/// One cited claim, as `strength` needs it.
pub struct Evidence<'a> {
    pub site: &'a str,
    pub primary: bool,
    pub weak: bool,
    pub stale: bool,
}

pub fn strength<'a>(cited: impl IntoIterator<Item = Evidence<'a>>) -> Strength {
    let mut s = Strength::default();
    let mut sites = BTreeSet::new();
    for e in cited {
        s.claims += 1;
        sites.insert(e.site);
        s.primary += usize::from(e.primary);
        s.weak += usize::from(e.weak);
        s.stale += usize::from(e.stale);
    }
    s.sites = sites.len();
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown() -> HashMap<i64, Citable> {
        HashMap::from([
            (
                1,
                Citable::new(
                    "Azure revenue grew 48% in the September 2026 quarter.",
                    "Azure grew 48%",
                    Some(48.0),
                ),
            ),
            (
                2,
                Citable::new(
                    "OpenAI accounted for about 11% of revenue.",
                    "about 11%",
                    Some(11.0),
                ),
            ),
        ])
    }

    fn p(text: &str, ids: &[i64]) -> Point {
        Point {
            text: text.into(),
            claim_ids: ids.to_vec(),
        }
    }

    fn verdict(supports: Vec<Point>) -> RawVerdict {
        RawVerdict {
            question_id: 2,
            balance: p(
                "The evidence leans toward real but limited dependence.",
                &[2],
            ),
            supports,
            contradicts: vec![p(
                "Azure grew 48% in the September 2026 quarter, per three sources.",
                &[1],
            )],
            gaps: vec![],
        }
    }

    #[test]
    fn citations_and_figures_must_come_from_shown_claims() {
        let v = verdict(vec![
            p("OpenAI was about 11% of revenue.", &[2]),
            p("OpenAI was about 12% of revenue.", &[2]),
            p("Two analysts disagree.", &[]),
            p("A filing says so.", &[99]),
        ]);
        let problems = check(&v, 2, &shown());
        let at: Vec<&str> = problems.iter().map(|p| p.at.as_str()).collect();
        assert_eq!(at, vec!["supports[1]", "supports[2]", "supports[3]"]);
        assert!(problems[0].reason.contains("12"));
        let kept = without_problems(&v, &problems).unwrap();
        assert_eq!(kept.supports.len(), 1);
        assert_eq!(kept.contradicts.len(), 1);
    }

    #[test]
    fn a_bad_balance_or_question_sinks_the_verdict() {
        let mut v = verdict(vec![]);
        v.balance.claim_ids = vec![];
        assert!(without_problems(&v, &check(&v, 2, &shown())).is_none());
        let v = verdict(vec![]);
        assert!(without_problems(&v, &check(&v, 3, &shown())).is_none());
    }

    #[test]
    fn form_names_are_not_figures() {
        assert!(figures("Microsoft's 10-Q and 8-K, its 20-F and an S-1/A").is_empty());
        assert_eq!(figures("revenue of $10-12 billion"), vec![10.0, 12.0]);
        assert_eq!(figures("up 48% in Q1"), vec![48.0]);
    }

    #[test]
    fn strength_counts_sources_not_claims() {
        let e = |site, primary, weak| Evidence {
            site,
            primary,
            weak,
            stale: false,
        };
        let s = strength([
            e("sec.gov", true, false),
            e("sec.gov", true, false),
            e("x.com", false, true),
        ]);
        assert_eq!(
            s,
            Strength {
                claims: 3,
                sites: 2,
                primary: 2,
                weak: 1,
                stale: 0
            }
        );
    }
}
