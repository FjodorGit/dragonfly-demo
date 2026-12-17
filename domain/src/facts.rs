//! Which claims assert the same fact. Code narrows the claims to small sets that could, by shared
//! words and figures; a model partitions each set and names whose knowledge every claim rests on;
//! code checks the answer. A claim nothing resembles is a fact of its own, without a model.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::story::content_words;
use crate::subquestions::clean;

pub const RULE_VERSION: &str = "facts/2";
/// Cosine of word vectors weighted by rarity, above which two claims could be one fact.
const MIN_SIMILARITY: f64 = 0.4;
/// Claims and facts a set may hold. The most similar pairs meet first, so what a full set
/// shuts out is the least likely to match.
pub const MAX_SET: usize = 24;
/// Figures this close, relative to the larger, can be one figure rounded.
const ROUNDING: f64 = 0.01;
const MAX_STATEMENT_CHARS: usize = 300;
const MAX_ORIGIN_CHARS: usize = 80;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Figure {
    pub metric: i64,
    /// With the scale applied.
    pub value: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Claim {
    pub id: i64,
    pub statement: String,
    #[serde(rename = "type")]
    pub claim_type: String,
    pub attributed_to: String,
    pub site: Option<String>,
    pub period: Option<String>,
    pub published: Option<String>,
    #[serde(skip)]
    pub figure: Option<Figure>,
    /// In the company's own report.
    #[serde(skip)]
    pub own_report: bool,
}

/// A fact already stored.
#[derive(Debug, Clone, Serialize)]
pub struct Known {
    pub id: i64,
    pub statement: String,
    #[serde(skip)]
    pub figure: Option<Figure>,
}

/// Claims, and stored facts, that could be the same.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Set<'a> {
    pub facts: Vec<&'a Known>,
    pub claims: Vec<&'a Claim>,
}

impl Set<'_> {
    pub fn size(&self) -> usize {
        self.facts.len() + self.claims.len()
    }

    /// Nothing to decide: one claim and no fact it could be.
    pub fn is_alone(&self) -> bool {
        self.size() == 1
    }
}

/// Splits the claims into disjoint sets; only members of one set can be the same fact.
pub fn candidates<'a>(claims: &'a [Claim], known: &'a [Known]) -> Vec<Set<'a>> {
    let texts = claims
        .iter()
        .map(|c| c.statement.as_str())
        .chain(known.iter().map(|k| k.statement.as_str()));
    let vectors = weigh(texts.map(content_words).collect());
    let figures: Vec<Option<Figure>> = claims
        .iter()
        .map(|c| c.figure)
        .chain(known.iter().map(|k| k.figure))
        .collect();

    let mut pairs = Vec::new();
    for a in 0..claims.len() {
        for b in a + 1..vectors.len() {
            let similar = cosine(&vectors[a], &vectors[b]);
            let same_figure = matches!((figures[a], figures[b]), (Some(x), Some(y)) if same(x, y));
            let score = similar + f64::from(u8::from(same_figure));
            if score >= MIN_SIMILARITY {
                pairs.push((score, a, b));
            }
        }
    }
    pairs.sort_by(|x, y| y.0.total_cmp(&x.0).then((x.1, x.2).cmp(&(y.1, y.2))));

    let mut set_of: Vec<usize> = (0..vectors.len()).collect();
    let mut members: Vec<Vec<usize>> = (0..vectors.len()).map(|i| vec![i]).collect();
    for (_, a, b) in pairs {
        let (a, b) = (set_of[a], set_of[b]);
        if a != b && members[a].len() + members[b].len() <= MAX_SET {
            let moved = std::mem::take(&mut members[b]);
            for i in &moved {
                set_of[*i] = a;
            }
            members[a].extend(moved);
        }
    }
    members
        .into_iter()
        .map(|mut m| {
            m.sort_unstable();
            let (c, k): (Vec<usize>, Vec<usize>) = m.into_iter().partition(|i| *i < claims.len());
            Set {
                claims: c.into_iter().map(|i| &claims[i]).collect(),
                facts: k.into_iter().map(|i| &known[i - claims.len()]).collect(),
            }
        })
        .filter(|s| !s.claims.is_empty())
        .collect()
}

