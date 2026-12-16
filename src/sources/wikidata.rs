//! Company profile from Wikidata: entity search plus SPARQL. No key.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

use domain::entity::{CompanyProfile, RelatedEntity, Relation};
use serde::Deserialize;
use url::Url;

use super::http::{Http, Pacer, Result, SourceError};

const API_URL: &str = "https://www.wikidata.org/w/api.php";
const SPARQL_URL: &str = "https://query.wikidata.org/sparql";
const CANDIDATES: usize = 10;
const BUSINESS_CLASSES: &str = "wd:Q4830453 wd:Q6881511 wd:Q891723";

pub struct Wikidata {
    http: Http,
    pacer: Pacer,
}

impl Wikidata {
    pub fn new(http: Http) -> Self {
        Wikidata {
            http,
            pacer: Pacer::new(Duration::from_secs(1)),
        }
    }

    /// None when no company matches the name.
    pub async fn resolve(&self, name: &str) -> Result<Option<CompanyProfile>> {
        let candidates = self.search(name).await?;
        if candidates.is_empty() {
            return Ok(None);
        }
        let businesses = self.sparql(&business_query(&candidates)).await?;
        let Some(qid) = pick_business(&candidates, &businesses)? else {
            return Ok(None);
        };
        let body = self.sparql(&profile_query(&qid)).await?;
        parse_profile(&qid, &body).map(Some)
    }

    async fn search(&self, name: &str) -> Result<Vec<String>> {
        let params = [
            ("action", "wbsearchentities"),
            ("search", name),
            ("language", "en"),
            ("type", "item"),
            ("limit", &CANDIDATES.to_string()),
            ("format", "json"),
        ];
        self.pacer.wait().await;
        let body = self
            .http
            .text(self.http.get(API_URL).query(&params))
            .await?;
        parse_search(&body)
    }

    async fn sparql(&self, query: &str) -> Result<String> {
        self.pacer.wait().await;
        let request = self
            .http
            .get(SPARQL_URL)
            .query(&[("query", query), ("format", "json")]);
        self.http.text(request).await
    }
}

#[derive(Deserialize)]
struct SearchResponse {
    search: Vec<SearchHit>,
}

#[derive(Deserialize)]
struct SearchHit {
    id: String,
}

#[derive(Deserialize)]
struct SparqlResponse {
    results: SparqlResults,
}

#[derive(Deserialize)]
struct SparqlResults {
    bindings: Vec<Row>,
}

#[derive(Deserialize)]
struct Row {
    rel: Option<Term>,
    item: Option<Term>,
    label: Option<Term>,
    sitelinks: Option<Term>,
    desc: Option<Term>,
}

#[derive(Deserialize)]
struct Term {
    value: String,
}

fn sparql_rows(body: &str) -> Result<Vec<Row>> {
    let response: SparqlResponse =
        serde_json::from_str(body).map_err(|e| SourceError::parse(SPARQL_URL, e))?;
    Ok(response.results.bindings)
}

/// Candidate QIDs in search order.
pub fn parse_search(body: &str) -> Result<Vec<String>> {
    let response: SearchResponse =
        serde_json::from_str(body).map_err(|e| SourceError::parse(API_URL, e))?;
    Ok(response.search.into_iter().map(|h| h.id).collect())
}

fn business_query(candidates: &[String]) -> String {
    let items: Vec<String> = candidates.iter().map(|q| format!("wd:{q}")).collect();
    format!(
        "SELECT DISTINCT ?item WHERE {{ VALUES ?item {{ {} }} VALUES ?class {{ {BUSINESS_CLASSES} }} \
         ?item wdt:P31/wdt:P279* ?class }}",
        items.join(" ")
    )
}

/// First candidate, in search order, that the SPARQL result confirms as a business.
pub fn pick_business(candidates: &[String], body: &str) -> Result<Option<String>> {
    let confirmed: HashSet<String> = sparql_rows(body)?
        .into_iter()
        .filter_map(|r| r.item)
        .map(|t| qid_of(&t.value).to_string())
        .collect();
    Ok(candidates
        .iter()
        .find(|q| confirmed.contains(q.as_str()))
        .cloned())
}

