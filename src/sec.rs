//! `company sec`: officers and directors from ownership reports, and the peer group from the
//! proxy statement. Code only; each run is recorded as a decision.

use anyhow::{Context, Result};
use chrono::{Days, Utc};
use domain::entity::Relation;
use serde_json::json;

use crate::sources::edgar::Edgar;
use crate::sources::insiders::{Insider, insiders, same_person};
use crate::sources::peers::peer_group;
use crate::store::document::{NewDocument, NewPeer, Person};
use crate::store::model::DecisionLog;
use crate::store::{CompanyId, Store};

pub const TASK: &str = "sec_people_peers";
const RULE_VERSION: &str = "sec_people_peers/1";
/// People who filed no ownership report for this long are treated as gone.
const INSIDER_WINDOW: Days = Days::new(730);

#[derive(Debug, Default)]
pub struct Summary {
    pub people: usize,
    pub people_new: usize,
    pub peers: usize,
    pub peers_new: u64,
    pub errors: Vec<String>,
}

pub async fn refresh(store: &Store, edgar: &Edgar, company: CompanyId) -> Result<Summary> {
    let row = store.company(company).await?.context("no such company")?;
    let cik = row
        .cik
        .context("company has no CIK; officers and peers come from EDGAR")?;
    let mut summary = Summary::default();
    let mut outcome = json!({});

    let since = Utc::now().date_naive() - INSIDER_WINDOW;
    match insiders(edgar, cik, since).await {
        Ok(people) => {
            let saved = save_people(store, company, &people).await?;
            summary.people = people.len();
            summary.people_new = saved.iter().filter(|(_, new)| *new).count();
            outcome["people"] =
                json!(people
                .iter()
                .zip(&saved)
                .map(|(p, (id, new))| json!({
                    "entity_id": id, "new": new, "name": p.name, "as_filed": p.name_as_filed,
                    "officer": p.is_officer, "director": p.is_director, "title": p.title,
                    "filed": p.filing.filed, "url": p.url.as_str(),
                }))
                .collect::<Vec<_>>());
        }
        Err(e) => summary.errors.push(format!("ownership reports: {e}")),
    }

    match peer_group(edgar, cik).await {
        Ok(Some(group)) => {
            let document = store
                .save_document(&NewDocument {
                    company: Some(company),
                    url: group.url.as_str(),
                    kind: "proxy_statement",
                    title: Some(&format!(
                        "{} {} filed {}",
                        row.name, group.filing.form, group.filing.filed
                    )),
                    published_at: group.filing.filed.and_hms_opt(0, 0, 0).map(|t| t.and_utc()),
                    filing_accession: Some(&group.filing.accession),
                    filing_form: Some(&group.filing.form),
                    text: &group.text,
                })
                .await?;
            let peers: Vec<NewPeer> = group
                .peers
                .iter()
                .map(|p| NewPeer {
                    name: &p.name,
                    registrant: &p.registrant.name,
                    cik: p.registrant.cik as i64,
                })
                .collect();
            summary.peers = peers.len();
            summary.peers_new = store.save_peers(company, document, &peers).await?;
            outcome["peers"] = json!({
                "document_id": document,
                "passage": group.passage,
                "matched": group.peers.iter().map(|p| json!({ "as_written": p.name, "registrant": p.registrant.name, "cik": p.registrant.cik })).collect::<Vec<_>>(),
            });
        }
        Ok(None) => summary
            .errors
            .push("no peer group found in the latest proxy statement".into()),
        Err(e) => summary.errors.push(format!("proxy statement: {e}")),
    }

    store
        .save_decision(&DecisionLog {
            kind: TASK,
            company: Some(company),
            model_call: None,
            inputs: json!({ "cik": cik, "insiders_since": since }),
            outcome,
            reason: (!summary.errors.is_empty()).then(|| summary.errors.join("; ")),
            rule_version: RULE_VERSION,
        })
        .await?;
    Ok(summary)
}

/// Each person's report is stored as a document; the person joins the entity already
/// known under another spelling ("Tim Cook") or becomes a new one. Returns (entity id, new).
async fn save_people(
    store: &Store,
    company: CompanyId,
    people: &[Insider],
) -> Result<Vec<(i64, bool)>> {
    let known = store.people(company).await?;
    let mut out = Vec::with_capacity(people.len());
    for p in people {
        let document = store
            .save_document(&NewDocument {
                company: Some(company),
                url: p.url.as_str(),
                kind: "ownership_report",
                title: Some(&format!(
                    "Form {} filed {}: {}",
                    p.filing.form, p.filing.filed, p.name
                )),
                published_at: p.filing.filed.and_hms_opt(0, 0, 0).map(|t| t.and_utc()),
                filing_accession: Some(&p.filing.accession),
                filing_form: Some(&p.filing.form),
                text: &p.xml,
            })
            .await?;
        let matched = known
            .iter()
            .find(|(_, name)| same_person(name, &p.name) || same_person(name, &p.name_as_filed))
            .map(|(id, _)| *id);
        let id = store
            .save_person(&Person {
                company,
                matched,
                relation: if p.is_officer {
                    Relation::Executive
                } else {
                    Relation::BoardMember
                },
                name: &p.name,
                name_as_filed: &p.name_as_filed,
                title: p.title.as_deref(),
                document,
            })
            .await?;
        out.push((id, matched.is_none()));
    }
    Ok(out)
}
