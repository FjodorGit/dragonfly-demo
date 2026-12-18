//! Figures that cannot all be current: a model says which claims give the same quantity; code
//! decides which was replaced, which is outweighed, and which sources simply disagree.

use std::collections::{BTreeMap, HashSet};

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use crate::claims::{numbers, scale_written, states};
use crate::subquestions::clean;

pub const RULE_VERSION: &str = "figures/8";
/// Figures this close, relative to the larger, are one figure rounded.
pub const ROUNDING: f64 = 0.015;
/// How far "about", "nearly" and the like stretch a figure.
const APPROX: f64 = 0.1;
/// How far above itself "more than" reaches.
pub const AT_LEAST: f64 = 10.0;
/// A lower bound whose next figure up is more than this many times larger ends no span.
pub const SPAN_GAP: f64 = 2.0;
/// Figures this many times apart, one without its scale written, are our misreading.
const MISREAD: f64 = 500.0;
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
    /// From a site judged a farm, social or relay.
    #[serde(skip)]
    pub weak: bool,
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
    /// How the quote qualifies the figure.
    #[serde(default)]
    pub bound: Bound,
    /// The earlier figure the claim itself says this one replaces.
    pub replaces: Option<f64>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Bound {
    #[default]
    Exact,
    /// "more than", "at least".
    AtLeast,
    /// "nearly", "up to".
    AtMost,
    /// "about", "roughly".
    About,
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
    /// Read at the wrong scale: a figure we must not use.
    Misread,
    /// Contradicted, but only weak sources give the figures in dispute.
    Unverified,
}

