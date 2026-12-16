//! `company select`: a model picks which related entities to search for; code checks the
//! answer, stores it as a decision and rewrites the company's queries.

use anyhow::{Context, Result, bail};
use chrono::Utc;
use domain::entity::Relation;
use domain::plan::{Candidate, plan};
use domain::selection::validate;
use serde_json::json;

use crate::agents::openai::{OpenAi, request_body};
use crate::agents::select_entities::{self, Input, RULE_VERSION, TASK};
use crate::store::model::{DecisionLog, ModelCallLog};
use crate::store::{CompanyId, Store};

const OFFERED: [Relation; 5] = [
    Relation::Product,
    Relation::Subsidiary,
    Relation::Executive,
    Relation::Competitor,
    Relation::Partner,
];

pub async fn select(store: &Store, model: &str, company: CompanyId, dry_run: bool) -> Result<()> {
    let company = store.company(company).await?.context("no such company")?;
    let offered = store.entities(company.id, &OFFERED).await?;
    let questions = store.questions(company.id).await?;
    if questions.is_empty() {
        bail!(
            "company {} has no open questions; add some with `dragonfly question add`",
            company.id
        );
    }
    let input = Input {
        company: &company.name,
        offered: &offered,
        questions: &questions,
    };

    if dry_run {
        let schema = select_entities::schema(&input);
        let body = request_body(&select_entities::request(model, &input, &schema));
        println!("{}", serde_json::to_string_pretty(&body)?);
        return Ok(());
    }

    let client = OpenAi::from_env()?;
    let started_at = Utc::now();
    let call = select_entities::run(&client, model, &input).await;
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
    let raw = call.result.context("entity selection failed")?;

    let selection = validate(&raw, &offered);
    store
        .add_model_entities(company.id, &selection.proposals)
        .await?;
    let candidates: Vec<Candidate> = selection
        .picks
        .iter()
        .map(|(_, c)| c.clone())
        .chain(selection.proposals.iter().cloned())
        .collect();
    let planned = plan(&company.name, company.cik, &candidates);
    let added = store.save_plan(company.id, &planned).await?;

    store
        .save_decision(&DecisionLog {
            kind: TASK,
            company: Some(company.id),
            model_call: Some(call_id),
            inputs: json!({
                "entity_ids": offered.iter().map(|o| o.id).collect::<Vec<_>>(),
                "question_ids": questions.iter().map(|(id, _)| id).collect::<Vec<_>>(),
            }),
            outcome: json!({ "raw": raw, "accepted": selection, "queries": planned.len() }),
            reason: None,
            rule_version: RULE_VERSION,
        })
        .await?;

    eprintln!(
        "{} picks, {} proposals, {} rejected; {} active queries ({added} new); {} input / {} output tokens",
        selection.picks.len(),
        selection.proposals.len(),
        selection.rejected.len(),
        planned.len(),
        call.usage.input_tokens,
        call.usage.output_tokens,
    );
    for r in &selection.rejected {
        eprintln!("  rejected: {r}");
    }
    Ok(())
}