fn profile_query(qid: &str) -> String {
    format!(
        r#"SELECT ?rel ?item ?label ?sitelinks ?desc WHERE {{
  BIND(wd:{qid} AS ?c)
  {{ BIND("label" AS ?rel) ?c rdfs:label ?label . FILTER(LANG(?label) = "en") }}
  UNION {{ BIND("alias" AS ?rel) ?c skos:altLabel ?label . FILTER(LANG(?label) = "en") }}
  UNION {{ BIND("website" AS ?rel) ?c wdt:P856 ?u . BIND(STR(?u) AS ?label) }}
  UNION {{
    BIND("ticker" AS ?rel)
    ?c p:P414 ?ex . ?ex pq:P249 ?label .
    FILTER NOT EXISTS {{ ?ex pq:P582 [] }}
  }}
  UNION {{
    VALUES (?rel ?p ?ps) {{
      ("product" p:P1056 ps:P1056) ("subsidiary" p:P355 ps:P355) ("parent" p:P749 ps:P749)
      ("executive" p:P169 ps:P169) ("executive" p:P1037 ps:P1037)
      ("board_member" p:P3320 ps:P3320) ("founder" p:P112 ps:P112) ("industry" p:P452 ps:P452)
    }}
    ?c ?p ?st . ?st ?ps ?item .
    FILTER NOT EXISTS {{ ?st pq:P582 [] }}
    FILTER(?rel IN ("founder", "industry") || NOT EXISTS {{ ?st wikibase:rank wikibase:DeprecatedRank }})
    FILTER(?rel != "product" || NOT EXISTS {{ ?item wdt:P2669 [] }})
    FILTER(?rel NOT IN ("subsidiary", "parent") || NOT EXISTS {{ ?item wdt:P576 [] }})
    ?item rdfs:label ?label . FILTER(LANG(?label) = "en")
    ?item wikibase:sitelinks ?sitelinks .
    OPTIONAL {{ ?item schema:description ?desc FILTER(LANG(?desc) = "en") }}
  }}
}}"#
    )
}

fn qid_of(uri: &str) -> &str {
    uri.rsplit('/').next().unwrap_or(uri)
}

fn relation_of(rel: &str) -> Option<Relation> {
    Some(match rel {
        "product" => Relation::Product,
        "subsidiary" => Relation::Subsidiary,
        "parent" => Relation::Parent,
        "executive" => Relation::Executive,
        "board_member" => Relation::BoardMember,
        "founder" => Relation::Founder,
        "industry" => Relation::Industry,
        _ => return None,
    })
}

pub fn parse_profile(qid: &str, body: &str) -> Result<CompanyProfile> {
    let mut profile = CompanyProfile {
        wikidata_id: Some(qid.to_string()),
        ..Default::default()
    };
    let mut related_at: HashMap<(Relation, String), usize> = HashMap::new();
    for row in sparql_rows(body)? {
        let (Some(rel), Some(label)) = (row.rel, row.label) else {
            continue;
        };
        let label = label.value;
        match rel.value.as_str() {
            "label" => profile.name = label,
            "alias" => push_unique(&mut profile.aliases, label),
            "ticker" => push_unique(&mut profile.tickers, label.to_uppercase()),
            "website" => {
                if let Ok(url) = Url::parse(&label)
                    && !profile.websites.contains(&url)
                {
                    profile.websites.push(url);
                }
            }
            other => {
                let (Some(relation), Some(item)) = (relation_of(other), row.item) else {
                    continue;
                };
                let id = qid_of(&item.value);
                if label == id {
                    continue;
                }
                let sitelinks = row
                    .sitelinks
                    .and_then(|t| t.value.parse().ok())
                    .unwrap_or(0);
                let description = row.desc.map(|t| t.value);
                match related_at.entry((relation, id.to_string())) {
                    Entry::Occupied(e) => {
                        let existing = &mut profile.related[*e.get()];
                        existing.sitelinks = existing.sitelinks.max(sitelinks);
                        if existing.description.is_none() {
                            existing.description = description;
                        }
                    }
                    Entry::Vacant(e) => {
                        e.insert(profile.related.len());
                        profile.related.push(RelatedEntity {
                            name: label,
                            relation,
                            wikidata_id: Some(id.to_string()),
                            description,
                            sitelinks,
                        });
                    }
                }
            }
        }
    }
    if profile.name.is_empty() {
        return Err(SourceError::parse(
            SPARQL_URL,
            format!("no English label for {qid}"),
        ));
    }
    Ok(profile)
}

