//! The tools agents read the database with. Each is a named function with checked arguments
//! and a fixed query, bound to one company by code, returning the envelope from
//! `domain::tools`. Every call is logged.

use std::collections::BTreeMap;
use std::time::Instant;

use anyhow::Result;
use chrono::Utc;
use domain::claims::{ClaimType, label_key};
use domain::tools::{
    Envelope, MAX_CLAIMS, MAX_LABELS, Status, date, is_stale, limit, spread, status, text,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::evidence::{self, Subquestion};
use crate::store::tools::{
    ClaimRow, CompanyRow, DocumentRow, EntityRow, Filters, MAX_HITS, QuestionRow, ToolCallLog,
    VocabRow,
};
use crate::store::{CompanyId, Store};

const ENTITIES_PER_RELATION: i64 = 15;
const SUGGESTIONS: usize = 8;
/// Claims from one document before others get a turn.
const PER_DOCUMENT: usize = 3;

pub struct Tools<'a> {
    pub store: &'a Store,
    pub company: CompanyId,
    /// Who is calling, for the log.
    pub agent: &'a str,
}

/// The tools in the Responses API's function format, strict: every argument is required and
/// nullable where it is optional.
pub fn definitions() -> Vec<Value> {
    let tool = |name: &str, description: &str, properties: Value| {
        let required: Vec<&String> = properties
            .as_object()
            .map(|o| o.keys().collect())
            .unwrap_or_default();
        json!({
            "type": "function",
            "name": name,
            "description": description,
            "strict": true,
            "parameters": {
                "type": "object",
                "additionalProperties": false,
                "required": required,
                "properties": properties,
            }
        })
    };
    let types: Vec<&str> = ClaimType::ALL.iter().map(|t| t.as_str()).collect();
    vec![
        tool(
            "company_overview",
            "The company: name, tickers, CIK, websites, and related entities by relation \
             (executives, board members, products, subsidiaries, competitors, peers), most widely \
             known first. From Wikidata and the latest annual report, not from news.",
            json!({}),
        ),
        tool(
            "list_questions",
            "The open questions, with who raised them, and the subquestions each asks: how many \
             distinct facts help answer it, how often they were reported and on how many \
             sites, how many are in the company's own reports (primary), only opinion or rumour \
             (weak), or stale. Start here.",
            json!({}),
        ),
        tool(
            "search_claims",
            "Stored claims, each with its id, statement, exact quote, type, figure if any, topics, \
             source, and the subquestions it helps answer. At most 20, newest first. With \
             subquestion_id, claims from the articles most relevant to it come first. All \
             filters combine; null leaves one out. Cite claims by id.",
            json!({
                "subquestion_id": { "type": ["integer", "null"], "description": "Only claims that help answer this subquestion." },
                "topic": { "type": ["string", "null"], "description": "Exact topic name, as list_vocabulary gives it." },
                "text": { "type": ["string", "null"], "description": "Words to find in statement or quote; \"quoted phrase\", or, -word work." },
                "claim_type": { "anyOf": [{ "type": "string", "enum": types }, { "type": "null" }] },
                "since": { "type": ["string", "null"], "description": "Only evidence published on or after this date, YYYY-MM-DD." },
                "limit": { "type": ["integer", "null"], "description": "1 to 20; default 20." },
            }),
        ),
        tool(
            "get_metric",
            "Every stored value of one metric, oldest first, each as a claim with its period as \
             the source states it. The name must match a metric exactly (see list_vocabulary); \
             there is no nearest match.",
            json!({ "metric": { "type": "string" } }),
        ),
        tool(
            "list_vocabulary",
            "The topics or metrics claims are filed under, with how many claims use each and the \
             newest evidence, most used first.",
            json!({ "kind": { "type": "string", "enum": ["topic", "metric"] } }),
        ),
        tool(
            "get_document",
            "One source document: URL, site, title, kind, dates, a one-sentence summary, how \
             relevant it was found to each open question and in general (0 to 100), and how many \
             claims came from it.",
            json!({ "document_id": { "type": "integer" } }),
        ),
        tool(
            "changes_since",
            "Claims stored since a date, those that help answer a question first. At most 20.",
            json!({ "since": { "type": "string", "description": "YYYY-MM-DD" } }),
        ),
    ]
}

