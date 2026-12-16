//! `company people`: a cheap model groups stored people that are the same person and names
//! the form news uses; code checks each group, then merges.

use anyhow::{Context, Result};
use chrono::Utc;
use domain::people::validate;
use serde_json::json;

use crate::agents::openai::{OpenAi, request_body};
use crate::agents::resolve_people::{self, Input, RULE_VERSION, TASK};
use crate::store::model::{DecisionLog, ModelCallLog};
use crate::store::{CompanyId, Store};

pub async fn resolve(store: &Store, model: &str, company: CompanyId, dry_run: bool) -> Result<()> {
    let company = store.company(company).await?.context("no such company")?;
    let people = store.people_to_resolve(company.id).await?;
    if people.is_empty() {
        eprintln!("no executives or board members stored");
        return Ok(());
    }
    let input = Input {
        company: &company.name,
        people: &people,
    };
    if dry_run {
        let schema = resolve_people::schema(&input);
        println!(
            "{}",
            serde_json::to_string_pretty(&request_body(&resolve_people::request(
                model, &input, &schema
            )))?
        );
        return Ok(());
    }

    let client = OpenAi::from_env()?;
    let started_at = Utc::now();
    let call = resolve_people::run(&client, model, &input).await;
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
    let raw = call.result.context("people resolution failed")?;

    let resolution = validate(&raw, &people);
    let merged = store.apply_resolution(&resolution.groups).await?;
    store
        .save_decision(&DecisionLog {
            kind: TASK,
            company: Some(company.id),
            model_call: Some(call_id),
            inputs: json!({ "people": people }),
            outcome: json!({ "raw": raw, "resolution": resolution }),
            reason: None,
            rule_version: RULE_VERSION,
        })
        .await?;

    let name = |id: i64| {
        people
            .iter()
            .find(|p| p.id == id)
            .map_or("?", |p| p.name.as_str())
    };
    for g in &resolution.groups {
        if !g.merge.is_empty() || g.search_name != name(g.keep) {
            let merged: Vec<&str> = g.merge.iter().map(|id| name(*id)).collect();
            eprintln!(
                "{:<24} search as {:<22} merged {:?}",
                name(g.keep),
                g.search_name,
                merged
            );
        }
    }
    for r in &resolution.rejected {
        eprintln!("  rejected: {r}");
    }
    eprintln!(
        "{} people, {merged} duplicates merged; {} input / {} output tokens",
        people.len(),
        call.usage.input_tokens,
        call.usage.output_tokens
    );
    Ok(())
}