fn push_unique(list: &mut Vec<String>, value: String) {
    if !list.contains(&value) {
        list.push(value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_first_business_in_search_order() {
        let candidates = parse_search(include_str!("fixtures/wikidata_search.json")).unwrap();
        assert_eq!(candidates[0], "Q312");
        assert!(candidates.contains(&"Q89".to_string()));
        let picked =
            pick_business(&candidates, include_str!("fixtures/wikidata_business.json")).unwrap();
        assert_eq!(picked.as_deref(), Some("Q312"));
    }

    #[test]
    fn skips_non_business_candidates() {
        let candidates = vec!["Q89".to_string(), "Q312".to_string()];
        let picked =
            pick_business(&candidates, include_str!("fixtures/wikidata_business.json")).unwrap();
        assert_eq!(picked.as_deref(), Some("Q312"));
        let none = pick_business(
            &["Q89".to_string()],
            include_str!("fixtures/wikidata_business.json"),
        )
        .unwrap();
        assert_eq!(none, None);
    }

    #[test]
    fn parses_profile_fixture() {
        let p = parse_profile("Q2283", include_str!("fixtures/wikidata_company.json")).unwrap();
        assert_eq!(p.name, "Microsoft");
        assert_eq!(p.wikidata_id.as_deref(), Some("Q2283"));
        assert!(p.tickers.contains(&"MSFT".to_string()));
        assert!(
            p.websites
                .iter()
                .any(|u| u.host_str() == Some("www.microsoft.com"))
        );
        let has = |rel, name: &str| {
            p.related
                .iter()
                .any(|r| r.relation == rel && r.name == name)
        };
        assert!(has(Relation::Founder, "Bill Gates"));
        assert!(has(Relation::Executive, "Satya Nadella"));
        assert!(has(Relation::BoardMember, "Satya Nadella"));
        assert!(has(Relation::Subsidiary, "GitHub"));
        assert!(has(Relation::Product, "Azure"));
        assert!(has(Relation::Industry, "software industry"));
        assert!(!has(Relation::Executive, "Steve Ballmer"));
        assert!(!has(Relation::Subsidiary, "Lionhead Studios"));
        let find = |rel, name: &str| {
            p.related
                .iter()
                .find(|r| r.relation == rel && r.name == name)
                .unwrap()
        };
        assert!(find(Relation::Product, "Azure").sitelinks > 0);
        assert!(find(Relation::Subsidiary, "GitHub").sitelinks > 0);
        let described = p.related.iter().filter(|r| r.description.is_some()).count();
        assert!(described * 2 > p.related.len());
        let mut keys: Vec<_> = p
            .related
            .iter()
            .map(|r| (r.relation, r.wikidata_id.clone()))
            .collect();
        let n = keys.len();
        keys.sort_by_key(|k| format!("{k:?}"));
        keys.dedup();
        assert_eq!(keys.len(), n);
    }

    #[test]
    fn drops_discontinued_products() {
        let p = parse_profile("Q11463", include_str!("fixtures/wikidata_adobe.json")).unwrap();
        let has = |name: &str| {
            p.related
                .iter()
                .any(|r| r.relation == Relation::Product && r.name == name)
        };
        assert!(has("Adobe Illustrator"));
        assert!(!has("Adobe Aero"));
    }

    #[test]
    fn dedupes_related_keeping_max_sitelinks() {
        let row = |sitelinks: &str| {
            format!(
                r#"{{"rel":{{"value":"product"}},"item":{{"value":"http://www.wikidata.org/entity/Q1"}},"label":{{"value":"X"}},"sitelinks":{{"value":"{sitelinks}"}}}}"#
            )
        };
        let label = r#"{"rel":{"value":"label"},"label":{"value":"Co"}}"#;
        let body = format!(
            r#"{{"results":{{"bindings":[{label},{},{}]}}}}"#,
            row("3"),
            row("7")
        );
        let p = parse_profile("Q9", &body).unwrap();
        assert_eq!(p.related.len(), 1);
        assert_eq!(p.related[0].sitelinks, 7);
    }

    #[tokio::test]
    #[ignore = "live network"]
    async fn live_resolve() {
        let wd = Wikidata::new(crate::sources::http::test_http());
        let p = wd
            .resolve("Microsoft")
            .await
            .unwrap()
            .expect("Microsoft resolves");
        assert_eq!(p.wikidata_id.as_deref(), Some("Q2283"));
        assert!(p.tickers.contains(&"MSFT".to_string()));
        assert!(!p.related.is_empty());
        let apple = wd.resolve("Apple").await.unwrap().expect("Apple resolves");
        assert_eq!(apple.wikidata_id.as_deref(), Some("Q312"));
    }
}
