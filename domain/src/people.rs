//! Which stored people are the same person, and the name news uses for them. A model
//! proposes groups; code accepts a group only if every pair shares a surname.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::entity::Relation;
use crate::selection::clean_text;

pub const MAX_SEARCH_NAME_WORDS: usize = 4;
const SUFFIXES: [&str; 6] = ["jr", "sr", "ii", "iii", "iv", "phd"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Person {
    pub id: i64,
    pub relation: Relation,
    pub name: String,
    /// Other spellings: the name as filed, earlier aliases.
    pub aliases: Vec<String>,
    pub title: Option<String>,
    pub origin: String,
    pub sitelinks: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawResolution {
    pub groups: Vec<RawGroup>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawGroup {
    pub entity_ids: Vec<i64>,
    pub search_name: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Group {
    /// The entity that stays: the most widely covered one.
    pub keep: i64,
    /// Duplicates merged into `keep` and deleted.
    pub merge: Vec<i64>,
    pub search_name: String,
    /// Every spelling of every member.
    pub aliases: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Resolution {
    pub groups: Vec<Group>,
    pub rejected: Vec<String>,
}

pub fn validate(raw: &RawResolution, people: &[Person]) -> Resolution {
    let by_id: HashMap<i64, &Person> = people.iter().map(|p| (p.id, p)).collect();
    let mut used = HashSet::new();
    let mut out = Resolution::default();
    for g in &raw.groups {
        let mut members: Vec<&Person> = Vec::new();
        for id in &g.entity_ids {
            match by_id.get(id) {
                Some(p) if used.insert(*id) => members.push(p),
                Some(_) => out.rejected.push(format!("{id} is in two groups")),
                None => out.rejected.push(format!("unknown id {id}")),
            }
        }
        // One person can hold two roles (CEO and director); each role stays its own entity.
        let mut roles: Vec<Relation> = members.iter().map(|p| p.relation).collect();
        roles.sort_by_key(|r| r.as_str());
        roles.dedup();
        for role in roles {
            let same_role: Vec<&Person> = members
                .iter()
                .copied()
                .filter(|p| p.relation == role)
                .collect();
            accept(&same_role, &g.search_name, &mut used, &mut out);
        }
    }
    out
}

fn accept(members: &[&Person], search_name: &str, used: &mut HashSet<i64>, out: &mut Resolution) {
    let Some(first) = members.first() else {
        return;
    };
    if let Err(why) = check(members, search_name) {
        out.rejected
            .push(format!("{:?} as {search_name:?}: {why}", names(members)));
        for m in members {
            used.remove(&m.id);
        }
        return;
    }
    let keep = members
        .iter()
        .max_by_key(|p| (p.sitelinks, p.origin == "wikidata", -p.id))
        .map_or(first.id, |p| p.id);
    let mut aliases: Vec<String> = members
        .iter()
        .flat_map(|p| std::iter::once(&p.name).chain(&p.aliases))
        .cloned()
        .collect();
    aliases.sort();
    aliases.dedup();
    out.groups.push(Group {
        keep,
        merge: members
            .iter()
            .map(|p| p.id)
            .filter(|id| *id != keep)
            .collect(),
        search_name: clean_text(search_name).unwrap_or_default(),
        aliases,
    });
}

fn check(members: &[&Person], search_name: &str) -> Result<(), &'static str> {
    for (i, a) in members.iter().enumerate() {
        for b in &members[i + 1..] {
            if !share_surname(a, b) {
                return Err("members share no surname");
            }
        }
    }
    let search = clean_text(search_name)?;
    let words = tokens(&search);
    if words.is_empty() || words.len() > MAX_SEARCH_NAME_WORDS {
        return Err("search name must have 1 to 4 words");
    }
    let surname = words.last().expect("not empty");
    if !members.iter().any(|p| spellings(p).contains(surname)) {
        return Err("search name's surname is not among the names");
    }
    Ok(())
}

/// The surname (last word of the display name) of one appears among the other's spellings.
/// Either direction, since a display name built from a filing can misplace a compound
/// surname ("Sibio Carmine Di").
fn share_surname(a: &Person, b: &Person) -> bool {
    let surname = |p: &Person| tokens(&p.name).pop().filter(|w| w.chars().count() > 1);
    let has =
        |p: &Person, other: &Person| surname(p).is_some_and(|s| spellings(other).contains(&s));
    has(a, b) || has(b, a)
}

fn spellings(p: &Person) -> HashSet<String> {
    p.aliases
        .iter()
        .chain(std::iter::once(&p.name))
        .flat_map(|n| tokens(n))
        .collect()
}

fn tokens(name: &str) -> Vec<String> {
    name.split(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '-'))
        .map(|w| w.trim_matches(|c| c == '\'' || c == '-').to_lowercase())
        .filter(|w| !w.is_empty() && !SUFFIXES.contains(&w.as_str()))
        .collect()
}

fn names<'a>(members: &[&'a Person]) -> Vec<&'a str> {
    members.iter().map(|p| p.name.as_str()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person(id: i64, name: &str, filed: &str, origin: &str, sitelinks: u32) -> Person {
        Person {
            id,
            relation: Relation::BoardMember,
            name: name.into(),
            aliases: if filed.is_empty() {
                vec![]
            } else {
                vec![filed.into()]
            },
            title: None,
            origin: origin.into(),
            sitelinks,
        }
    }

    fn group(ids: &[i64], search_name: &str) -> RawGroup {
        RawGroup {
            entity_ids: ids.to_vec(),
            search_name: search_name.into(),
            reason: String::new(),
        }
    }

    fn people() -> Vec<Person> {
        vec![
            person(14, "Charlie Scharf", "", "wikidata", 12),
            person(89, "Charles W. Scharf", "SCHARF CHARLES W", "filing", 0),
            person(93, "Sibio Carmine Di", "Di Sibio Carmine", "filing", 0),
            person(83, "Amy Hood", "Hood Amy", "filing", 0),
            person(86, "Amy Coleman", "Coleman Amy", "filing", 0),
            person(84, "Bradford L. Smith", "SMITH BRADFORD L", "filing", 0),
        ]
    }

    #[test]
    fn merges_nicknames_into_the_covered_entity() {
        let raw = RawResolution {
            groups: vec![
                group(&[89, 14], "Charlie Scharf"),
                group(&[84], "Brad Smith"),
                group(&[93], "Carmine Di Sibio"),
            ],
        };
        let r = validate(&raw, &people());
        assert_eq!(r.rejected, Vec::<String>::new());
        assert_eq!(
            (r.groups[0].keep, r.groups[0].merge.clone()),
            (14, vec![89])
        );
        assert!(
            r.groups[0]
                .aliases
                .contains(&"SCHARF CHARLES W".to_string())
        );
        assert_eq!(r.groups[1].search_name, "Brad Smith");
        assert_eq!(r.groups[2].search_name, "Carmine Di Sibio");
    }

    #[test]
    fn one_person_in_two_roles_keeps_both_entities() {
        let mut ceo = person(81, "Satya Nadella", "Nadella Satya", "wikidata", 50);
        ceo.relation = Relation::Executive;
        let director = person(82, "Satya Nadella", "", "wikidata", 50);
        let raw = RawResolution {
            groups: vec![group(&[81, 82], "Satya Nadella")],
        };
        let r = validate(&raw, &[ceo, director]);
        assert_eq!(r.rejected, Vec::<String>::new());
        let kept: Vec<(i64, usize)> = r.groups.iter().map(|g| (g.keep, g.merge.len())).collect();
        assert_eq!(kept, [(82, 0), (81, 0)]);
    }

    #[test]
    fn rejects_groups_without_a_shared_surname_or_with_a_foreign_search_name() {
        let raw = RawResolution {
            groups: vec![
                group(&[83, 86], "Amy Hood"),
                group(&[84], "Brad Jones"),
                group(&[999], "Nobody"),
            ],
        };
        let r = validate(&raw, &people());
        assert!(r.groups.is_empty());
        assert_eq!(r.rejected.len(), 3);
    }
}
