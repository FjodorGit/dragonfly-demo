//! The `questions` job: propose open questions from what was read, and keep those code accepts.
//! A company without questions reads general news only; this is how it gets its first ones.

use std::collections::HashMap;

use anyhow::{Context, Result};
use chrono::Utc;
use domain::questions::{MAX_ACTIVE, MIN_CLAIMS, RULE_VERSION, decide};
use serde_json::json;

use crate::agents::openai::{OpenAi, request_body};
use crate::agents::propose_questions::{self, ClaimIn, Input, TASK};
use crate::store::model::{DecisionLog, ModelCallLog};
use crate::store::{CompanyId, Store};

/// Claims offered, and at most this many from one article.
const MAX_CLAIMS: i64 = 240;
const PER_DOCUMENT: i64 = 6;

pub async fn propose(store: &Store, model: &str, company: CompanyId, dry_run: bool) -> Result<()> {
    let c = store.company(company).await?.context("no such company")?;
    let questions = store.questions(company).await?;
    if questions.len() >= MAX_ACTIVE {
        eprintln!(
            "{}: questions: {} open, no room for more",
            c.name,
            questions.len()
        );
        return Ok(());
    }
    let evidence = store
        .question_evidence(company, MAX_CLAIMS, PER_DOCUMENT)
        .await?;
    if evidence.len() < MIN_CLAIMS {
        eprintln!(
            "{}: questions: only {} claims read so far",
            c.name,
            evidence.len()
        );
        return Ok(());
    }
    let claims: Vec<ClaimIn> = evidence
        .iter()
        .map(|e| ClaimIn {
            id: e.id,
            statement: &e.statement,
            claim_type: &e.claim_type,
            topics: &e.topics,
            site: &e.site,
            published: e.published.map(|d| d.to_string()),
        })
        .collect();
    let input = Input {
        company: &c.name,
        questions: &questions,
        claims: &claims,
    };
    if dry_run {
        let schema = propose_questions::schema(&input);
        let body = request_body(&propose_questions::request(model, &input, &schema));
        println!("{}", serde_json::to_string_pretty(&body)?);
        return Ok(());
    }

    let client = OpenAi::from_env()?;
    let started_at = Utc::now();
    let call = propose_questions::run(&client, model, &input).await;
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

    let sites: HashMap<i64, String> = evidence.iter().map(|e| (e.id, e.site.clone())).collect();
    let existing: Vec<String> = questions.iter().map(|(_, t)| t.clone()).collect();
    let proposals = decide(&raw, &sites, &existing);
    let accepted: Vec<_> = proposals.iter().filter(|p| p.rejection.is_none()).collect();
    let ids = store
        .save_proposed_questions(company, call_id, &accepted)
        .await?;
    store
        .save_decision(&DecisionLog {
            kind: TASK,
            company: Some(company),
            model_call: Some(call_id),
            inputs: json!({
                "open_questions": questions,
                "claim_ids": evidence.iter().map(|e| e.id).collect::<Vec<_>>(),
            }),
            outcome: json!({ "proposals": proposals, "question_ids": ids }),
            reason: None,
            rule_version: RULE_VERSION,
        })
        .await?;

    eprintln!(
        "{}: questions: {} proposed from {} claims, {} accepted",
        c.name,
        proposals.len(),
        evidence.len(),
        ids.len()
    );
    for p in &proposals {
        let verdict = p.rejection.unwrap_or("accepted");
        eprintln!(
            "  [{verdict}] {} ({} claims, {} sites)\n      {}",
            p.text,
            p.claim_ids.len(),
            p.sources,
            p.why
        );
    }
    Ok(())
}
