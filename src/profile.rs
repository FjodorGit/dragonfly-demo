//! `company profile`: read the latest annual report and store the entities it names,
//! each with a quote that code found in the report.

use anyhow::{Context, Result, bail};
use chrono::Utc;
use domain::filing_profile::verify;
use serde_json::json;

use crate::agents::extract_profile::{self, Input, RULE_VERSION, TASK};
use crate::agents::openai::{OpenAi, request_body};
use crate::sources::entry::EntryPoints;
use crate::sources::ten_k::{html_to_text, sections};
use crate::store::document::NewDocument;
use crate::store::model::{DecisionLog, ModelCallLog};
use crate::store::{CompanyId, Store};

pub async fn profile(
    store: &Store,
    entry: &EntryPoints,
    model: &str,
    company: CompanyId,
    dry_run: bool,
) -> Result<()> {
    let company = store.company(company).await?.context("no such company")?;
    let cik = company
        .cik
        .context("company has no CIK; annual reports come from EDGAR")?;
    let report = entry
        .edgar
        .latest_annual_report(cik)
        .await?
        .context("no 10-K among the registrant's recent filings")?;
    let html = entry.edgar.document(&report.url).await?;
    let text = html_to_text(&html);
    let found = sections(&text);

    let named = [
        ("Business", found.business.clone()),
        ("Executive officers", found.executive_officers.clone()),
        ("Risk factors", found.risk_factors.clone()),
    ];
    for (name, range) in &named {
        match range {
            Some(r) => eprintln!("{name:<20} {:>7} chars", r.len()),
            None => eprintln!("{name:<20} not found"),
        }
    }
    // Some reports put the executive officers inside Item 1; don't send that text twice.
    let inside_business = |r: &std::ops::Range<usize>| {
        found
            .business
            .as_ref()
            .is_some_and(|b| b.start <= r.start && r.end <= b.end)
    };
    let parts: Vec<(&str, &str)> = named
        .iter()
        .filter_map(|(name, range)| {
            let range = range.clone()?;
            (*name == "Business" || !inside_business(&range)).then(|| (*name, &text[range]))
        })
        .collect();
    if found.business.is_none() {
        bail!(
            "Item 1 not found in {}; refusing to extract from the wrong text",
            report.url
        );
    }

    let filed = report.filing.filed.to_string();
    let document = store
        .save_document(&NewDocument {
            company: Some(company.id),
            url: report.url.as_str(),
            kind: "annual_report",
            title: Some(&format!(
                "{} {} filed {filed}",
                company.name, report.filing.form
            )),
            published_at: report
                .filing
                .filed
                .and_hms_opt(0, 0, 0)
                .map(|t| t.and_utc()),
            filing_accession: Some(&report.filing.accession),
            filing_form: Some(&report.filing.form),
            text: &text,
        })
        .await?;

    let input = Input {
        company: &company.name,
        form: &report.filing.form,
        filed: &filed,
        sections: &parts,
    };
    let (message, cut) = extract_profile::user_message(&input);
    if cut {
        eprintln!("sections cut at {} chars", extract_profile::MAX_INPUT_CHARS);
    }
    if dry_run {
        let schema = extract_profile::schema();
        let body = request_body(&extract_profile::request(model, message, &schema));
        println!("{}", serde_json::to_string_pretty(&body)?);
        eprintln!("document {document} stored; no model call made");
        return Ok(());
    }

    let client = OpenAi::from_env()?;
    let started_at = Utc::now();
    let call = extract_profile::run(&client, model, message).await;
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
    let raw = call.result.context("profile extraction failed")?;

    let verified = verify(&raw, &text);
    let added = store
        .add_filing_entities(company.id, document, &verified.entities)
        .await?;
    store
        .save_decision(&DecisionLog {
            kind: TASK,
            company: Some(company.id),
            model_call: Some(call_id),
            inputs: json!({
                "document_id": document,
                "sections": parts.iter().map(|(n, t)| json!({ "name": n, "chars": t.len() })).collect::<Vec<_>>(),
                "cut": cut,
            }),
            outcome: json!({ "raw": raw, "verified": verified }),
            reason: None,
            rule_version: RULE_VERSION,
        })
        .await?;

    eprintln!(
        "{} entities verified ({added} new), {} rejected; {} input / {} output tokens",
        verified.entities.len(),
        verified.rejected.len(),
        call.usage.input_tokens,
        call.usage.output_tokens,
    );
    for r in &verified.rejected {
        eprintln!("  rejected: {r}");
    }
    Ok(())
}