impl Standing {
    pub fn as_str(self) -> &'static str {
        match self {
            Standing::Current => "current",
            Standing::Replaced => "replaced",
            Standing::Outweighed => "outweighed",
            Standing::Disputed => "disputed",
            Standing::Misread => "misread",
            Standing::Unverified => "unverified",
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
    /// The figure as written, before bounds widen it.
    stated: f64,
    published: Option<NaiveDate>,
    replaces: Option<f64>,
    rank: u8,
    weak: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Quantity {
    pub name: String,
    pub values: Vec<(Value, Standing)>,
}

/// The quantities with figures that contradict each other or differ beyond rounding, and the plain
/// value of every claim that is in none.
pub fn decide(raw: &RawQuantities, claims: &[&Claim]) -> (Vec<Quantity>, Vec<Value>) {
    let mut placed = HashSet::new();
    let mut quantities = Vec::new();
    for q in &raw.quantities {
        let mut groups: BTreeMap<i64, Vec<Value>> = BTreeMap::new();
        for v in &q.values {
            let Some(c) = claims.iter().find(|c| c.id == v.claim_id) else {
                continue;
            };
            let values = groups.entry(c.metric).or_default();
            if !placed.contains(&c.id) && !values.iter().any(|x| x.claim == c.id) {
                values.push(value(c, Some(v)));
            }
        }
        for mut values in groups.into_values() {
            let old = superseded(&values, raw, claims, &placed);
            values.extend(old);
            if let Some(values) = settle_read(values, claims) {
                placed.extend(values.iter().map(|(v, _)| v.claim));
                quantities.push(Quantity {
                    name: clean(&q.name, MAX_NAME_CHARS),
                    values,
                });
            }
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
    let (low, high) = match raw.map(|r| r.bound).unwrap_or_default() {
        Bound::Exact => (c.value, high),
        Bound::AtLeast => (c.value, high.max(c.value * AT_LEAST)),
        Bound::AtMost => (c.value * (1.0 - APPROX), high),
        Bound::About => (c.value * (1.0 - APPROX), high * (1.0 + APPROX)),
    };
    Value {
        claim: c.id,
        low: low * c.factor,
        high: high * c.factor,
        slack: c.factor * if c.value.fract() == 0.0 { 0.5 } else { 0.05 },
        stated: c.value * c.factor,
        stated_on: c.stated_on.or(date),
        published: c.published,
        replaces: raw
            .and_then(|r| r.replaces)
            .filter(said)
            .map(|x| x * c.factor),
        weak: c.weak,
        rank: match c.claim_type.as_str() {
            "opinion" | "rumor" => 0,
            _ if c.weak => 0,
            // An old report does not outweigh newer guidance told by the press.
            _ if c.own_report && !forecast(c) => 2,
            _ => 1,
        },
    }
}

/// Our misreadings set apart, then how the others stand.
fn settle_read(values: Vec<Value>, claims: &[&Claim]) -> Option<Vec<(Value, Standing)>> {
    let wrong = misread(&values, claims);
    let (bad, good): (Vec<Value>, Vec<Value>) =
        values.into_iter().partition(|v| wrong.contains(&v.claim));
    let mut out = match settle(good.clone()) {
        Some(settled) => settled,
        None if bad.is_empty() => return None,
        None => good.into_iter().map(|v| (v, Standing::Current)).collect(),
    };
    out.extend(bad.into_iter().map(|v| (v, Standing::Misread)));
    Some(out)
}

/// Figures far larger than another of the same quantity whose quote does not write their scale:
/// "150,000 employees" read as 150,000 thousand.
fn misread(values: &[Value], claims: &[&Claim]) -> HashSet<i64> {
    let find = |id: i64| claims.iter().find(|c| c.id == id);
    values
        .iter()
        .filter(|v| {
            find(v.claim).is_some_and(|c| {
                let scale = c.scale.as_deref().unwrap_or("one");
                !scale_written(&c.quote, scale, c.value)
            })
        })
        .filter(|v| {
            values
                .iter()
                .any(|o| o.claim != v.claim && o.low > 0.0 && v.low >= MISREAD * o.low)
        })
        .map(|v| v.claim)
        .collect()
}

/// How each figure stands; None if they neither contradict each other nor differ beyond rounding.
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
    let disputed = || (0..n).filter(|i| standing[*i] == Standing::Disputed);
    if disputed().all(|i| values[i].weak) {
        for i in disputed().collect::<Vec<_>>() {
            standing[i] = Standing::Unverified;
        }
    }
    let spread = values
        .iter()
        .any(|a| values.iter().any(|b| !close(a.stated, b.stated)));
    (spread || standing.iter().any(|s| *s != Standing::Current))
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
            weak: false,
        }
    }

    fn raw(claim_id: i64) -> RawValue {
        RawValue {
            claim_id,
            high: None,
            bound: Bound::Exact,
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

    fn bound(claim_id: i64, bound: Bound) -> RawValue {
        RawValue {
            bound,
            ..raw(claim_id)
        }
    }

    #[test]
    fn bounds_and_approximations_agree_with_exact_figures_and_are_kept_for_their_span() {
        let mut claims = [
            claim(1, 250.0, "more than 250 flights", "2026-12-14"),
            claim(2, 287.0, "287 flights", "2026-12-14"),
            claim(3, 300.0, "nearly 300 flights", "2026-12-14"),
        ];
        for c in &mut claims {
            c.claim_type = "event".into();
            (c.scale, c.factor) = (None, 1.0);
        }
        let values = vec![bound(1, Bound::AtLeast), raw(2), bound(3, Bound::AtMost)];
        assert_eq!(
            standings(&claims, values),
            [(1, "current"), (2, "current"), (3, "current")]
        );
        let exact = vec![raw(1), raw(2), raw(3)];
        assert!(
            standings(&claims, exact)
                .iter()
                .all(|(_, s)| *s != "current")
        );
    }

    #[test]
    fn weak_sources_lose_to_publications_and_alone_are_unverified() {
        let mut claims = [
            claim(1, 10.0, "invested $10B", "2026-12-16"),
            claim(2, 13.0, "over $13 billion", "2026-12-17"),
        ];
        for c in &mut claims {
            c.claim_type = "result".into();
            c.weak = true;
        }
        assert_eq!(
            standings(&claims, vec![raw(1), raw(2)]),
            [(1, "unverified"), (2, "unverified")]
        );
        claims[1].weak = false;
        assert_eq!(
            standings(&claims, vec![raw(1), raw(2)]),
            [(1, "outweighed"), (2, "current")]
        );
    }

    #[test]
    fn a_figure_read_a_thousand_times_too_large_is_our_misreading() {
        let mut claims = [
            claim(
                1,
                150_000.0,
                "more than 150,000 Amazon employees",
                "2026-11-30",
            ),
            claim(
                2,
                150_000.0,
                "used by more than 150,000 Amazon employees",
                "2026-11-30",
            ),
        ];
        (claims[0].scale, claims[0].factor) = (None, 1.0);
        (claims[1].scale, claims[1].factor) = (Some("thousand".into()), 1e3);
        assert_eq!(
            standings(&claims, vec![raw(1), raw(2)]),
            [(1, "current"), (2, "misread")]
        );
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
    fn a_model_cannot_create_a_dispute_between_metrics() {
        let mut claims = [
            claim(1, 120.0, "120", "2026-01-01"),
            claim(2, 20.0, "20", "2026-01-01"),
        ];
        claims[1].metric = 2;
        assert!(standings(&claims, vec![raw(1), raw(2)]).is_empty());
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
