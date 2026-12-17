//! The `extract` job: read documents' passages with a model and keep the claims code accepts.
//! Several documents are read at once; each call is offered the topics and metrics stored when it
//! starts, so labels proposed early are offered later. Results are saved in order.

use std::collections::{BTreeMap, HashMap, HashSet};

use anyhow::{Context, Result};
use chrono::Utc;
use domain::claims::{Label, Offered, RULE_VERSION, RawReading, max_claims, verify};
use domain::entity::Relation;
use domain::passages::{Doc, Method, Selection, select};
use domain::relevance::{Followed, Lane, PRIMARY_SITES, StoryScore, share};
use futures::StreamExt;

use crate::agents::extract_claims::{self, Document, Entity, Input, TASK};
use crate::agents::openai::OpenAi;
use crate::store::claims::{ExtractCandidate, ExtractionRunId, NewExtraction, StoredLabel};
use crate::store::model::ModelCallLog;
use crate::store::{CompanyId, Store};

/// Documents read at once.
const CONCURRENCY: usize = 6;

/// A document with what the model will read of it.
pub struct Prepared {
    pub doc: ExtractCandidate,
    pub selection: Selection,
    /// Its story's lane and score; None if the story is not worth reading.
    pub rank: Option<(Lane, f64)>,
}

impl Prepared {
    pub fn readable(&self) -> bool {
        matches!(
            self.selection.method,
            Method::Whole | Method::Named | Method::Sections
        )
    }
}

pub async fn prepare(store: &Store, company: CompanyId) -> Result<Vec<Prepared>> {
    let names = store.passage_names(company).await?;
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut members: HashMap<i64, Vec<(Option<String>, Followed)>> = HashMap::new();
    for (story, site, relevance) in store.story_relevance(company).await? {
        members.entry(story).or_default().push((site, relevance));
    }
    let ranks: HashMap<i64, Option<(Lane, f64)>> = members
        .iter()
        .map(|(story, ms)| {
            let score = StoryScore::of(ms.iter().map(|(site, r)| (site.as_deref(), r)));
            (*story, score.best())
        })
        .collect();
    Ok(store
        .extract_candidates(company)
        .await?
        .into_iter()
        .map(|doc| {
            let kind = match doc.kind.as_str() {
                "post" => Doc::Post,
                "filing" | "annual_report" | "proxy_statement" => Doc::Filing {
                    form: doc.filing_form.as_deref().unwrap_or_default(),
                    own: doc.own,
                    filer: doc.filer.as_deref(),
                },
                _ => Doc::Article,
            };
            let selection = select(kind, &doc.text, &names);
            // Reports stored at company setup have no lead or story; they rank as own reports.
            let rank = match doc.story {
                Some(s) => ranks.get(&s).copied().flatten(),
                None if doc.own => Some((Lane::General, PRIMARY_SITES as f64)),
                None => None,
            };
            Prepared {
                doc,
                selection,
                rank,
            }
        })
        .collect())
}

/// Which documents a main run reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Pick {
    /// Not read yet.
    Unread,
    /// The company's own reports, last read under older rules.
    OutdatedOwn,
    /// Every document last read under older rules.
    OutdatedAll,
}

impl Pick {
    fn takes(self, doc: &ExtractCandidate) -> bool {
        let outdated = doc.read_under.as_deref().is_some_and(|v| v != RULE_VERSION);
        match self {
            Pick::Unread => doc.read_under.is_none(),
            Pick::OutdatedOwn => outdated && doc.own,
            Pick::OutdatedAll => outdated,
        }
    }
}

/// Up to `limit` readable documents of those picked: those of stories worth reading
/// first, shared out across lanes like fetching, newest first on ties, then the rest.
pub fn choose(docs: Vec<Prepared>, pick: Pick, limit: usize) -> Vec<Prepared> {
    let mut docs: Vec<Option<Prepared>> = docs
        .into_iter()
        .filter(|p| p.readable() && pick.takes(&p.doc))
        .map(Some)
        .collect();
    docs.sort_by_key(|p| std::cmp::Reverse(p.as_ref().and_then(|p| p.doc.published_at)));
    let items: Vec<(usize, Lane, f64)> = docs
        .iter()
        .enumerate()
        .filter_map(|(i, p)| p.as_ref()?.rank.map(|(lane, score)| (i, lane, score)))
        .collect();
    let mut order = share(&items, limit);
    let ranked: HashSet<usize> = items.iter().map(|(i, ..)| *i).collect();
    order.extend((0..docs.len()).filter(|i| !ranked.contains(i)));
    order.truncate(limit);
    order.into_iter().filter_map(|i| docs[i].take()).collect()
}

/// Documents of `n` stories worth reading, one per story (the one with most to read), shared
/// out across lanes like fetching, then oldest first.
pub fn most_relevant(docs: Vec<Prepared>, n: usize) -> Vec<Prepared> {
    let mut docs: Vec<Prepared> = docs
        .into_iter()
        .filter(|p| p.readable() && p.rank.is_some())
        .collect();
    docs.sort_by_cached_key(|p| (std::cmp::Reverse(p.selection.chars(&p.doc.text)), p.doc.id));
    let mut stories = HashSet::new();
    docs.retain(|p| stories.insert(p.doc.story));
    let items: Vec<(usize, Lane, f64)> = docs
        .iter()
        .enumerate()
        .filter_map(|(i, p)| p.rank.map(|(lane, score)| (i, lane, score)))
        .collect();
    let chosen: HashSet<usize> = share(&items, n).into_iter().collect();
    let mut picked: Vec<Prepared> = docs
        .into_iter()
        .enumerate()
        .filter(|(i, _)| chosen.contains(i))
        .map(|(_, p)| p)
        .collect();
    picked.sort_by_key(|p| (p.doc.published_at, p.doc.id));
    picked
}

