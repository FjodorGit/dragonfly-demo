//! The `screen` job: which leads are worth following. Rules settle the clear cases; a cheap
//! model labels the rest in batches, and code turns the labels into verdicts.

use anyhow::{Context, Result};
use chrono::Utc;
use domain::entity::Relation;
use futures::StreamExt;
use std::collections::HashMap;

use domain::screen::{
    LeadFacts, RULE_VERSION, RuleOutcome, Verdict, decide, rule, text_key, validate,
};

use crate::agents::openai::{OpenAi, request_body};
use crate::agents::screen_leads::{self, Entity, Input, LeadIn, TASK};
use crate::store::model::ModelCallLog;
use crate::store::screen::{LeadToScreen, NewScreen};
use crate::store::{CompanyId, Store};

const CONTEXT: [Relation; 6] = [
    Relation::Product,
    Relation::Subsidiary,
    Relation::Segment,
    Relation::Executive,
    Relation::Competitor,
    Relation::Partner,
];
const MAX_CONTEXT_ENTITIES: usize = 60;
/// Batches in flight at once. Leads are labelled independently, so answers are handled as they come.
const CONCURRENCY: usize = 16;

pub struct Options {
    pub limit: i64,
    pub batch: usize,
    pub dry_run: bool,
}

#[derive(Debug, Default)]
pub struct Summary {
    pub rule_follow: u32,
    pub rule_skip: u32,
    pub model_follow: u32,
    pub model_skip: u32,
    /// Leads a model answer left out or that failed checks; offered again next run.
    pub unlabeled: u32,
    pub failed_batches: u32,
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// Set when the model server refused for a reason later calls would share.
    pub stopped: Option<String>,
}

