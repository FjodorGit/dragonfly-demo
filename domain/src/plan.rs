//! Which phrases go to which entry point. Rules per relation, with a hard cap so
//! rate-limited entry points stay usable. Candidates arrive in priority order:
//! ranked by popularity (`ranked`) or chosen by a model (`selection`).

use crate::entity::{RelatedEntity, Relation};
use crate::lead::EntryPoint;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedQuery {
    pub entry_point: EntryPoint,
    pub phrase: String,
    /// The related entity the phrase came from; None for the company itself.
    pub entity: Option<(Relation, String)>,
}

/// A related entity worth searching for, in priority order.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Candidate {
    pub relation: Relation,
    pub name: String,
    /// Search phrase when it differs from the default for the relation.
    pub phrase: Option<String>,
}

struct Rule {
    relation: Relation,
    max: usize,
    entry_points: &'static [EntryPoint],
}

const COMPANY: &[EntryPoint] = &[
    EntryPoint::EdgarFullText,
    EntryPoint::Gdelt,
    EntryPoint::GoogleNews,
    EntryPoint::HackerNews,
    EntryPoint::Bluesky,
];

const RULES: &[Rule] = &[
    Rule {
        relation: Relation::Subsidiary,
        max: 10,
        entry_points: &[
            EntryPoint::EdgarFullText,
            EntryPoint::GoogleNews,
            EntryPoint::HackerNews,
        ],
    },
    Rule {
        relation: Relation::Product,
        max: 10,
        entry_points: &[
            EntryPoint::GoogleNews,
            EntryPoint::HackerNews,
            EntryPoint::Bluesky,
        ],
    },
    Rule {
        relation: Relation::Executive,
        max: 3,
        entry_points: &[EntryPoint::GoogleNews],
    },
    Rule {
        relation: Relation::Competitor,
        max: 5,
        entry_points: &[EntryPoint::GoogleNews, EntryPoint::HackerNews],
    },
    Rule {
        relation: Relation::Partner,
        max: 5,
        entry_points: &[EntryPoint::GoogleNews, EntryPoint::EdgarFullText],
    },
];

/// A stored related entity, as the default ranking sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Known {
    pub relation: Relation,
    pub name: String,
    pub sitelinks: u32,
    /// Job title for executives.
    pub title: Option<String>,
    /// Named in a dated filing (10-K, Form 3/4), not only in Wikidata.
    pub from_filing: bool,
    /// The form news uses, when it differs from `name`.
    pub search_name: Option<String>,
}

impl From<&RelatedEntity> for Known {
    fn from(r: &RelatedEntity) -> Self {
        Known {
            relation: r.relation,
            name: r.name.clone(),
            sitelinks: r.sitelinks,
            title: None,
            from_filing: false,
            search_name: None,
        }
    }
}

/// Without a model: executives by role, everything else most widely covered first.
/// Once filings name the executives, Wikidata-only ones are treated as former.
pub fn ranked(known: &[Known]) -> Vec<Candidate> {
    let filed_executives = known
        .iter()
        .any(|k| k.relation == Relation::Executive && k.from_filing);
    let mut kept: Vec<&Known> = known
        .iter()
        .filter(|k| !(filed_executives && k.relation == Relation::Executive && !k.from_filing))
        .collect();
    kept.sort_by(|a, b| {
        role_rank(a)
            .cmp(&role_rank(b))
            .then_with(|| b.sitelinks.cmp(&a.sitelinks))
            .then_with(|| a.name.cmp(&b.name))
    });
    kept.into_iter()
        .map(|k| Candidate {
            relation: k.relation,
            name: k.name.clone(),
            phrase: k.search_name.clone(),
        })
        .collect()
}

fn role_rank(k: &Known) -> u8 {
    if k.relation != Relation::Executive {
        return 0;
    }
    let Some(title) = k.title.as_deref() else {
        return 5;
    };
    let t = title.to_lowercase();
    let has = |w: &str| t.split(|c: char| !c.is_alphanumeric()).any(|x| x == w);
    if t.contains("chief executive") || has("ceo") {
        0
    } else if t.contains("chair") {
        1
    } else if t.contains("chief financial") || has("cfo") {
        2
    } else if t.contains("chief operating") || has("coo") || has("president") {
        3
    } else {
        4
    }
}

