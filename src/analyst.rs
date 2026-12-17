//! The `analyze` job: an analyst agent argues each open question both ways through the database
//! tools; code checks every citation and figure, measures each side's evidence, and keeps the
//! verdict with its problems.

use std::collections::HashMap;
use std::fmt::Write;

use anyhow::Result;
use chrono::Utc;
use domain::claims::ClaimType;
use domain::tools::is_stale;
use domain::verdict::{
    Citable, Evidence, Problem, RULE_VERSION, RawVerdict, Strength, check, strength,
    without_problems,
};
use serde::Serialize;
use serde_json::{Value, json};

use crate::agents::analyst::{self, TASK};
use crate::agents::openai::{OpenAi, output};
use crate::store::Store;
use crate::store::analysis::NewAnalysis;
use crate::store::model::{CompanyRow, ModelCallLog};
use crate::store::tools::ClaimRow;
use crate::tools::{Tools, definitions};

/// Model turns per question, the last one without tools.
const MAX_TURNS: usize = 12;
/// Tool calls per question before the agent must answer.
const MAX_TOOL_CALLS: usize = 20;
/// Times the agent may fix an answer code rejected.
const MAX_REPAIRS: usize = 1;

pub struct Outcome {
    pub question: i64,
    pub analysis: i64,
    pub status: &'static str,
    pub verdict: Option<RawVerdict>,
    pub strength: Option<Sides>,
    pub problems: Vec<Vec<Problem>>,
    pub tool_calls: usize,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Sides {
    pub supports: Strength,
    pub contradicts: Strength,
}

pub async fn analyze(
    store: &Store,
    client: &OpenAi,
    model: &str,
    company: &CompanyRow,
    question: (i64, &str),
) -> Result<Outcome> {
    let (qid, text) = question;
    let agent = format!("analyst/q{qid}");
    let tools = Tools {
        store,
        company: company.id,
        agent: &agent,
    };
    let defs = definitions();
    let schema = analyst::schema();
    let today = Utc::now().date_naive().to_string();
    let mut input = vec![
        json!({"role": "system", "content": analyst::instructions()}),
        json!({"role": "user", "content": analyst::user_message(qid, text, &company.name, &today)}),
    ];
    let mut shown: HashMap<i64, Citable> = HashMap::new();
    let mut out = Outcome {
        question: qid,
        analysis: 0,
        status: "failed",
        verdict: None,
        strength: None,
        problems: vec![],
        tool_calls: 0,
        input_tokens: 0,
        output_tokens: 0,
        error: None,
    };
    let mut calls = Vec::new();
    let mut repairs = 0;

    for turn in 0..MAX_TURNS {
        let final_turn = turn + 1 == MAX_TURNS || out.tool_calls >= MAX_TOOL_CALLS;
        let body = analyst::body(model, &input, &defs, &schema, final_turn);
        let started_at = Utc::now();
        let (response, usage, result) = client.respond(&body).await;
        out.input_tokens += u64::from(usage.input_tokens);
        out.output_tokens += u64::from(usage.output_tokens);
        calls.push(
            store
                .log_model_call(&ModelCallLog {
                    task: TASK,
                    model,
                    request: &body,
                    response: response.as_ref(),
                    error: result.as_ref().err().map(|e| e.to_string()),
                    input_tokens: usage.input_tokens,
                    output_tokens: usage.output_tokens,
                    started_at,
                })
                .await?,
        );
        let json = match result {
            Ok(j) => j,
            Err(e) => {
                out.error = Some(e.to_string());
                break;
            }
        };
        let items: Vec<Value> = json["output"].as_array().cloned().unwrap_or_default();
        let wanted: Vec<Value> = items
            .iter()
            .filter(|i| i["type"] == "function_call")
            .cloned()
            .collect();
        input.extend(items);

        if !wanted.is_empty() {
            for c in wanted {
                let name = c["name"].as_str().unwrap_or_default();
                let args: Value = c["arguments"]
                    .as_str()
                    .and_then(|a| serde_json::from_str(a).ok())
                    .unwrap_or(Value::Null);
                let answer = if out.tool_calls >= MAX_TOOL_CALLS {
                    json!({"status": "error", "note": "tool budget spent; answer now"})
                } else {
                    out.tool_calls += 1;
                    tools.call(name, &args).await
                };
                remember(&answer, &mut shown);
                input.push(json!({
                    "type": "function_call_output",
                    "call_id": c["call_id"],
                    "output": answer.to_string(),
                }));
            }
            continue;
        }

        let raw: RawVerdict = match output(&json) {
            Ok(v) => v,
            Err(e) if repairs < MAX_REPAIRS => {
                repairs += 1;
                input.push(feedback(json!({ "error": e.to_string() })));
                continue;
            }
            Err(e) => {
                out.error = Some(e.to_string());
                break;
            }
        };
        let problems = check(&raw, qid, &shown);
        if problems.is_empty() {
            out.status = if repairs > 0 { "repaired" } else { "accepted" };
            out.verdict = Some(raw);
            break;
        }
        out.problems.push(problems.clone());
        if repairs < MAX_REPAIRS {
            repairs += 1;
            input.push(feedback(json!({ "problems": problems })));
            continue;
        }
        match without_problems(&raw, &problems) {
            Some(v) => {
                out.status = "partial";
                out.verdict = Some(v);
            }
            None => out.error = Some("the balance itself failed the checks".into()),
        }
        break;
    }
    if out.verdict.is_none() && out.error.is_none() {
        out.error = Some(format!("no answer within {MAX_TURNS} turns"));
    }

    let mut citations: Vec<(i64, &str)> = Vec::new();
    if let Some(v) = &out.verdict {
        for (side, points) in [
            ("balance", std::slice::from_ref(&v.balance)),
            ("supports", &v.supports[..]),
            ("contradicts", &v.contradicts[..]),
        ] {
            for p in points {
                citations.extend(p.claim_ids.iter().map(|id| (*id, side)));
            }
        }
        let rows = store
            .claim_rows(&citations.iter().map(|(id, _)| *id).collect::<Vec<_>>())
            .await?;
        let by_id: HashMap<i64, &ClaimRow> = rows.iter().map(|r| (r.id, r)).collect();
        let side = |s: &str| {
            let mut ids: Vec<i64> = citations
                .iter()
                .filter(|(_, x)| *x == s)
                .map(|(id, _)| *id)
                .collect();
            ids.sort_unstable();
            ids.dedup();
            strength(
                ids.iter()
                    .filter_map(|id| by_id.get(id))
                    .map(|c| evidence(c)),
            )
        };
        out.strength = Some(Sides {
            supports: side("supports"),
            contradicts: side("contradicts"),
        });
    }
    out.analysis = store
        .save_analysis(&NewAnalysis {
            company: company.id,
            question: qid,
            model,
            status: out.status,
            verdict: out.verdict.as_ref().map(|v| json!(v)),
            problems: json!(out.problems),
            strength: out.strength.as_ref().map(|s| json!(s)),
            model_calls: &calls,
            tool_calls: out.tool_calls as i32,
            error: out.error.as_deref(),
            rule_version: RULE_VERSION,
            citations: &citations,
        })
        .await?;
    Ok(out)
}

/// Code's message to the agent after a rejected answer.
fn feedback(what: Value) -> Value {
    let note = "Your answer failed the checks below. Fix those points and answer again: cite only \
                claim ids a tool returned, use only figures the cited claims state, and drop a point \
                no claim supports. You may search again.";
    json!({"role": "developer", "content": json!({ "note": note, "found": what }).to_string()})
}

/// Claims in a tool answer become citable, with the numbers they state.
fn remember(answer: &Value, shown: &mut HashMap<i64, Citable>) {
    for c in answer["data"].as_array().into_iter().flatten() {
        let (Some(id), Some(statement), Some(quote)) = (
            c["id"].as_i64(),
            c["statement"].as_str(),
            c["quote"].as_str(),
        ) else {
            continue;
        };
        shown.insert(id, Citable::new(statement, quote, c["value"].as_f64()));
    }
}

fn evidence(c: &ClaimRow) -> Evidence<'_> {
    let t = ClaimType::parse(&c.claim_type).unwrap_or(ClaimType::Rumor);
    Evidence {
        site: c.site.as_deref().unwrap_or(&c.url),
        primary: c.own_report
            || matches!(
                c.source_kind.as_str(),
                "filing" | "annual_report" | "proxy_statement"
            ),
        weak: matches!(t, ClaimType::Opinion | ClaimType::Rumor),
        stale: is_stale(t, c.published, Utc::now()),
    }
}