pub async fn screen(
    store: &Store,
    model: &str,
    company: CompanyId,
    opts: &Options,
) -> Result<Summary> {
    let _lock = store
        .try_lock("screen")
        .await?
        .context("another screen is running")?;
    let company = store.company(company).await?.context("no such company")?;
    let leads = store.leads_to_screen(company.id, opts.limit).await?;
    let questions = store.questions(company.id).await?;
    let offered = store.entities(company.id, &CONTEXT).await?;
    let entities: Vec<Entity> = offered
        .iter()
        .take(MAX_CONTEXT_ENTITIES)
        .map(|o| Entity {
            relation: o.relation,
            name: &o.name,
        })
        .collect();

    let mut summary = Summary::default();
    let mut ruled = Vec::new();
    let mut ask = Vec::new();
    let mut first_with_key: HashMap<String, i64> = HashMap::new();
    let mut copies: HashMap<i64, Vec<i64>> = HashMap::new();
    for l in &leads {
        let facts = LeadFacts {
            title: l.title.as_deref(),
            snippet: l.snippet.as_deref(),
            filing_cik: l.filing_cik,
            filing_form: l.filing_form.as_deref(),
        };
        match rule(&facts, company.cik) {
            RuleOutcome::Follow(why) => {
                summary.rule_follow += 1;
                ruled.push((l.id, Verdict::Follow, why));
            }
            RuleOutcome::Skip(why) => {
                summary.rule_skip += 1;
                ruled.push((l.id, Verdict::Skip, why));
            }
            RuleOutcome::AskModel => {
                let key = text_key(facts.title, facts.snippet);
                match first_with_key.get(&key) {
                    Some(first) => copies.entry(*first).or_default().push(l.id),
                    None => {
                        first_with_key.insert(key, l.id);
                        ask.push(l);
                    }
                }
            }
        }
    }

    if opts.dry_run {
        if let Some(chunk) = ask.chunks(opts.batch.max(1)).next() {
            let lead_in = lead_inputs(chunk);
            let input = Input {
                company: &company.name,
                entities: &entities,
                questions: &questions,
                leads: &lead_in,
            };
            let schema = screen_leads::schema(&input);
            let body = request_body(&screen_leads::request(model, &input, &schema));
            println!("{}", serde_json::to_string_pretty(&body)?);
        }
        summary.unlabeled = (ask.len() + copies.values().map(Vec::len).sum::<usize>()) as u32;
        return Ok(summary);
    }

    let rule_screens: Vec<NewScreen> = ruled
        .iter()
        .map(|(lead, verdict, why)| NewScreen {
            lead: *lead,
            verdict: *verdict,
            reason: why,
            labels: None,
            model_call: None,
            rule_version: RULE_VERSION,
        })
        .collect();
    store.save_screens(company.id, &rule_screens).await?;

    if ask.is_empty() {
        return Ok(summary);
    }
    let client = OpenAi::from_env()?;
    let question_ids: Vec<i64> = questions.iter().map(|(id, _)| *id).collect();
    let with_copies = |ids: &mut dyn Iterator<Item = i64>| -> u32 {
        ids.map(|id| 1 + copies.get(&id).map_or(0, Vec::len) as u32)
            .sum()
    };
    let batch = opts.batch.max(1);
    let batches = ask.chunks(batch);
    let total = batches.len();
    let (client, entities, questions, name) = (&client, &entities, &questions, &company.name);
    let mut calls = futures::stream::iter(batches.enumerate().map(|(n, chunk)| async move {
        let lead_in = lead_inputs(chunk);
        let input = Input {
            company: name,
            entities,
            questions,
            leads: &lead_in,
        };
        let started_at = Utc::now();
        let call = screen_leads::run(client, model, &input).await;
        (n, chunk, started_at, call)
    }))
    .buffer_unordered(CONCURRENCY);
    let mut waiting = with_copies(&mut ask.iter().map(|l| l.id));
    while let Some((n, chunk, started_at, call)) = calls.next().await {
        let here = with_copies(&mut chunk.iter().map(|l| l.id));
        waiting -= here;
        summary.input_tokens += u64::from(call.usage.input_tokens);
        summary.output_tokens += u64::from(call.usage.output_tokens);
        let call_id = store
            .log_model_call(&ModelCallLog {
                task: TASK,
                model: &call.model,
                request: &call.request,
                response: call.response.as_ref(),
                error: call.result.as_ref().err().map(|e| e.to_string()),
                input_tokens: call.usage.input_tokens,
                output_tokens: call.usage.output_tokens,
                started_at,
            })
            .await?;

        let raw = match call.result {
            Ok(raw) => raw,
            Err(e) => {
                tracing::error!(batch = n + 1, error = %e, "screening batch failed");
                summary.failed_batches += 1;
                summary.unlabeled += here;
                if e.stops_run() {
                    summary.stopped = Some(e.to_string());
                    summary.unlabeled += waiting;
                    break;
                }
                continue;
            }
        };

        let offered: Vec<i64> = chunk.iter().map(|l| l.id).collect();
        let checked = validate(&raw, &offered, &question_ids);
        for r in &checked.rejected {
            tracing::warn!(batch = n + 1, "{r}");
        }
        let screens: Vec<NewScreen> = checked
            .labels
            .iter()
            .flat_map(|(lead, labels)| {
                let same = copies.get(lead).into_iter().flatten();
                std::iter::once(lead).chain(same).map(move |id| NewScreen {
                    lead: *id,
                    verdict: decide(labels),
                    reason: &labels.reason,
                    labels: Some(labels),
                    model_call: Some(call_id),
                    rule_version: RULE_VERSION,
                })
            })
            .collect();
        store.save_screens(company.id, &screens).await?;
        for s in &screens {
            match s.verdict {
                Verdict::Follow => summary.model_follow += 1,
                Verdict::Skip => summary.model_skip += 1,
            }
        }
        summary.unlabeled += with_copies(&mut checked.missing.iter().copied());
        tracing::info!(
            batch = n + 1,
            of = total,
            labeled = screens.len(),
            missing = checked.missing.len(),
            "screened"
        );
    }
    Ok(summary)
}

fn lead_inputs<'a>(leads: &[&'a LeadToScreen]) -> Vec<LeadIn<'a>> {
    leads
        .iter()
        .map(|l| LeadIn {
            id: l.id,
            site: l.site.as_deref(),
            title: l.title.as_deref(),
            text: l.snippet.as_deref(),
            published_at: l.published_at,
        })
        .collect()
}