pub fn plan(company: &str, cik: Option<u64>, candidates: &[Candidate]) -> Vec<PlannedQuery> {
    let mut out = Vec::new();
    if let Some(cik) = cik {
        out.push(PlannedQuery {
            entry_point: EntryPoint::EdgarSubmissions,
            phrase: cik.to_string(),
            entity: None,
        });
    }
    for &entry_point in COMPANY {
        out.push(PlannedQuery {
            entry_point,
            phrase: company.to_string(),
            entity: None,
        });
    }
    for rule in RULES {
        let chosen = candidates
            .iter()
            .filter(|c| c.relation == rule.relation)
            .take(rule.max);
        for c in chosen {
            let phrase = match &c.phrase {
                Some(p) => require_company(company, c.relation, p),
                None => default_phrase(company, c),
            };
            for &entry_point in rule.entry_points {
                out.push(PlannedQuery {
                    entry_point,
                    phrase: phrase.clone(),
                    entity: Some((c.relation, c.name.clone())),
                });
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|q| seen.insert((q.entry_point, q.phrase.clone())));
    out
}

/// Product and competitor names are often common words or other companies' names,
/// so by default they must appear together with the company name (not next to it).
fn default_phrase(company: &str, c: &Candidate) -> String {
    let qualify = matches!(
        c.relation,
        Relation::Product | Relation::Competitor | Relation::Partner
    );
    if qualify && !c.name.to_lowercase().contains(&company.to_lowercase()) {
        crate::lead::join_terms(&[company, &c.name])
    } else {
        c.name.clone()
    }
}

/// Competitors and partners are other companies: alone, their name finds their own news.
/// Whatever phrase was chosen, the company must appear too.
fn require_company(company: &str, relation: Relation, phrase: &str) -> String {
    let other_company = matches!(relation, Relation::Competitor | Relation::Partner);
    if other_company && !phrase.to_lowercase().contains(&company.to_lowercase()) {
        crate::lead::join_terms(&[company, phrase])
    } else {
        phrase.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::{CompanyProfile, RelatedEntity};

    fn related(name: &str, relation: Relation, sitelinks: u32) -> RelatedEntity {
        RelatedEntity {
            name: name.into(),
            relation,
            wikidata_id: None,
            description: None,
            sitelinks,
        }
    }

    fn profile() -> CompanyProfile {
        CompanyProfile {
            name: "Microsoft".into(),
            cik: Some(789019),
            related: vec![
                related("Azure", Relation::Product, 50),
                related("Microsoft Teams", Relation::Product, 40),
                related("GitHub", Relation::Subsidiary, 60),
                related("Satya Nadella", Relation::Executive, 70),
                related("Bill Gates", Relation::Founder, 100),
            ],
            ..Default::default()
        }
    }

    fn run(p: &CompanyProfile) -> Vec<PlannedQuery> {
        let known: Vec<Known> = p.related.iter().map(Known::from).collect();
        plan(&p.name, p.cik, &ranked(&known))
    }

    fn executive(name: &str, title: Option<&str>, from_filing: bool) -> Known {
        Known {
            relation: Relation::Executive,
            name: name.into(),
            sitelinks: 0,
            title: title.map(Into::into),
            from_filing,
            search_name: None,
        }
    }

    #[test]
    fn filed_executives_replace_wikidata_ones_and_rank_by_role() {
        let mut stale = executive("Former Manager", None, false);
        stale.sitelinks = 90;
        let known = [
            stale,
            executive("Kevan Parekh", Some("Senior Vice President, CFO"), true),
            executive("Timothy D. Cook", Some("Executive Chair"), true),
            executive("John Ternus", Some("CEO"), true),
            executive("Deirdre O'Brien", Some("Senior Vice President"), true),
        ];
        let names: Vec<String> = ranked(&known).into_iter().map(|c| c.name).collect();
        assert_eq!(
            names,
            [
                "John Ternus",
                "Timothy D. Cook",
                "Kevan Parekh",
                "Deirdre O'Brien"
            ]
        );
    }

    fn phrases(p: &[PlannedQuery], ep: EntryPoint) -> Vec<&str> {
        p.iter()
            .filter(|q| q.entry_point == ep)
            .map(|q| q.phrase.as_str())
            .collect()
    }

    #[test]
    fn company_goes_everywhere_and_cik_to_submissions() {
        let p = run(&profile());
        assert_eq!(phrases(&p, EntryPoint::EdgarSubmissions), ["789019"]);
        for ep in COMPANY {
            assert!(phrases(&p, *ep).contains(&"Microsoft"));
        }
        assert_eq!(phrases(&p, EntryPoint::Gdelt), ["Microsoft"]);
    }

    #[test]
    fn products_are_qualified_and_founders_skipped() {
        let p = run(&profile());
        let hn = phrases(&p, EntryPoint::HackerNews);
        assert!(hn.contains(&"Microsoft + Azure"));
        assert!(hn.contains(&"Microsoft Teams"));
        assert!(hn.contains(&"GitHub"));
        assert!(!p.iter().any(|q| q.phrase == "Bill Gates"));
    }

    #[test]
    fn caps_keep_the_most_covered() {
        let mut profile = profile();
        profile.related = (0..30)
            .map(|i| related(&format!("P{i}"), Relation::Product, i))
            .collect();
        let p = run(&profile);
        let bsky = phrases(&p, EntryPoint::Bluesky);
        assert_eq!(bsky.len(), 1 + 10);
        assert!(bsky.contains(&"Microsoft + P29"));
        assert!(!bsky.contains(&"Microsoft + P19"));
    }

    #[test]
    fn chosen_phrase_and_order_win() {
        let candidates = [
            Candidate {
                relation: Relation::Product,
                name: "Copilot".into(),
                phrase: Some("Microsoft 365 Copilot".into()),
            },
            Candidate {
                relation: Relation::Competitor,
                name: "Anthropic".into(),
                phrase: None,
            },
        ];
        let p = plan("Microsoft", None, &candidates);
        assert!(phrases(&p, EntryPoint::Bluesky).contains(&"Microsoft 365 Copilot"));
        assert!(phrases(&p, EntryPoint::GoogleNews).contains(&"Microsoft + Anthropic"));
    }

    #[test]
    fn a_chosen_competitor_phrase_still_requires_the_company() {
        let candidates = [Candidate {
            relation: Relation::Competitor,
            name: "Alphabet".into(),
            phrase: Some("Google".into()),
        }];
        let p = plan("Microsoft", None, &candidates);
        assert_eq!(
            phrases(&p, EntryPoint::GoogleNews)[1..],
            ["Microsoft + Google"]
        );
    }
}