/// The verdicts as markdown, every citation resolved to its source and quote.
pub async fn report(
    store: &Store,
    company: &CompanyRow,
    outcomes: &[(String, Outcome)],
) -> Result<String> {
    let mut md = format!(
        "# {}: the open questions, for and against\n\n",
        company.name
    );
    let mut cited: Vec<i64> = Vec::new();
    for (question, o) in outcomes {
        writeln!(md, "## Q{}. {question}\n", o.question)?;
        let Some(v) = &o.verdict else {
            writeln!(
                md,
                "*No verdict: {}*\n",
                o.error.as_deref().unwrap_or("unknown")
            )?;
            continue;
        };
        let cite = |ids: &[i64]| {
            ids.iter()
                .map(|i| format!("[#{i}]"))
                .collect::<Vec<_>>()
                .join("")
        };
        writeln!(
            md,
            "**Balance.** {} {}\n",
            v.balance.text,
            cite(&v.balance.claim_ids)
        )?;
        if let Some(s) = &o.strength {
            writeln!(
                md,
                "| Evidence | claims | sources | primary | opinion or rumour | stale |\n|---|---|---|---|---|---|"
            )?;
            for (name, x) in [
                ("For the worry", &s.supports),
                ("Against it", &s.contradicts),
            ] {
                writeln!(
                    md,
                    "| {name} | {} | {} | {} | {} | {} |",
                    x.claims, x.sites, x.primary, x.weak, x.stale
                )?;
            }
            md.push('\n');
        }
        for (name, points) in [("For", &v.supports), ("Against", &v.contradicts)] {
            writeln!(md, "**{name}**\n")?;
            if points.is_empty() {
                md.push_str("- (none found)\n");
            }
            for p in points.iter() {
                writeln!(md, "- {} {}", p.text, cite(&p.claim_ids))?;
            }
            md.push('\n');
        }
        if !v.gaps.is_empty() {
            md.push_str("**Gaps**\n\n");
            for g in &v.gaps {
                writeln!(md, "- {g}")?;
            }
            md.push('\n');
        }
        let check = match (o.status, o.problems.first()) {
            (_, None) => "passed the citation check first time".to_string(),
            ("repaired", Some(p)) => format!("fixed {} problems the citation check found", p.len()),
            (_, Some(_)) => format!(
                "{} points dropped after the citation check",
                o.problems.last().map_or(0, Vec::len)
            ),
        };
        writeln!(
            md,
            "*{} · {} tool calls · {check}*\n",
            o.status, o.tool_calls
        )?;
        for p in std::iter::once(&v.balance)
            .chain(&v.supports)
            .chain(&v.contradicts)
        {
            cited.extend(&p.claim_ids);
        }
    }
    cited.sort_unstable();
    cited.dedup();
    md.push_str("## Claims cited\n\n");
    for c in store.claim_rows(&cited).await? {
        writeln!(
            md,
            "- **[#{}]** {} ({}, {}{}): \"{}\" <{}>",
            c.id,
            c.site.as_deref().unwrap_or("?"),
            c.source_kind,
            c.published
                .map(|d| d.date_naive().to_string())
                .unwrap_or_else(|| "undated".into()),
            if c.own_report { ", company filing" } else { "" },
            c.quote.replace('\n', " "),
            c.url
        )?;
    }
    Ok(md)
}
