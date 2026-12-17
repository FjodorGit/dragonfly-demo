//! Figures that cannot all be current: a model says which claims give the same quantity; code
//! decides which was replaced, which is outweighed, and which sources simply disagree.

use std::collections::HashSet;

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use crate::claims::{numbers, states};
use crate::subquestions::clean;

pub const RULE_VERSION: &str = "figures/3";
/// Figures this close, relative to the larger, are one figure rounded.
const ROUNDING: f64 = 0.015;
const MAX_NAME_CHARS: usize = 160;

#[derive(Debug, Clone, Serialize)]
pub struct Claim {
    pub id: i64,
    pub statement: String,
    pub quote: String,
    #[serde(rename = "type")]
    pub claim_type: String,
    pub attributed_to: String,
    pub value: f64,
    pub scale: Option<String>,
    pub unit: Option<String>,
    pub period: Option<String>,
    pub basis: Option<String>,
    pub stated_on: Option<NaiveDate>,
    pub published: Option<NaiveDate>,
    #[serde(skip)]
    pub metric: i64,
    /// What one unit of `value` is worth: 1e9 for billions.
    #[serde(skip)]
    pub factor: f64,
    #[serde(skip)]
    pub own_report: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawQuantities {
    pub quantities: Vec<RawQuantity>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawQuantity {
    pub name: String,
    pub values: Vec<RawValue>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawValue {
    pub claim_id: i64,
    /// The top of a range; null for a single figure.
    pub high: Option<f64>,
    pub stated_on: Option<String>,
    /// The earlier figure the claim itself says this one replaces.
    pub replaces: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    Current,
    /// Given earlier than another figure.
    Replaced,
    /// Contradicted by a better source.
    Outweighed,
    /// Contradicted by a source as good.
    Disputed,
}

impl Standing {
    pub fn as_str(self) -> &'static str {
        match self {
            Standing::Current => "current",
            Standing::Replaced => "replaced",
            Standing::Outweighed => "outweighed",
            Standing::Disputed => "disputed",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Value {
    pub claim: i64,
    pub low: f64,
    pub high: f64,
    pub stated_on: Option<NaiveDate>,
    /// Half of the last digit given: 18.8 may be told as 19.
    slack: f64,
    published: Option<NaiveDate>,
    replaces: Option<f64>,
    rank: u8,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Quantity {
    pub name: String,
    pub values: Vec<(Value, Standing)>,
}

/// The quantities with figures that contradict each other, and the plain value of every claim
/// that is in none.
pub fn decide(raw: &RawQuantities, claims: &[&Claim]) -> (Vec<Quantity>, Vec<Value>) {
    let mut placed = HashSet::new();
    let mut quantities = Vec::new();
    for q in &raw.quantities {
        let mut values: Vec<Value> = Vec::new();
        for v in &q.values {
            let Some(c) = claims.iter().find(|c| c.id == v.claim_id) else {
                continue;
            };
            if !placed.contains(&c.id) && !values.iter().any(|x| x.claim == c.id) {
                values.push(value(c, Some(v)));
            }
        }
        let old = superseded(&values, raw, claims, &placed);
        values.extend(old);
        if let Some(values) = settle(values) {
            placed.extend(values.iter().map(|(v, _)| v.claim));
            quantities.push(Quantity {
                name: clean(&q.name, MAX_NAME_CHARS),
                values,
            });
        }
    }
    let rest = claims
        .iter()
        .filter(|c| !placed.contains(&c.id))
        .map(|c| value(c, None))
        .collect();
    (quantities, rest)
}

/// Claims the model put nowhere that give the very figure one of these says it replaces, for the
/// same metric and year: articles repeat an old figure under looser names.
fn superseded(
    values: &[Value],
    raw: &RawQuantities,
    claims: &[&Claim],
    placed: &HashSet<i64>,
) -> Vec<Value> {
    let find = |id: i64| claims.iter().find(|c| c.id == id);
    let grouped = |id: i64| {
        let mut all = raw.quantities.iter().flat_map(|q| &q.values);
        placed.contains(&id) || all.any(|v| v.claim_id == id)
    };
    claims
        .iter()
        .filter(|c| !grouped(c.id))
        .filter(|c| {
            values.iter().any(|v| {
                let old = v.replaces.is_some_and(|r| close(r, c.value * c.factor));
                old && find(v.claim).is_some_and(|n| {
                    n.metric == c.metric
                        && forecast(n) == forecast(c)
                        && !years(n).is_disjoint(&years(c))
                })
            })
        })
        .map(|c| value(c, None))
        .collect()
}

fn forecast(c: &Claim) -> bool {
    matches!(c.claim_type.as_str(), "guidance" | "plan" | "assessment")
}

fn years(c: &Claim) -> HashSet<i64> {
    numbers(c.period.as_deref().unwrap_or_default())
        .into_iter()
        .filter(|y| (1990.0..2100.0).contains(y))
        .map(|y| y as i64)
        .collect()
}

/// What the model read, as far as the claim bears it out.
fn value(c: &Claim, raw: Option<&RawValue>) -> Value {
    let said = |x: &f64| states(&c.quote, *x) || states(&c.statement, *x);
    let high = raw
        .and_then(|r| r.high)
        .filter(|h| *h > c.value && said(h))
        .unwrap_or(c.value);
    let date = raw
        .and_then(|r| r.stated_on.as_deref())
        .and_then(|d| d.parse().ok())
        .filter(|d| c.published.is_none_or(|p| *d <= p));
    Value {
        claim: c.id,
        low: c.value * c.factor,
        high: high * c.factor,
        slack: c.factor * if c.value.fract() == 0.0 { 0.5 } else { 0.05 },
        stated_on: c.stated_on.or(date),
        published: c.published,
        replaces: raw
            .and_then(|r| r.replaces)
            .filter(said)
            .map(|x| x * c.factor),
        rank: match c.claim_type.as_str() {
            "opinion" | "rumor" => 0,
            // An old report does not outweigh newer guidance told by the press.
            _ if c.own_report && !forecast(c) => 2,
            _ => 1,
        },
    }
}

/// How each figure stands; None if they do not contradict each other.
fn settle(values: Vec<Value>) -> Option<Vec<(Value, Standing)>> {
    let n = values.len();
    let mut standing = vec![Standing::Current; n];
    let pairs = || (0..n).flat_map(|a| (0..n).map(move |b| (a, b)));
    let replaced: Vec<usize> = pairs()
        .filter(|(old, new)| replaces(&values[*new], &values[*old]))
        .map(|(old, _)| old)
        .collect();
    for i in replaced {
        standing[i] = Standing::Replaced;
    }
    let left =
        |s: &[Standing]| -> Vec<usize> { (0..n).filter(|i| s[*i] == Standing::Current).collect() };
    let alive = left(&standing);
    for &i in &alive {
        if alive
            .iter()
            .any(|&j| values[j].rank > values[i].rank && !agree(&values[i], &values[j]))
        {
            standing[i] = Standing::Outweighed;
        }
    }
    let alive = left(&standing);
    for &i in &alive {
        if alive.iter().any(|&j| !agree(&values[i], &values[j])) {
            standing[i] = Standing::Disputed;
        }
    }
    standing
        .iter()
        .any(|s| *s != Standing::Current)
        .then(|| values.into_iter().zip(standing).collect())
}

fn replaces(new: &Value, old: &Value) -> bool {
    if agree(new, old) || new.rank < old.rank {
        return false;
    }
    let names = |a: &Value, b: &Value| a.replaces.is_some_and(|r| close(r, b.low));
    match (new.stated_on, old.stated_on) {
        (Some(n), Some(o)) if n != o => n > o,
        // An article may repeat the old figure after the new one is out, so only when both claim
        // to replace the other does the newer article decide.
        _ if names(new, old) => !names(old, new) || new.published > old.published,
        _ => false,
    }
}

/// Whether both can be right: the ranges meet.
fn agree(a: &Value, b: &Value) -> bool {
    let slack = a.slack.max(b.slack);
    let near = |x: f64, y: f64| close(x, y) || (x - y).abs() < slack;
    (a.low <= b.high && b.low <= a.high) || near(a.low, b.high) || near(b.low, a.high)
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= ROUNDING * a.abs().max(b.abs())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claim(id: i64, value: f64, quote: &str, published: &str) -> Claim {
        Claim {
            id,
            statement: String::new(),
            quote: quote.into(),
            claim_type: "guidance".into(),
            attributed_to: "Microsoft".into(),
            value,
            scale: Some("billion".into()),
            unit: Some("USD".into()),
            period: Some("2026".into()),
            basis: None,
            stated_on: None,
            published: published.parse().ok(),
            metric: 1,
            factor: 1e9,
            own_report: false,
        }
    }

    fn raw(claim_id: i64) -> RawValue {
        RawValue {
            claim_id,
            high: None,
            stated_on: None,
            replaces: None,
        }
    }

    fn standings(claims: &[Claim], values: Vec<RawValue>) -> Vec<(i64, &'static str)> {
        let raw = RawQuantities {
            quantities: vec![RawQuantity {
                name: "capex".into(),
                values,
            }],
        };
        let (q, rest) = decide(&raw, &claims.iter().collect::<Vec<_>>());
        assert_eq!(
            q.iter().map(|q| q.values.len()).sum::<usize>() + rest.len(),
            claims.len()
        );
        q.iter()
            .flat_map(|q| &q.values)
            .map(|(v, s)| (v.claim, s.as_str()))
            .collect()
    }

    #[test]
    fn a_cut_replaces_the_old_figure_even_in_a_newer_article() {
        let claims = [
            claim(1, 170.0, "to $170 billion from $175 billion", "2026-12-15"),
            claim(2, 175.0, "spend $175 billion", "2026-12-16"),
            claim(3, 175.0, "US$175b to US$190b", "2026-12-15"),
            claim(4, 170.0, "about $170 billion", "2026-12-16"),
        ];
        let values = vec![
            RawValue {
                replaces: Some(175.0),
                ..raw(1)
            },
            raw(2),
            RawValue {
                high: Some(190.0),
                ..raw(3)
            },
            raw(4),
        ];
        assert_eq!(
            standings(&claims, values),
            [
                (1, "current"),
                (2, "replaced"),
                (3, "replaced"),
                (4, "current")
            ]
        );
    }

    #[test]
    fn equal_sources_dispute_and_the_own_report_outweighs() {
        let mut claims = [
            claim(1, 170.0, "170", "2026-12-15"),
            claim(2, 180.0, "180", "2026-12-16"),
        ];
        let both = || vec![raw(1), raw(2)];
        assert_eq!(
            standings(&claims, both()),
            [(1, "disputed"), (2, "disputed")]
        );
        for c in &mut claims {
            c.claim_type = "result".into();
        }
        claims[0].own_report = true;
        assert_eq!(
            standings(&claims, both()),
            [(1, "current"), (2, "outweighed")]
        );
    }

    #[test]
    fn the_later_statement_wins_unless_it_is_a_rumour() {
        let mut claims = [
            claim(1, 170.0, "170", "2026-12-15"),
            claim(2, 180.0, "180", "2026-12-15"),
        ];
        let dated = || {
            vec![
                RawValue {
                    stated_on: Some("2026-07-29".into()),
                    ..raw(1)
                },
                RawValue {
                    stated_on: Some("2026-10-28".into()),
                    ..raw(2)
                },
            ]
        };
        assert_eq!(
            standings(&claims, dated()),
            [(1, "replaced"), (2, "current")]
        );
        claims[1].claim_type = "rumor".into();
        assert_eq!(
            standings(&claims, dated()),
            [(1, "current"), (2, "outweighed")]
        );
    }

    #[test]
    fn the_replaced_figure_is_found_under_another_name() {
        let mut claims = [
            claim(1, 170.0, "to $170 billion from $175 billion", "2026-12-15"),
            claim(2, 175.0, "$175 billion on AI infrastructure", "2026-12-16"),
            claim(3, 175.0, "$175 billion", "2026-12-16"),
            claim(4, 170.0, "about $170 billion", "2026-12-16"),
        ];
        claims[2].period = Some("2028".into());
        let values = vec![
            RawValue {
                replaces: Some(175.0),
                ..raw(1)
            },
            raw(4),
        ];
        assert_eq!(
            standings(&claims, values),
            [(1, "current"), (4, "current"), (2, "replaced")]
        );
    }

    #[test]
    fn rounding_is_no_contradiction() {
        let growth = [
            claim(1, 19.0, "19%", "2026-12-15"),
            claim(2, 18.8, "18.8%", "2026-12-15"),
        ];
        assert!(standings(&growth, vec![raw(1), raw(2)]).is_empty());
        let claims = [
            claim(1, 677.0, "677", "2026-12-15"),
            claim(2, 677.4, "677.4", "2026-12-15"),
        ];
        assert!(standings(&claims, vec![raw(1), raw(2)]).is_empty());
    }
}
