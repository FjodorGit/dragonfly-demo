//! The `figures` job: compare the figures claims give for one metric, and mark those that were
//! replaced, outweighed or disputed.

use std::collections::BTreeMap;

use anyhow::{Context, Result};
use chrono::Utc;
use domain::figures::{Claim, Standing, decide};
use futures::StreamExt;

use crate::agents::compare_figures::{self, Input, TASK};
use crate::agents::openai::OpenAi;
use crate::report::cost;
use crate::store::Store;
use crate::store::model::{CompanyRow, ModelCallLog};

/// Claims compared at once; a metric with more is compared newest first, in parts.
const CALL_SIZE: usize = 40;
const CONCURRENCY: usize = 6;

pub async fn compare(store: &Store, model: &str, company: &CompanyRow) -> Result<()> {
    let _lock = store
        .try_lock("figures")
        .await?
        .context("figures are already being compared")?;
    let claims = store.figures_to_compare(company.id).await?;
    if claims.is_empty() {
        eprintln!("{}: figures: nothing new to compare", company.name);
        return Ok(());
    }
    let mut by_metric: BTreeMap<i64, Vec<&Claim>> = BTreeMap::new();
    for c in &claims {
        by_metric.entry(c.metric).or_default().push(c);
    }
    let mut calls: Vec<Vec<Vec<&Claim>>> = Vec::new();
    let mut size = CALL_SIZE;
    for group in by_metric
        .values()
        .flat_map(|g| g.chunks(CALL_SIZE))
        .map(<[_]>::to_vec)
    {
        if size + group.len() > CALL_SIZE {
            calls.push(Vec::new());
            size = 0;
        }
        size += group.len();
        calls.last_mut().expect("just pushed").push(group);
    }

    let client = OpenAi::from_env()?;
    let mut answers = futures::stream::iter(calls.iter().map(|groups| {
        let client = &client;
        async move {
            let input = Input {
                company: &company.name,
                groups,
            };
            let started_at = Utc::now();
            let call = compare_figures::run(client, model, &input).await;
            (groups, started_at, call)
        }
    }))
    .buffer_unordered(CONCURRENCY);
    let (mut failed, mut input, mut output) = (0, 0u64, 0u64);
    let mut found = Vec::new();
    while let Some((groups, started_at, call)) = answers.next().await {
        input += u64::from(call.usage.input_tokens);
        output += u64::from(call.usage.output_tokens);
        let id = store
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
            Err(e) if e.stops_run() => return Err(e.into()),
            Err(e) => {
                tracing::error!(error = %e, "comparing figures failed");
                failed += 1;
                continue;
            }
        };
        let offered: Vec<&Claim> = groups.iter().flatten().copied().collect();
        let (quantities, rest) = decide(&raw, &offered);
        store
            .save_figures(company.id, id, &quantities, &rest)
            .await?;
        found.extend(quantities);
    }
    eprintln!(
        "{}: figures: {} claims compared, {} quantities with differing figures; {failed} failed calls; {input} input / {output} output tokens{}",
        company.name,
        claims.len(),
        found.len(),
        cost(model, input as i64, output as i64)
            .map_or(String::new(), |c| format!(", about ${c:.2}")),
    );
    for q in &found {
        let of = |s: Standing| -> Vec<String> {
            q.values
                .iter()
                .filter(|(_, x)| *x == s)
                .filter_map(|(v, _)| claims.iter().find(|c| c.id == v.claim))
                .map(|c| format!("{} #{}", c.value, c.id))
                .collect()
        };
        eprintln!("  {}", q.name);
        for s in [
            Standing::Current,
            Standing::Disputed,
            Standing::Replaced,
            Standing::Outweighed,
        ] {
            let list = of(s);
            if !list.is_empty() {
                eprintln!("    {}: {}", s.as_str(), list.join(", "));
            }
        }
    }
    Ok(())
}
