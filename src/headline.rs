//! The `headline` job: pick the figures that open the primer. Each run is a `decision`; the
//! newest one that kept any is shown.

use anyhow::Result;
use chrono::Utc;
use domain::claims::ClaimType;
use domain::headline::{Offer, RULE_VERSION, decide};
use domain::tools::is_stale;
use serde_json::json;

use crate::agents::openai::{OpenAi, request_body};
use crate::agents::pick_headline::{self, ClaimIn, Input, TASK};
use crate::store::Store;
use crate::store::model::{CompanyRow, DecisionLog, ModelCallLog};

const MAX_CLAIMS: i64 = 200;
const PER_DOCUMENT: i64 = 8;

pub async fn pick(store: &Store, model: &str, c: &CompanyRow, dry_run: bool) -> Result<()> {
    let mut claims = store
        .headline_candidates(c.id, MAX_CLAIMS, PER_DOCUMENT)
        .await?;
    claims.retain(|x| {
        ClaimType::parse(&x.claim_type).is_some_and(|t| !is_stale(t, x.published, Utc::now()))
    });
    if claims.is_empty() {
        eprintln!("{}: headline: no current figures read so far", c.name);
        return Ok(());
    }
    let questions = store.questions(c.id).await?;
    let offered: Vec<ClaimIn> = claims
        .iter()
        .map(|x| ClaimIn {
            id: x.id,
            statement: &x.statement,
            figure: format!(
                "{} {} {}",
                x.value,
                x.scale.as_deref().filter(|s| *s != "one").unwrap_or(""),
                x.unit.as_deref().unwrap_or("")
            ),
            period: x.period.as_deref(),
            attributed_to: &x.attributed_to,
            source: &x.source,
            published: x.published.map(|d| d.date_naive().to_string()),
        })
        .collect();
    let input = Input {
        company: &c.name,
        questions: &questions,
        claims: &offered,
    };
    if dry_run {
        let schema = pick_headline::schema(&input);
        let body = request_body(&pick_headline::request(model, &input, &schema));
        println!("{}", serde_json::to_string_pretty(&body)?);
        return Ok(());
    }

    let client = OpenAi::from_env()?;
    let started_at = Utc::now();
    let call = pick_headline::run(&client, model, &input).await;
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
    let raw = call.result?;

    let offers: Vec<Offer> = claims
        .iter()
        .map(|x| Offer {
            id: x.id,
            value: x.value,
            statement: x.statement.clone(),
            quote: x.quote.clone(),
        })
        .collect();
    let (kept, rejected) = decide(&raw, &offers);
    store
        .save_decision(&DecisionLog {
            kind: TASK,
            company: Some(c.id),
            model_call: Some(call_id),
            inputs: json!({ "claim_ids": offers.iter().map(|o| o.id).collect::<Vec<_>>() }),
            outcome: json!({ "picks": kept, "rejected": rejected, "ranked": raw.picks }),
            reason: None,
            rule_version: RULE_VERSION,
        })
        .await?;
    for r in &rejected {
        eprintln!("  dropped #{}: {}", r.claim_id, r.reason);
    }
    eprintln!(
        "{}: headline: {} of {} figures kept",
        c.name,
        kept.len(),
        offers.len()
    );
    for p in &kept {
        eprintln!("  #{} {}\n      {}", p.claim_id, p.caption, p.why);
    }
    Ok(())
}