/// Unit vectors over the words, rare ones weighing more.
fn weigh(texts: Vec<Vec<String>>) -> Vec<HashMap<String, f64>> {
    let mut seen_in: HashMap<String, usize> = HashMap::new();
    for w in texts.iter().flatten() {
        *seen_in.entry(w.clone()).or_default() += 1;
    }
    let n = texts.len() as f64;
    texts
        .into_iter()
        .map(|words| {
            let mut v: HashMap<String, f64> = words
                .into_iter()
                .map(|w| {
                    let idf = (1.0 + n / seen_in[&w] as f64).ln();
                    (w, idf)
                })
                .collect();
            let norm = v.values().map(|x| x * x).sum::<f64>().sqrt();
            v.values_mut().for_each(|x| *x /= norm);
            v
        })
        .collect()
}

fn cosine(a: &HashMap<String, f64>, b: &HashMap<String, f64>) -> f64 {
    let (a, b) = if a.len() < b.len() { (a, b) } else { (b, a) };
    a.iter().filter_map(|(w, x)| Some(x * b.get(w)?)).sum()
}

fn same(a: Figure, b: Figure) -> bool {
    a.metric == b.metric && close(a.value, b.value)
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= ROUNDING * a.abs().max(b.abs())
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RawFacts {
    pub facts: Vec<RawFact>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RawFact {
    /// The stored fact the claims assert; null for a new one.
    pub fact_id: Option<i64>,
    pub statement: String,
    pub claims: Vec<RawMember>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RawMember {
    pub claim_id: i64,
    pub origin: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Fact {
    /// None for a new fact.
    pub id: Option<i64>,
    pub statement: String,
    pub members: Vec<Member>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Member {
    pub claim: i64,
    pub origin: String,
}

impl Fact {
    pub fn alone(claim: &Claim, company: &str) -> Fact {
        Fact {
            id: None,
            statement: claim.statement.clone(),
            members: vec![Member {
                claim: claim.id,
                origin: origin(claim, &claim.attributed_to, company),
            }],
        }
    }

    pub fn origins(&self) -> usize {
        self.members
            .iter()
            .map(|m| m.origin.to_lowercase())
            .collect::<HashSet<_>>()
            .len()
    }
}

fn origin(claim: &Claim, named: &str, company: &str) -> String {
    let named = clean(named, MAX_ORIGIN_CHARS);
    if claim.own_report {
        company.to_string()
    } else if named.is_empty() {
        clean(&claim.attributed_to, MAX_ORIGIN_CHARS)
    } else {
        named
    }
}

#[derive(Debug, Default)]
pub struct Checked {
    pub facts: Vec<Fact>,
    /// Claims the answer left out; offered again next time.
    pub missing: Vec<i64>,
    pub rejected: Vec<String>,
}

/// Every claim ends up in at most one fact, only with claims of its own set, and never with one
/// that gives the same metric another value.
pub fn validate(raw: &RawFacts, sets: &[&Set<'_>], company: &str) -> Checked {
    let mut out = Checked::default();
    let mut set_of_claim = HashMap::new();
    let mut set_of_fact = HashMap::new();
    for (n, s) in sets.iter().enumerate() {
        set_of_claim.extend(s.claims.iter().map(|c| (c.id, (n, *c))));
        set_of_fact.extend(s.facts.iter().map(|f| (f.id, (n, *f))));
    }

    let mut placed = HashSet::new();
    for f in &raw.facts {
        let known = match f.fact_id.map(|id| set_of_fact.get(&id).ok_or(id)) {
            Some(Err(id)) => {
                out.rejected
                    .push(format!("unknown fact {id}; taken as new"));
                None
            }
            Some(Ok(k)) => Some(*k),
            None => None,
        };
        // By set: an answer may not join claims code saw no resemblance between.
        let mut by_set: BTreeMap<usize, Vec<(&Claim, &str)>> = BTreeMap::new();
        for m in &f.claims {
            match set_of_claim.get(&m.claim_id) {
                None => out.rejected.push(format!("unknown claim {}", m.claim_id)),
                Some(_) if !placed.insert(m.claim_id) => out
                    .rejected
                    .push(format!("claim {}: in two facts", m.claim_id)),
                Some((n, c)) => by_set.entry(*n).or_default().push((c, &m.origin)),
            }
        }
        if by_set.len() > 1 {
            out.rejected
                .push(format!("split over sets: {}", clean(&f.statement, 100)));
        }
        for (n, members) in by_set {
            let known = known.filter(|(k, _)| *k == n).map(|(_, k)| k);
            place(&mut out, f, known, members, company);
        }
    }
    out.missing = sets
        .iter()
        .flat_map(|s| &s.claims)
        .map(|c| c.id)
        .filter(|id| !placed.contains(id))
        .collect();
    out
}

fn place(
    out: &mut Checked,
    raw: &RawFact,
    known: Option<&Known>,
    members: Vec<(&Claim, &str)>,
    company: &str,
) {
    let stored = known.and_then(|k| k.figure);
    let given: Vec<Figure> = members.iter().filter_map(|(c, _)| c.figure).collect();
    let mut kept = Vec::new();
    for (c, named) in members {
        if let Some(f) = c.figure {
            let agreed = stored
                .filter(|s| s.metric == f.metric)
                .map_or_else(|| agreed(&given, f.metric), |s| s.value);
            if !close(agreed, f.value) {
                out.rejected
                    .push(format!("claim {}: {} is not {agreed}", c.id, f.value));
                let mut alone = Fact::alone(c, company);
                alone.members[0].origin = origin(c, named, company);
                out.facts.push(alone);
                continue;
            }
        }
        kept.push((c, named));
    }
    let Some((first, _)) = kept.first() else {
        return;
    };
    let statement = clean(&raw.statement, MAX_STATEMENT_CHARS);
    let fact = Fact {
        id: known.map(|k| k.id),
        statement: match known {
            Some(k) => k.statement.clone(),
            // One claim needs no new wording.
            None if kept.len() == 1 || statement.is_empty() => first.statement.clone(),
            None => statement,
        },
        members: kept
            .iter()
            .map(|(c, named)| Member {
                claim: c.id,
                origin: origin(c, named, company),
            })
            .collect(),
    };
    // Two answers for one stored fact are one fact.
    match out
        .facts
        .iter_mut()
        .find(|f| f.id.is_some() && f.id == fact.id)
    {
        Some(f) => f.members.extend(fact.members),
        None => out.facts.push(fact),
    }
}

/// The value of a metric most figures are close to, the earliest if tied: one misread figure
/// must not decide.
fn agreed(figures: &[Figure], metric: i64) -> f64 {
    let values: Vec<f64> = figures
        .iter()
        .filter(|f| f.metric == metric)
        .map(|f| f.value)
        .collect();
    let support = |v: f64| values.iter().filter(|x| close(v, **x)).count();
    let mut best = values[0];
    for v in &values {
        if support(*v) > support(best) {
            best = *v;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claim(id: i64, statement: &str, figure: Option<(i64, f64)>) -> Claim {
        Claim {
            id,
            statement: statement.into(),
            claim_type: "result".into(),
            attributed_to: "someone".into(),
            site: None,
            period: None,
            published: None,
            figure: figure.map(|(metric, value)| Figure { metric, value }),
            own_report: false,
        }
    }

    fn raw(fact_id: Option<i64>, claims: &[(i64, &str)]) -> RawFact {
        RawFact {
            fact_id,
            statement: "As the model words it".into(),
            claims: claims
                .iter()
                .map(|(claim_id, origin)| RawMember {
                    claim_id: *claim_id,
                    origin: origin.to_string(),
                })
                .collect(),
        }
    }

    #[test]
    fn similar_words_or_the_same_figure_make_a_set() {
        let claims = [
            claim(
                1,
                "Azure revenue grew 48% in the first quarter",
                Some((1, 48.0)),
            ),
            claim(
                2,
                "Microsoft's cloud unit expanded by almost half",
                Some((1, 48.2)),
            ),
            claim(3, "IndiGo canceled 250 flights after the outage", None),
            claim(4, "After the outage, IndiGo canceled 287 flights", None),
            claim(5, "Xbox consoles became more expensive", Some((1, 12.0))),
        ];
        let known = [Known {
            id: 9,
            statement: "Xbox consoles became more expensive in 2026".into(),
            figure: None,
        }];
        let sets = candidates(&claims, &known);
        let ids: Vec<(Vec<i64>, Vec<i64>)> = sets
            .iter()
            .map(|s| {
                (
                    s.claims.iter().map(|c| c.id).collect(),
                    s.facts.iter().map(|f| f.id).collect(),
                )
            })
            .collect();
        assert_eq!(
            ids,
            [
                (vec![1, 2], vec![]),
                (vec![3, 4], vec![]),
                (vec![5], vec![9])
            ]
        );
        assert!(sets.iter().all(|s| !s.is_alone()));
    }

    #[test]
    fn sets_stay_small() {
        let claims: Vec<Claim> = (0..60)
            .map(|i| claim(i, "The Azure outage hit customers", None))
            .collect();
        let sets = candidates(&claims, &[]);
        assert!(sets.iter().all(|s| s.size() <= MAX_SET));
        assert_eq!(sets.iter().map(|s| s.claims.len()).sum::<usize>(), 60);
    }

    #[test]
    fn one_misread_figure_does_not_decide() {
        let f = |value| Figure { metric: 1, value };
        assert_eq!(agreed(&[f(51e6), f(51_000.0), f(51_264.0)], 1), 51_000.0);
        assert_eq!(agreed(&[f(250.0), f(287.0)], 1), 250.0);
    }

    #[test]
    fn answers_are_checked_per_set_and_figure() {
        let mut own = claim(1, "a", Some((1, 48.0)));
        own.own_report = true;
        let claims = [
            own,
            claim(2, "b", Some((1, 48.0))),
            claim(3, "c", Some((1, 43.0))),
            claim(4, "d", None),
            claim(5, "e", None),
        ];
        let known = [Known {
            id: 9,
            statement: "stored".into(),
            figure: None,
        }];
        let one = Set {
            claims: claims[..3].iter().collect(),
            facts: vec![],
        };
        let two = Set {
            claims: claims[3..].iter().collect(),
            facts: vec![&known[0]],
        };
        let answer = RawFacts {
            facts: vec![
                raw(
                    None,
                    &[
                        (1, "its filing"),
                        (2, "Microsoft"),
                        (3, "Microsoft"),
                        (77, "x"),
                    ],
                ),
                raw(Some(9), &[(4, " "), (2, "again")]),
            ],
        };
        let c = validate(&answer, &[&one, &two], "Microsoft");
        assert_eq!(c.missing, vec![5]);
        assert_eq!(c.facts.len(), 3);
        let of = |claim| {
            c.facts
                .iter()
                .find(|f| f.members.iter().any(|m| m.claim == claim))
                .unwrap()
        };
        assert_eq!((of(1).members.len(), of(1).origins()), (2, 1));
        assert_eq!(of(1).statement, "As the model words it");
        assert_eq!(of(3).statement, "c");
        assert_eq!((of(4).id, of(4).statement.as_str()), (Some(9), "stored"));
        assert_eq!(of(4).members[0].origin, "someone");
        assert_eq!(c.rejected.len(), 3);
    }
}
