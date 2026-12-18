//! The `extract` job: read documents' passages with a model and keep the claims code accepts.
//! Several documents are read at once; each call is offered the topics and metrics stored when it
//! starts, so labels proposed early are offered later. Results are saved in order.

use std::collections::{BTreeMap, HashMap, HashSet};

use anyhow::{Context, Result};
use chrono::Utc;
use domain::claims::{Label, Offered, RawReading, max_claims, verify};
use domain::entity::Relation;
use domain::passages::{Doc, Method, Selection, select};
use domain::relevance::{Followed, Lane, PRIMARY_SITES, StoryScore, share};
use futures::StreamExt;

use crate::agents::extract_claims::{self, Document, Entity, Input, TASK};
use crate::agents::openai::OpenAi;
use crate::store::claims::{ExtractCandidate, ExtractionRunId, NewExtraction, StoredLabel};
use crate::store::{CompanyId, Store};

/// Documents read at once.
const CONCURRENCY: usize = 6;

/// A document with what the model will read of it.
pub struct Prepared {
    pub doc: ExtractCandidate,
    pub selection: Selection,
    /// Its story's lane and score; None if the story is not worth reading.
    pub rank: Option<(Lane, usize)>,
}

impl Prepared {
    pub fn readable(&self) -> bool {
        matches!(
            self.selection.method,
            Method::Whole | Method::Named | Method::Sections
        )
    }
}

pub async fn prepare(
    store: &Store,
    company: CompanyId,
    pick: Option<Pick>,
) -> Result<Vec<Prepared>> {
    let docs = store
        .extract_candidates(company, pick.map(|p| p == Pick::Unread))
        .await?;
    if docs.is_empty() {
        return Ok(Vec::new());
    }
    let names = store.passage_names(company).await?;
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut members: HashMap<i64, Vec<(Option<String>, Followed)>> = HashMap::new();
    for (story, site, relevance) in store.story_relevance(company).await? {
        members.entry(story).or_default().push((site, relevance));
    }
    let ranks: HashMap<_, _> = members
        .iter()
        .filter_map(|(story, ms)| {
            let score = StoryScore::of(ms.iter().map(|(site, r)| (site.as_deref(), r)));
            Some((*story, score.best()?))
        })
        .collect();
    Ok(docs
        .into_iter()
        .filter(|doc| pick != Some(Pick::OutdatedOwn) || doc.own)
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
                Some(s) => ranks.get(&s).copied(),
                None if doc.own => Some((Lane::General, PRIMARY_SITES)),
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

/// Up to `limit` readable documents of those picked: those of stories worth reading
/// first, shared out across lanes like fetching, newest first on ties, then the rest.
pub fn choose(mut docs: Vec<Prepared>, limit: usize) -> Vec<Prepared> {
    docs.retain(Prepared::readable);
    docs.sort_by_key(|p| std::cmp::Reverse(p.doc.published_at));
    by_rank(docs, limit)
}

fn by_rank(docs: Vec<Prepared>, limit: usize) -> Vec<Prepared> {
    let mut rest = Vec::new();
    let ranked = docs.into_iter().filter_map(|p| match p.rank {
        Some((lane, score)) => Some((p, lane, score)),
        None => {
            rest.push(p);
            None
        }
    });
    let mut picked = share(ranked, limit);
    picked.extend(rest.into_iter().take(limit - picked.len()));
    picked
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
    docs.retain(|p| p.doc.story.is_none_or(|id| stories.insert(id)));
    let mut picked = by_rank(docs, n);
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
    chars: usize,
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
        let chars = p.selection.chars(&p.doc.text);
        let input = Input {
            company: &company.name,
            tickers,
            entities,
            questions,
            topics: &topic_in,
            metrics: &metric_in,
            max_claims: max_claims(chars),
            document: Document {
                kind: &p.doc.kind,
                site: p.doc.site.as_deref(),
                published: p.doc.published_at.map(|d| d.date_naive().to_string()),
                title: p.doc.title.as_deref(),
                text: &text,
            },
        };
        let call = extract_claims::run(client, model, &input).await;
        anyhow::Ok(Reading {
            n,
            p,
            text,
            topics: as_labels(&topics),
            metrics: as_labels(&metrics),
            chars,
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
            chars,
            call,
        } = r?;
        summary.documents += 1;
        summary.input_tokens += u64::from(call.usage.input_tokens);
        summary.output_tokens += u64::from(call.usage.output_tokens);
        let error = call.result.as_ref().err().map(|e| e.to_string());
        let call_id = store.log_model_call(TASK, &call).await?;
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
                    max_claims: max_claims(chars),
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
                passage_chars: chars as i32,
                summary: verified.as_ref().map(|v| v.summary.as_str()),
                relevance: verified.as_ref().map(|v| &v.relevance),
                error: error.as_deref(),
                claims,
            })
            .await?;
        if let Some(v) = &verified {
            summary.malformed += v.malformed;
            summary.figures_dropped += v.figures_dropped;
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
