//! Two jobs: `split` has a model split open questions into the questions they ask, and `link`
//! finds the claims that help answer each.

use std::collections::BTreeMap;

use anyhow::{Context, Result};
use chrono::Utc;
use domain::subquestions::{Claim, SPLIT_VERSION, Subquestion, check_links, check_split};
use futures::StreamExt;
use serde_json::json;

use crate::agents::openai::OpenAi;
use crate::agents::{link_claims, split_questions};
use crate::report::cost;
use crate::store::Store;
use crate::store::model::{CompanyRow, DecisionLog, ModelCallLog};

const BATCH: usize = 15;
/// Batches in flight at once.
const CONCURRENCY: usize = 6;

/// Splits the open questions not split yet, or all of them `again`.
pub async fn split(store: &Store, model: &str, company: &CompanyRow, again: bool) -> Result<()> {
    let done = store.subquestions(company.id).await?;
    let questions: Vec<(i64, String)> = store
        .questions(company.id)
        .await?
        .into_iter()
        .filter(|(id, _)| again || !done.iter().any(|s| s.question_id == *id))
        .collect();
    if questions.is_empty() {
        return Ok(());
    }
    let client = OpenAi::from_env()?;
    let started_at = Utc::now();
    let call = split_questions::run(&client, model, &company.name, &questions).await;
    let call_id = store
        .log_model_call(&ModelCallLog {
            task: split_questions::TASK,
            model: &call.model,
            request: &call.request,
            response: call.response.as_ref(),
            error: call.result.as_ref().err().map(|e| e.to_string()),
            input_tokens: call.usage.input_tokens,
            output_tokens: call.usage.output_tokens,
            started_at,
        })
        .await?;
    let raw = call.result.context("splitting the questions failed")?;
    let splits = check_split(&raw, &questions);
    store.save_split(call_id, &splits).await?;
    store
        .save_decision(&DecisionLog {
            kind: split_questions::TASK,
            company: Some(company.id),
            model_call: Some(call_id),
            inputs: json!({ "questions": questions }),
            outcome: json!({ "splits": splits }),
            reason: None,
            rule_version: SPLIT_VERSION,
        })
        .await?;
    for ((id, text), s) in questions.iter().zip(&splits) {
        println!("Q{id}. {text}");
        for (n, sub) in s.subquestions.iter().enumerate() {
            println!("  {}. {sub}", n + 1);
        }
    }
    eprintln!(
        "{}: {} questions split into {}; {} input / {} output tokens",
        company.name,
        questions.len(),
        splits.iter().map(|s| s.subquestions.len()).sum::<usize>(),
        call.usage.input_tokens,
        call.usage.output_tokens,
    );
    Ok(())
}

/// Checks up to `limit` claims against the subquestions they were not checked against yet, those
/// from the articles that matter most first.
pub async fn link(store: &Store, model: &str, company: &CompanyRow, limit: usize) -> Result<()> {
    let _lock = store
        .try_lock("link")
        .await?
        .context("claims are already being linked")?;
    let claims = store.claims_to_link(company.id, limit as i64).await?;
    if claims.is_empty() {
        eprintln!("{}: link: no new claims or questions", company.name);
        return Ok(());
    }
    let all: Vec<Subquestion> = store
        .subquestions(company.id)
        .await?
        .into_iter()
        .map(|s| Subquestion {
            id: s.id,
            text: s.text,
        })
        .collect();
    let mut by_missing: BTreeMap<&[i64], Vec<&Claim>> = BTreeMap::new();
    for (c, missing) in &claims {
        by_missing.entry(missing).or_default().push(c);
    }
    let batches: Vec<(Vec<Subquestion>, &[&Claim])> = by_missing
        .iter()
        .flat_map(|(missing, claims)| claims.chunks(BATCH).map(move |b| (*missing, b)))
        .map(|(missing, batch)| {
            let offered = all.iter().filter(|s| missing.contains(&s.id)).cloned();
            (offered.collect(), batch)
        })
        .collect();

    let client = OpenAi::from_env()?;
    let mut calls = futures::stream::iter(batches.iter().map(|(offered, batch)| {
        let client = &client;
        async move {
            let input = link_claims::Input {
                company: &company.name,
                questions: offered,
                claims: batch,
            };
            let started_at = Utc::now();
            let call = link_claims::run(client, model, &input).await;
            (offered, *batch, started_at, call)
        }
    }))
    .buffer_unordered(CONCURRENCY);
    let (mut checked, mut helping, mut failed, mut input, mut output) = (0, 0, 0, 0u64, 0u64);
    while let Some((offered, batch, started_at, call)) = calls.next().await {
        input += u64::from(call.usage.input_tokens);
        output += u64::from(call.usage.output_tokens);
        let call_id = store
            .log_model_call(&ModelCallLog {
                task: link_claims::TASK,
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
            Err(e) if e.stops_run() => return Err(e.into()),
            Err(e) => {
                tracing::error!(model, error = %e, "linking batch failed");
                failed += 1;
                continue;
            }
        };
        let links = check_links(&raw, batch, offered);
        let ids: Vec<i64> = offered.iter().map(|s| s.id).collect();
        store.save_links(call_id, &ids, &links).await?;
        checked += links.len();
        helping += links.iter().filter(|(_, l)| !l.is_empty()).count();
    }
    eprintln!(
        "{}: link: {checked} of {} claims checked, {helping} help answer a question; {failed} failed batches; {input} input / {output} output tokens{}",
        company.name,
        claims.len(),
        cost(model, input as i64, output as i64)
            .map_or(String::new(), |c| format!(", about ${c:.2}")),
    );
    Ok(())
}
