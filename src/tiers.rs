//! The `tiers` step: decide what kind of source each site is. Rules first (`domain::tier`), a
//! model for the rest; every decision is a `source_tier` row with the evidence it was made from.

use anyhow::Result;
use domain::tier::{Evidence, RULE_VERSION, Tier, by_rule};
use futures::StreamExt;
use serde_json::json;

use crate::agents::classify_sources::{self, TASK};
use crate::agents::openai::OpenAi;
use crate::report::cost;
use crate::store::Store;
use crate::store::model::CompanyRow;
use crate::store::tiers::NewTier;

/// Sites judged in one call.
const BATCH: usize = 20;
const CONCURRENCY: usize = 4;

/// `again` judges every site anew, not only those without a decision under these rules.
pub async fn classify(store: &Store, model: &str, c: &CompanyRow, again: bool) -> Result<()> {
    let sites = store.tier_evidence(c.id, RULE_VERSION, !again).await?;
    if sites.is_empty() {
        eprintln!("{}: tiers: every site is judged", c.name);
        return Ok(());
    }
    let mut ask = Vec::new();
    let mut by_rules = 0;
    for e in &sites {
        match by_rule(e) {
            Some((tier, reason)) => {
                save(store, e, tier, "rule", &reason, None).await?;
                by_rules += 1;
            }
            None => ask.push(e),
        }
    }
    let client = OpenAi::from_env()?;
    let mut answers = futures::stream::iter(ask.chunks(BATCH).map(|batch| {
        let client = &client;
        async move { (batch, classify_sources::run(client, model, batch).await) }
    }))
    .buffer_unordered(CONCURRENCY);
    let (mut judged, mut failed, mut input, mut output) = (0, 0, 0u64, 0u64);
    while let Some((batch, call)) = answers.next().await {
        input += u64::from(call.usage.input_tokens);
        output += u64::from(call.usage.output_tokens);
        let id = store.log_model_call(TASK, &call).await?;
        let raw = match call.result {
            Ok(raw) => raw,
            Err(e) if e.stops_run() => return Err(e.into()),
            Err(e) => {
                tracing::error!(error = %e, "classifying sources failed");
                failed += 1;
                continue;
            }
        };
        for r in &raw.sites {
            let (Some(e), Some(tier)) = (
                batch.iter().find(|e| e.site == r.site),
                Tier::parse(&r.tier),
            ) else {
                continue;
            };
            save(store, e, tier, "model", &r.reason, Some(id)).await?;
            judged += 1;
        }
    }
    eprintln!(
        "{}: tiers: {} sites, {by_rules} by rule, {judged} by {model}, {} left for the next run; {failed} failed calls{}",
        c.name,
        sites.len(),
        ask.len() - judged,
        cost(model, input as i64, output as i64)
            .map_or(String::new(), |c| format!(", about ${c:.2}")),
    );
    Ok(())
}

async fn save(
    store: &Store,
    e: &Evidence,
    tier: Tier,
    method: &str,
    reason: &str,
    model_call: Option<i64>,
) -> Result<()> {
    store
        .save_tier(&NewTier {
            site: &e.site,
            tier,
            method,
            reason,
            evidence: json!(e),
            model_call,
        })
        .await?;
    Ok(())
}
