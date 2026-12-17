//! An analyst's verdict on one open question: an answer to each of its subquestions, then a
//! conclusion, all resting on cited claims. Code checks every citation and figure, and measures
//! how much evidence there is; the model only writes.

use std::collections::{BTreeSet, HashMap};

use serde::{Deserialize, Serialize};

use crate::claims::numbers;

pub const RULE_VERSION: &str = "verdict/5";
/// Per subquestion.
pub const MAX_POINTS: usize = 4;
pub const MAX_POINT_CHARS: usize = 600;
pub const MAX_GAPS: usize = 5;

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct RawVerdict {
    pub question_id: i64,
    pub answers: Vec<Answer>,
    /// The answer to the question as a whole; never buy or sell.
    pub conclusion: Point,
    /// Missing or stale evidence that would change the answer.
    pub gaps: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct Answer {
    pub subquestion_id: i64,
    /// The answer, a few sentences each with their own sources.
    pub points: Vec<Point>,
}

impl RawVerdict {
    /// Every point with the subquestion it answers; None for the conclusion.
    pub fn points(&self) -> impl Iterator<Item = (Option<i64>, &Point)> {
        let answers = self
            .answers
            .iter()
            .flat_map(|a| a.points.iter().map(move |p| (Some(a.subquestion_id), p)));
        answers.chain(std::iter::once((None, &self.conclusion)))
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct Point {
    pub text: String,
    pub claim_ids: Vec<i64>,
}

/// What a point may cite: a claim the agent was shown, with the numbers it states.
pub struct Citable {
    pub numbers: Vec<f64>,
    /// If its figure was replaced or is disputed: claims with the other figure, one of which must
    /// be cited along.
    pub against: Vec<i64>,
}

impl Citable {
    pub fn new(statement: &str, quote: &str, value: Option<f64>) -> Citable {
        let mut numbers = numbers(statement);
        numbers.extend(crate::claims::numbers(quote));
        numbers.extend(value);
        Citable {
            numbers,
            against: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Problem {
    /// `conclusion`, `12[2]` for the third point on subquestion 12.
    pub at: String,
    pub reason: String,
}

/// Every problem with the verdict: a point that cites nothing, a claim the agent was not shown,
/// a replaced or disputed figure without the other one, a figure no cited claim states, a point too long, too many points, or a subquestion missing,
/// repeated or unknown.
pub fn check(
    v: &RawVerdict,
    question: i64,
    subquestions: &[i64],
    shown: &HashMap<i64, Citable>,
) -> Vec<Problem> {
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
        for id in &p.claim_ids {
            let against = shown.get(id).map_or(&[][..], |c| &c.against);
            if !against.is_empty() && !against.iter().any(|a| p.claim_ids.contains(a)) {
                let against: Vec<String> = against.iter().map(i64::to_string).collect();
                out.push(Problem {
                    at: at.clone(),
                    reason: format!(
                        "the figure in claim {id} is contested (see its figure_note); give the other figure too and cite one of {}",
                        against.join(", ")
                    ),
                });
            }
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
    for a in &v.answers {
        for (i, p) in a.points.iter().enumerate() {
            point(at(a.subquestion_id, i), p);
        }
    }
    point("conclusion".into(), &v.conclusion);
    for a in &v.answers {
        let reason = if !subquestions.contains(&a.subquestion_id) {
            "not a subquestion of this question".into()
        } else if a.points.len() > MAX_POINTS {
            format!("more than {MAX_POINTS} points")
        } else {
            continue;
        };
        out.push(Problem {
            at: a.subquestion_id.to_string(),
            reason,
        });
    }
    for id in subquestions {
        let n = v.answers.iter().filter(|a| a.subquestion_id == *id).count();
        if n != 1 {
            out.push(Problem {
                at: id.to_string(),
                reason: if n == 0 { "missing" } else { "more than once" }.into(),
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

fn at(subquestion: i64, point: usize) -> String {
    format!("{subquestion}[{point}]")
}

/// The verdict without the points that have problems, each subquestion once; None if the
/// conclusion itself has one.
pub fn without_problems(
    v: &RawVerdict,
    subquestions: &[i64],
    problems: &[Problem],
) -> Option<RawVerdict> {
    let bad = |at: String| problems.iter().any(|p| p.at == at);
    if bad("conclusion".into()) || bad("question_id".into()) {
        return None;
    }
    let answers = subquestions.iter().map(|id| {
        let given = v.answers.iter().find(|a| a.subquestion_id == *id);
        let points = given.map_or(&[][..], |a| &a.points).iter().enumerate();
        Answer {
            subquestion_id: *id,
            points: points
                .filter(|(i, _)| !bad(at(*id, *i)))
                .map(|(_, p)| p.clone())
                .take(MAX_POINTS)
                .collect(),
        }
    });
    Some(RawVerdict {
        question_id: v.question_id,
        answers: answers.collect(),
        conclusion: v.conclusion.clone(),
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

/// How much evidence there is, measured by code: a fact repeated in ten articles counts once.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Strength {
    pub facts: usize,
    /// Times the facts were reported.
    pub claims: usize,
    pub sites: usize,
    /// Facts in the company's own reports.
    pub primary: usize,
    /// Facts known only as opinion or rumour.
    pub weak: usize,
    /// Facts without a recent claim.
    pub stale: usize,
}

/// One claim, as `strength` needs it.
pub struct Evidence<'a> {
    pub fact: i64,
    pub site: &'a str,
    pub primary: bool,
    pub weak: bool,
    pub stale: bool,
}

pub fn strength<'a>(claims: impl IntoIterator<Item = Evidence<'a>>) -> Strength {
    let mut s = Strength::default();
    let mut sites = BTreeSet::new();
    let mut facts: HashMap<i64, (bool, bool, bool)> = HashMap::new();
    for e in claims {
        s.claims += 1;
        sites.insert(e.site);
        let f = facts.entry(e.fact).or_insert((false, true, true));
        *f = (f.0 || e.primary, f.1 && e.weak, f.2 && e.stale);
    }
    s.facts = facts.len();
    s.sites = sites.len();
    for (primary, weak, stale) in facts.into_values() {
        s.primary += usize::from(primary);
        s.weak += usize::from(weak);
        s.stale += usize::from(stale);
    }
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

    fn verdict(points: Vec<Point>) -> RawVerdict {
        RawVerdict {
            question_id: 2,
            answers: vec![Answer {
                subquestion_id: 7,
                points,
            }],
            conclusion: p("Dependence is real but limited.", &[2]),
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
        let problems = check(&v, 2, &[7, 8], &shown());
        let at: Vec<&str> = problems.iter().map(|p| p.at.as_str()).collect();
        assert_eq!(at, vec!["7[1]", "7[2]", "7[3]", "8"]);
        assert!(problems[0].reason.contains("12"));
        let kept = without_problems(&v, &[7, 8], &problems).unwrap();
        let points: Vec<usize> = kept.answers.iter().map(|a| a.points.len()).collect();
        assert_eq!(points, vec![1, 0]);
    }

    #[test]
    fn a_bad_conclusion_or_question_sinks_the_verdict() {
        let mut v = verdict(vec![]);
        v.conclusion.claim_ids = vec![];
        assert!(without_problems(&v, &[7], &check(&v, 2, &[7], &shown())).is_none());
        let v = verdict(vec![]);
        assert!(without_problems(&v, &[7], &check(&v, 3, &[7], &shown())).is_none());
    }

    #[test]
    fn form_names_are_not_figures() {
        assert!(figures("Microsoft's 10-Q and 8-K, its 20-F and an S-1/A").is_empty());
        assert_eq!(figures("revenue of $10-12 billion"), vec![10.0, 12.0]);
        assert_eq!(figures("up 48% in Q1"), vec![48.0]);
    }

    #[test]
    fn strength_counts_facts_not_claims() {
        let e = |fact, site, primary, weak| Evidence {
            fact,
            site,
            primary,
            weak,
            stale: false,
        };
        let s = strength([
            e(1, "sec.gov", true, false),
            e(1, "x.com", false, true),
            e(2, "x.com", false, true),
        ]);
        assert_eq!(
            s,
            Strength {
                facts: 2,
                claims: 3,
                sites: 2,
                primary: 1,
                weak: 1,
                stale: 0
            }
        );
    }

    #[test]
    fn a_contested_figure_needs_the_other_one() {
        let mut shown = shown();
        shown.get_mut(&1).unwrap().against = vec![2, 3];
        let v = verdict(vec![p("Azure grew 48%.", &[1]), p("It grew 48%.", &[1, 2])]);
        let problems = check(&v, 2, &[7], &shown);
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].at, "7[0]");
        assert!(problems[0].reason.contains("2, 3"));
    }
}