#[derive(Serialize)]
struct ClaimOut {
    #[serde(flatten)]
    claim: ClaimRow,
    /// Older than claims of its type stay current.
    stale: bool,
    /// Why its figure may not be used alone.
    #[serde(skip_serializing_if = "Option::is_none")]
    figure_note: Option<String>,
    /// Claims with the figure that replaced it, or that disagree.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    against: Vec<i64>,
}

#[derive(Serialize)]
struct QuestionOut {
    #[serde(flatten)]
    question: QuestionRow,
    subquestions: Vec<Subquestion>,
}

#[derive(Serialize)]
struct Overview {
    company: CompanyRow,
    entities: BTreeMap<String, Vec<EntityOut>>,
}

#[derive(Serialize)]
struct EntityOut {
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoArgs {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchArgs {
    subquestion_id: Option<i64>,
    topic: Option<String>,
    text: Option<String>,
    claim_type: Option<String>,
    since: Option<String>,
    limit: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MetricArgs {
    metric: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VocabArgs {
    kind: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DocumentArgs {
    document_id: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SinceArgs {
    since: String,
}

/// A finished call: the envelope as JSON and what the log keeps of it.
struct Done {
    value: Value,
    status: Status,
    rows: usize,
    truncated: bool,
    note: Option<String>,
}

fn done<T: Serialize>(e: Envelope<T>) -> Done {
    Done {
        status: e.status,
        rows: e.data.len(),
        truncated: e.truncated,
        note: e.note.clone(),
        value: serde_json::to_value(&e).unwrap_or_else(|_| json!({ "status": "error" })),
    }
}

fn args<T: DeserializeOwned>(v: &Value) -> Result<T, String> {
    let v = if v.is_null() { json!({}) } else { v.clone() };
    serde_json::from_value(v).map_err(|e| format!("bad arguments: {e}"))
}

macro_rules! check {
    ($e:expr) => {
        match $e {
            Ok(v) => v,
            Err(note) => return Ok(Envelope::error(note)),
        }
    };
}

impl Tools<'_> {
    /// Runs a tool by name and returns its envelope; never fails, so an agent always gets an answer.
    pub async fn call(&self, name: &str, arguments: &Value) -> Value {
        let started = Instant::now();
        let result = match name {
            "company_overview" => self.company_overview(arguments).await.map(done),
            "list_questions" => self.list_questions(arguments).await.map(done),
            "search_claims" => self.search_claims(arguments).await.map(done),
            "get_metric" => self.get_metric(arguments).await.map(done),
            "list_vocabulary" => self.list_vocabulary(arguments).await.map(done),
            "get_document" => self.get_document(arguments).await.map(done),
            "changes_since" => self.changes_since(arguments).await.map(done),
            _ => Ok(done(Envelope::<()>::error(format!(
                "no tool named '{name}'"
            )))),
        };
        let d = result.unwrap_or_else(|e| {
            tracing::error!(tool = name, error = %e, "tool failed");
            done(Envelope::<()>::error(
                "the database could not answer; try again later",
            ))
        });
        let log = ToolCallLog {
            company: self.company,
            agent: self.agent,
            tool: name,
            arguments,
            status: status_str(d.status),
            rows: d.rows as i32,
            truncated: d.truncated,
            note: d.note.as_deref(),
            duration_ms: started.elapsed().as_millis() as i32,
        };
        if let Err(e) = self.store.log_tool_call(&log).await {
            tracing::error!(tool = name, error = %e, "logging a tool call failed");
        }
        d.value
    }

    async fn company_overview(&self, a: &Value) -> Result<Envelope<Overview>> {
        let NoArgs {} = check!(args(a));
        let company = self.store.company_row(self.company).await?;
        let mut entities: BTreeMap<String, Vec<EntityOut>> = BTreeMap::new();
        for EntityRow {
            relation,
            name,
            description,
        } in self
            .store
            .entity_rows(self.company, ENTITIES_PER_RELATION)
            .await?
        {
            entities
                .entry(relation)
                .or_default()
                .push(EntityOut { name, description });
        }
        Ok(Envelope {
            status: Status::Ok,
            as_of: Some(company.updated_at),
            data: vec![Overview { company, entities }],
            truncated: false,
            note: Some(format!(
                "at most {ENTITIES_PER_RELATION} entities per relation"
            )),
        })
    }

    async fn list_questions(&self, a: &Value) -> Result<Envelope<QuestionOut>> {
        let NoArgs {} = check!(args(a));
        let rows = self.store.question_rows(self.company).await?;
        if rows.is_empty() {
            return Ok(Envelope::missing(
                "no open questions yet; read claims with search_claims",
            ));
        }
        let subquestions = evidence::subquestions(self.store, self.company).await?;
        let without: Vec<String> = subquestions
            .iter()
            .filter(|s| s.evidence.claims == 0)
            .map(|s| s.id.to_string())
            .collect();
        Ok(Envelope {
            status: if without.is_empty() {
                Status::Ok
            } else {
                Status::Partial
            },
            as_of: subquestions.iter().filter_map(|s| s.newest).max(),
            note: (!without.is_empty())
                .then(|| format!("no claims for subquestions {}", without.join(", "))),
            data: rows
                .into_iter()
                .map(|question| QuestionOut {
                    subquestions: subquestions
                        .iter()
                        .filter(|s| s.question == question.id)
                        .cloned()
                        .collect(),
                    question,
                })
                .collect(),
            truncated: false,
        })
    }

    async fn search_claims(&self, a: &Value) -> Result<Envelope<ClaimOut>> {
        let s: SearchArgs = check!(args(a));
        let max = check!(limit(s.limit, MAX_CLAIMS));
        if let Some(id) = s.subquestion_id {
            let all = evidence::subquestions(self.store, self.company).await?;
            match all.iter().find(|x| x.id == id) {
                None => {
                    return Ok(Envelope::error(format!(
                        "no subquestion {id}; see list_questions"
                    )));
                }
                Some(x) if x.evidence.claims == 0 => {
                    return Ok(Envelope::missing(format!(
                        "no stored claim is known to help answer subquestion {id}; search by text \
                         or topic instead"
                    )));
                }
                Some(_) => {}
            }
        }
        let topic = match &s.topic {
            None => None,
            Some(t) => {
                let vocab = self.store.vocabulary(self.company, false).await?;
                match find(&vocab, t) {
                    Some(v) => Some(v.id),
                    None => return Ok(Envelope::missing(unknown("topic", t, &vocab))),
                }
            }
        };
        let words = match &s.text {
            None => None,
            Some(t) => Some(check!(text(t))),
        };
        if let Some(t) = &s.claim_type
            && ClaimType::parse(t).is_none()
        {
            return Ok(Envelope::error(format!("no claim type '{t}'")));
        }
        let since = match &s.since {
            None => None,
            Some(d) => Some(check!(date(d))),
        };
        let hits = self
            .store
            .claim_hits(
                self.company,
                &Filters {
                    subquestion: s.subquestion_id,
                    topic,
                    text: words.as_deref(),
                    claim_type: s.claim_type.as_deref(),
                    since,
                },
            )
            .await?;
        if hits.is_empty() {
            return Ok(Envelope::missing(
                "no stored claim matches; drop a filter, or check names with list_vocabulary",
            ));
        }
        let order = spread(
            &hits
                .iter()
                .map(|h| (h.id, h.document_id))
                .collect::<Vec<_>>(),
            PER_DOCUMENT,
        );
        let chosen: Vec<i64> = order.into_iter().take(max).collect();
        let mut e = self.claims(&chosen).await?;
        e.truncated = hits.len() > chosen.len();
        let mut notes = Vec::new();
        if e.truncated {
            notes.push(format!(
                "{} of {}{} matching claims shown; narrow with since, text or topic",
                chosen.len(),
                hits.len(),
                if hits.len() as i64 >= MAX_HITS {
                    "+"
                } else {
                    ""
                }
            ));
        }
        e.note = join(e.note, notes);
        Ok(e)
    }

    async fn get_metric(&self, a: &Value) -> Result<Envelope<ClaimOut>> {
        let MetricArgs { metric } = check!(args(a));
        let vocab = self.store.vocabulary(self.company, true).await?;
        let Some(m) = find(&vocab, &metric) else {
            return Ok(Envelope::missing(unknown("metric", &metric, &vocab)));
        };
        let ids = self.store.metric_claim_ids(m.id).await?;
        if ids.is_empty() {
            return Ok(Envelope::missing(format!(
                "metric '{}' has no stored values",
                m.name
            )));
        }
        let mut e = self.claims(&ids).await?;
        e.note = join(
            e.note,
            vec!["periods are as each source states them; compare period and basis before comparing values".into()],
        );
        Ok(e)
    }

    async fn list_vocabulary(&self, a: &Value) -> Result<Envelope<VocabRow>> {
        let VocabArgs { kind } = check!(args(a));
        let metrics = match kind.as_str() {
            "topic" => false,
            "metric" => true,
            k => {
                return Ok(Envelope::error(format!(
                    "kind must be topic or metric, not '{k}'"
                )));
            }
        };
        let mut rows: Vec<VocabRow> = self
            .store
            .vocabulary(self.company, metrics)
            .await?
            .into_iter()
            .filter(|r| r.claims > 0)
            .collect();
        if rows.is_empty() {
            return Ok(Envelope::missing(format!("no {kind} has claims yet")));
        }
        let total = rows.len();
        rows.truncate(MAX_LABELS);
        Ok(Envelope {
            status: Status::Ok,
            as_of: rows.iter().filter_map(|r| r.newest).max(),
            truncated: total > rows.len(),
            note: (total > rows.len())
                .then(|| format!("{} of {total} shown, most used first", rows.len())),
            data: rows,
        })
    }

    async fn get_document(&self, a: &Value) -> Result<Envelope<DocumentRow>> {
        let DocumentArgs { document_id } = check!(args(a));
        let Some(d) = self.store.document_row(self.company, document_id).await? else {
            return Ok(Envelope::missing(format!("no document {document_id}")));
        };
        let note = d
            .summary
            .is_none()
            .then(|| "fetched but not read yet: no summary, scores or claims".to_string());
        Ok(Envelope {
            status: if note.is_some() {
                Status::Partial
            } else {
                Status::Ok
            },
            as_of: d.published,
            data: vec![d],
            truncated: false,
            note,
        })
    }

    async fn changes_since(&self, a: &Value) -> Result<Envelope<ClaimOut>> {
        let SinceArgs { since } = check!(args(a));
        let since = check!(date(&since));
        let (ids, total) = self
            .store
            .claims_since(self.company, since, MAX_CLAIMS as i64)
            .await?;
        if ids.is_empty() {
            return Ok(Envelope::missing(format!(
                "no claims stored since {}",
                since.date_naive()
            )));
        }
        let mut e = self.claims(&ids).await?;
        e.truncated = total as usize > ids.len();
        let note = e.truncated.then(|| {
            format!("{} of {total} new claims shown, those that help answer a question first; search_claims with since narrows", ids.len())
        });
        e.note = join(e.note, note.into_iter().collect());
        Ok(e)
    }

    /// Claims by id with their staleness, in the envelope.
    async fn claims(&self, ids: &[i64]) -> Result<Envelope<ClaimOut>> {
        let now = Utc::now();
        // A contested figure, or one others give differently, comes with one it must be told with.
        let mut all = ids.to_vec();
        let others = self
            .store
            .contested(ids)
            .await?
            .into_iter()
            .map(|c| c.against);
        let spans = self.store.spans(ids).await?.into_iter().map(|s| s.claims);
        for against in others.chain(spans).collect::<Vec<_>>() {
            if !against.iter().any(|a| all.contains(a)) {
                all.extend(against.first());
            }
        }
        let contested = self.store.contested(&all).await?;
        let spans = self.store.spans(&all).await?;
        let data: Vec<ClaimOut> = self
            .store
            .claim_rows(&all)
            .await?
            .into_iter()
            .map(|claim| {
                let t = ClaimType::parse(&claim.claim_type).unwrap_or(ClaimType::Rumor);
                let c = contested.iter().find(|c| c.claim_id == claim.id);
                let span = spans.iter().find(|s| s.claim_id == claim.id);
                let (figure_note, against) = match (c, span) {
                    (None, Some(s)) => (
                        Some(format!(
                            "{}: sources that agree give from {} to {}; give that span, not this figure alone, see against",
                            s.quantity,
                            number(s.low),
                            number(s.high)
                        )),
                        s.claims.clone(),
                    ),
                    _ => (None, Vec::new()),
                };
                ClaimOut {
                    stale: is_stale(t, claim.published, now),
                    figure_note: figure_note.or(c.map(|c| {
                        let what = match c.standing.as_str() {
                            "replaced" => "replaced by a later figure",
                            "outweighed" => "contradicted by a better source",
                            "misread" => "we read this figure at the wrong scale; never use it, use the figures in against",
                            "unverified" => "unverified: only weak sources (content farms, posts, redirects) give this and the figures in against, and they disagree",
                            _ => "disputed: equally good sources give another figure",
                        };
                        format!("{}: {what}, see against", c.quantity)
                    })),
                    against: c.map_or(against, |c| c.against.clone()),
                    claim,
                }
            })
            .collect();
        let stale: Vec<bool> = data.iter().map(|c| c.stale).collect();
        let st = status(&stale);
        Ok(Envelope {
            status: st,
            as_of: data.iter().filter_map(|c| c.claim.published).max(),
            truncated: false,
            note: (st == Status::Stale).then(|| {
                "all of this evidence is older than claims of its type stay current".into()
            }),
            data,
        })
    }
}

/// A figure in the claim's own scale, without trailing zeros.
fn number(x: f64) -> String {
    let s = format!("{x:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// The label whose name or alias is the same name, ignoring case, punctuation and filler words.
fn find<'v>(vocab: &'v [VocabRow], name: &str) -> Option<&'v VocabRow> {
    let k = label_key(name);
    vocab
        .iter()
        .find(|v| label_key(&v.name) == k || v.aliases.iter().any(|a| label_key(a) == k))
}

/// A note for a name that matches nothing: labels sharing a word, as suggestions only.
fn unknown(kind: &str, name: &str, vocab: &[VocabRow]) -> String {
    let words: Vec<String> = label_key(name).split(' ').map(str::to_string).collect();
    let similar: Vec<&str> = vocab
        .iter()
        .filter(|v| {
            v.claims > 0
                && label_key(&v.name)
                    .split(' ')
                    .any(|w| words.iter().any(|x| x == w))
        })
        .take(SUGGESTIONS)
        .map(|v| v.name.as_str())
        .collect();
    if similar.is_empty() {
        format!("no {kind} named '{name}'; see list_vocabulary")
    } else {
        format!(
            "no {kind} named '{name}'; {kind}s sharing a word: {}",
            similar.join("; ")
        )
    }
}

fn join(note: Option<String>, more: Vec<String>) -> Option<String> {
    let all: Vec<String> = note.into_iter().chain(more).collect();
    (!all.is_empty()).then(|| all.join("; "))
}

fn status_str(s: Status) -> &'static str {
    match s {
        Status::Ok => "ok",
        Status::Partial => "partial",
        Status::Stale => "stale",
        Status::Missing => "missing",
        Status::Error => "error",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::openai::strict_violations;

    #[test]
    fn definitions_are_strict() {
        for d in definitions() {
            let v = strict_violations(&d["parameters"]);
            assert!(v.is_empty(), "{}: {v:?}", d["name"]);
        }
    }

    #[test]
    fn names_match_exactly_or_not_at_all() {
        let row = |name: &str, aliases: &[&str], claims| VocabRow {
            id: 1,
            name: name.into(),
            unit: None,
            aliases: aliases.iter().map(|a| a.to_string()).collect(),
            state: "active".into(),
            claims,
            newest: None,
        };
        let vocab = [
            row("Azure sales growth", &["Azure revenue growth"], 5),
            row("Microsoft capital spending", &[], 13),
        ];
        assert_eq!(find(&vocab, "azure revenue growth").map(|v| v.id), Some(1));
        assert!(find(&vocab, "Azure growth").is_none());
        assert!(unknown("metric", "Azure growth", &vocab).contains("Azure sales growth"));
    }
}
