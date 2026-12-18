//! The `overview` job: write the sentences that open the primer, from what the filings say and
//! what has been found since. Each run is a `decision`; the newest one that kept any is shown.

use std::collections::BTreeSet;

use anyhow::Result;
use domain::headline::Pick;
use domain::overview::{RULE_VERSION, Source, decide};
use domain::verdict::RawVerdict;
use serde_json::json;

use crate::agents::openai::{OpenAi, request_body};
use crate::agents::write_overview::{self, AnswerIn, ClaimIn, Input, NamedIn, NoteIn, TASK};
use crate::store::Store;
use crate::store::model::{CompanyRow, DecisionLog};

pub enum Mode {
    Preview,
    Refresh,
    Force,
}

pub async fn write(store: &Store, model: &str, c: &CompanyRow, mode: Mode) -> Result<()> {
    let notes = store.business_notes(c.id).await?;
    let named = store.business(c.id).await?;
    if notes.is_empty() && named.is_empty() {
        eprintln!("{}: overview: no annual report read yet", c.name);
        return Ok(());
    }
    let figures: Vec<Pick> = match store.figures(c.id).await? {
        Some(v) => serde_json::from_value(v)?,
        None => Vec::new(),
    };
    let mut answers = Vec::new();
    for q in store.question_verdicts(c.id).await? {
        if let Some(v) = q.verdict {
            let v: RawVerdict = serde_json::from_value(v)?;
            answers.push((q.text, v.conclusion));
        }
    }
    let mut ids: BTreeSet<i64> = figures.iter().map(|p| p.claim_id).collect();
    ids.extend(
        answers
            .iter()
            .flat_map(|(_, p)| p.claim_ids.iter().copied()),
    );
    let ids: Vec<i64> = ids.into_iter().collect();
    let reports: Vec<_> = store
        .reports(&[], &ids)
        .await?
        .into_iter()
        .filter(|r| ids.contains(&r.id))
        .collect();
    let live = |id: &i64| reports.iter().any(|r| r.id == *id);

    let input = Input {
        company: &c.name,
        notes: notes
            .iter()
            .map(|n| NoteIn {
                id: format!("n{}", n.id),
                kind: &n.kind,
                subject: &n.subject,
                quote: &n.quote,
            })
            .collect(),
        named: named
            .iter()
            .filter(|n| n.relation != "product")
            .map(|n| NamedIn {
                id: format!("e{}", n.id),
                relation: &n.relation,
                name: &n.name,
                detail: n.detail.as_deref(),
            })
            .collect(),
        claims: reports
            .iter()
            .map(|r| ClaimIn {
                id: format!("c{}", r.id),
                statement: &r.statement,
                source: r.form.as_deref().unwrap_or(&r.site),
                published: r.published.map(|d| d.date_naive().to_string()),
            })
            .collect(),
        answers: answers
            .iter()
            .map(|(question, p)| AnswerIn {
                question,
                conclusion: &p.text,
                source_ids: p
                    .claim_ids
                    .iter()
                    .filter(|id| live(id))
                    .map(|id| format!("c{id}"))
                    .collect(),
            })
            .collect(),
    };
    let inputs = serde_json::to_value(&input)?;
    if matches!(mode, Mode::Refresh)
        && store.last_inputs(c.id, TASK, RULE_VERSION).await?.as_ref() == Some(&inputs)
    {
        return Ok(());
    }
    if matches!(mode, Mode::Preview) {
        let schema = write_overview::schema(&input);
        let body = request_body(&write_overview::request(model, &input, &schema));
        println!("{}", serde_json::to_string_pretty(&body)?);
        return Ok(());
    }

    let client = OpenAi::from_env()?;
    let call = write_overview::run(&client, model, &input).await;
    let call_id = store.log_model_call(TASK, &call).await?;
    let raw = call.result?;

    let sources: Vec<Source> = notes
        .iter()
        .map(|n| Source {
            id: format!("n{}", n.id),
            text: n.quote.clone(),
        })
        .chain(named.iter().map(|n| Source {
            id: format!("e{}", n.id),
            text: format!("{} {}", n.detail.as_deref().unwrap_or(""), n.quote),
        }))
        .chain(reports.iter().map(|r| Source {
            id: format!("c{}", r.id),
            text: format!("{} {}", r.statement, r.quote),
        }))
        .collect();
    let (kept, rejected) = decide(&raw, &sources);
    store
        .save_decision(&DecisionLog {
            kind: TASK,
            company: Some(c.id),
            model_call: Some(call_id),
            inputs,
            outcome: json!({ "sentences": kept, "rejected": rejected }),
            reason: None,
            rule_version: RULE_VERSION,
        })
        .await?;
    for r in &rejected {
        eprintln!("  dropped: {} ({})", r.text, r.reason);
    }
    eprintln!(
        "{}: overview: {} of {} sentences kept",
        c.name,
        kept.len(),
        raw.sentences.len()
    );
    for s in &kept {
        eprintln!("  {} [{}]", s.text, s.source_ids.join(" "));
    }
    Ok(())
}