#[derive(Debug, Default)]
pub struct Summary {
    pub documents: usize,
    pub failed: usize,
    pub accepted: usize,
    pub rejected: BTreeMap<&'static str, usize>,
    pub malformed: usize,
    pub figures_dropped: usize,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub stopped: Option<String>,
}

struct Reading<'a> {
    n: usize,
    p: &'a Prepared,
    text: String,
    topics: Vec<Label>,
    metrics: Vec<Label>,
    started_at: chrono::DateTime<Utc>,
    call: crate::agents::openai::Call<RawReading>,
}

fn label_in(ls: &[StoredLabel]) -> Vec<extract_claims::Label<'_>> {
    ls.iter()
        .map(|l| extract_claims::Label {
            id: l.id,
            name: &l.name,
            unit: l.unit.as_deref(),
        })
        .collect()
}

fn as_labels(ls: &[StoredLabel]) -> Vec<Label> {
    ls.iter()
        .map(|l| Label {
            id: l.id,
            name: l.name.clone(),
            aliases: l.aliases.clone(),
        })
        .collect()
}

pub async fn extract(
    store: &Store,
    client: &OpenAi,
    model: &str,
    company: CompanyId,
    run: ExtractionRunId,
    scope: Option<ExtractionRunId>,
    docs: &[Prepared],
) -> Result<Summary> {
    let company = store.company(company).await?.context("no such company")?;
    let tickers = store.company_tickers(company.id).await?;
    let questions = store.questions(company.id).await?;
    let relations: Vec<Relation> = Relation::ALL
        .into_iter()
        .filter(|r| *r != Relation::Industry)
        .collect();
    let offered = store.entities(company.id, &relations).await?;
    let entities: Vec<Entity> = offered
        .iter()
        .map(|o| Entity {
            id: o.id,
            name: &o.name,
            relation: o.relation.as_str(),
        })
        .collect();
    let entity_ids: HashSet<i64> = offered.iter().map(|o| o.id).collect();
    let question_ids: HashSet<i64> = questions.iter().map(|(id, _)| *id).collect();

    let mut summary = Summary::default();
    let (company, tickers, entities, questions) = (&company, &tickers, &entities, &questions);
    let mut calls = futures::stream::iter(docs.iter().enumerate().map(|(n, p)| async move {
        let topics = store.labels(company.id, scope, false).await?;
        let metrics = store.labels(company.id, scope, true).await?;
        let (topic_in, metric_in) = (label_in(&topics), label_in(&metrics));
        let text = p.selection.render(&p.doc.text);
        let input = Input {
            company: &company.name,
            tickers,
            entities,
            questions,
            topics: &topic_in,
            metrics: &metric_in,
            max_claims: max_claims(text.len()),
            document: Document {
                kind: &p.doc.kind,
                site: p.doc.site.as_deref(),
                published: p.doc.published_at.map(|d| d.date_naive().to_string()),
                title: p.doc.title.as_deref(),
                text: &text,
            },
        };
        let started_at = Utc::now();
        let call = extract_claims::run(client, model, &input).await;
        anyhow::Ok(Reading {
            n,
            p,
            text,
            topics: as_labels(&topics),
            metrics: as_labels(&metrics),
            started_at,
            call,
        })
    }))
    .buffered(CONCURRENCY);

    while let Some(r) = calls.next().await {
        let Reading {
            n,
            p,
            text,
            topics,
            metrics,
            started_at,
            call,
        } = r?;
        summary.documents += 1;
        summary.input_tokens += u64::from(call.usage.input_tokens);
        summary.output_tokens += u64::from(call.usage.output_tokens);
        let error = call.result.as_ref().err().map(|e| e.to_string());
        let call_id = store
            .log_model_call(&ModelCallLog {
                task: TASK,
                model: &call.model,
                request: &call.request,
                response: call.response.as_ref(),
                error: error.clone(),
                input_tokens: call.usage.input_tokens,
                output_tokens: call.usage.output_tokens,
                started_at,
            })
            .await?;
        let verified = call.result.as_ref().ok().map(|raw| {
            verify(
                raw,
                &text,
                &Offered {
                    company: &company.name,
                    entities: &entity_ids,
                    questions: &question_ids,
                    topics: &topics,
                    metrics: &metrics,
                    read_on: Utc::now().date_naive(),
                    max_claims: max_claims(text.len()),
                },
            )
        });
        let claims = verified.as_ref().map_or(&[][..], |v| &v.claims[..]);
        store
            .save_extraction(&NewExtraction {
                run,
                company: company.id,
                document: p.doc.id,
                model_call: Some(call_id),
                passage_method: p.selection.method.as_str(),
                passage_chars: p.selection.chars(&p.doc.text) as i32,
                summary: verified.as_ref().map(|v| v.summary.as_str()),
                relevance: verified.as_ref().map(|v| &v.relevance),
                error: error.as_deref(),
                claims,
            })
            .await?;
        if let Some(v) = &verified {
            summary.malformed += v.malformed;
            for c in &v.claims {
                match c.rejection {
                    None => summary.accepted += 1,
                    Some(r) => *summary.rejected.entry(r).or_default() += 1,
                }
            }
            tracing::info!(
                model,
                document = p.doc.id,
                n = n + 1,
                of = docs.len(),
                claims = v.claims.len(),
                "read"
            );
        } else if let Err(e) = call.result {
            summary.failed += 1;
            tracing::error!(model, document = p.doc.id, error = %e, "reading failed");
            if e.stops_run() {
                summary.stopped = Some(e.to_string());
                break;
            }
        }
    }
    Ok(summary)
}
