//! The `facts` job: claims that assert the same fact become one, with the origin of each.
//! `sample` groups a few sets with one or more models and only reports.

use std::collections::HashMap;
use std::fmt::Write;

use anyhow::{Context, Result};
use chrono::Utc;
use domain::facts::{Checked, Claim, Fact, Set, candidates, validate};
use futures::StreamExt;

use crate::agents::group_claims::{self, Input, TASK};
use crate::agents::openai::{Call, OpenAi};
use crate::report::cost;
use crate::store::Store;
use crate::store::model::{CompanyRow, ModelCallId, ModelCallLog};

/// Claims and stored facts in one call; small sets share one.
const CALL_SIZE: usize = 40;
/// Calls in flight at once. Sets are disjoint, so their order does not matter.
const CONCURRENCY: usize = 6;
const SHOWN: i64 = 15;

#[derive(Debug, Default)]
struct Totals {
    facts: usize,
    missing: usize,
    failed_calls: usize,
    input_tokens: u64,
    output_tokens: u64,
}

pub async fn group(store: &Store, model: &str, company: &CompanyRow) -> Result<()> {
    let _lock = store
        .try_lock("facts")
        .await?
        .context("another grouping is running")?;
    let claims = store.claims_to_group(company.id, true).await?;
    if claims.is_empty() {
        eprintln!("{}: facts: no new claims", company.name);
        return Ok(());
    }
    let known = store.known_facts(company.id).await?;
    let sets = candidates(&claims, &known);
    let (alone, open): (Vec<&Set>, Vec<&Set>) = sets.iter().partition(|s| s.is_alone());
    let single: Vec<Fact> = alone
        .iter()
        .flat_map(|s| &s.claims)
        .map(|c| Fact::alone(c, &company.name))
        .collect();
    store.save_facts(company.id, None, &single).await?;

    let mut totals = Totals::default();
    if !open.is_empty() {
        let client = OpenAi::from_env()?;
        let batches = pack(&open);
        let mut calls = ask(&client, model, company, &batches);
        while let Some((batch, started_at, call)) = calls.next().await {
            let Some((id, c)) =
                settle(store, company, &batch, started_at, call, &mut totals).await?
            else {
                continue;
            };
            store.save_facts(company.id, Some(id), &c.facts).await?;
            for r in &c.rejected {
                tracing::warn!("{r}");
            }
        }
    }
    eprintln!(
        "{}: facts: {} claims; {} resemble nothing, {} compared into {} facts; {} left out, {} failed calls; {} input / {} output tokens{}",
        company.name,
        claims.len(),
        single.len(),
        claims.len() - single.len(),
        totals.facts,
        totals.missing,
        totals.failed_calls,
        totals.input_tokens,
        totals.output_tokens,
        price(model, &totals),
    );
    for f in store.repeated_facts(company.id, SHOWN).await? {
        eprintln!(
            "  {:>2} sites {:>2} origins {:>2} claims  {}",
            f.sites, f.origins, f.claims, f.statement
        );
    }
    Ok(())
}

/// Whole sets per call, up to `CALL_SIZE`; a larger set gets its own.
fn pack<'a>(sets: &[&'a Set<'a>]) -> Vec<Vec<&'a Set<'a>>> {
    let mut batches: Vec<Vec<&Set>> = Vec::new();
    let mut size = 0;
    for s in sets {
        match batches.last_mut() {
            Some(b) if size + s.size() <= CALL_SIZE => {
                b.push(s);
                size += s.size();
            }
            _ => {
                batches.push(vec![s]);
                size = s.size();
            }
        }
    }
    batches
}

type Answer<'a> = (
    Vec<&'a Set<'a>>,
    chrono::DateTime<Utc>,
    Call<domain::facts::RawFacts>,
);

fn ask<'a>(
    client: &'a OpenAi,
    model: &'a str,
    company: &'a CompanyRow,
    batches: &'a [Vec<&'a Set<'a>>],
) -> impl futures::Stream<Item = Answer<'a>> + Unpin {
    Box::pin(
        futures::stream::iter(batches)
            .map(move |sets| async move {
                let input = Input {
                    company: &company.name,
                    sets,
                };
                let started_at = Utc::now();
                let call = group_claims::run(client, model, &input).await;
                (sets.clone(), started_at, call)
            })
            .buffer_unordered(CONCURRENCY),
    )
}

/// Logs the call and checks its answer; None if it failed, so its claims are offered again.
async fn settle(
    store: &Store,
    company: &CompanyRow,
    sets: &[&Set<'_>],
    started_at: chrono::DateTime<Utc>,
    call: Call<domain::facts::RawFacts>,
    totals: &mut Totals,
) -> Result<Option<(ModelCallId, Checked)>> {
    totals.input_tokens += u64::from(call.usage.input_tokens);
    totals.output_tokens += u64::from(call.usage.output_tokens);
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
    match call.result {
        Ok(raw) => {
            let checked = validate(&raw, sets, &company.name);
            totals.facts += checked.facts.len();
            totals.missing += checked.missing.len();
            Ok(Some((id, checked)))
        }
        Err(e) if e.stops_run() => Err(e.into()),
        Err(e) => {
            tracing::error!(error = %e, "grouping call failed");
            totals.failed_calls += 1;
            Ok(None)
        }
    }
}

fn price(model: &str, t: &Totals) -> String {
    cost(model, t.input_tokens as i64, t.output_tokens as i64)
        .map_or(String::new(), |c| format!(", about ${c:.3}"))
}

pub struct Sample<'a> {
    /// About this many claims, in whole sets.
    pub claims: usize,
    pub seed: u64,
    /// Only sets with a claim containing this.
    pub about: Option<&'a str>,
    pub models: &'a [String],
    /// Only describe the sets; no model call.
    pub dry_run: bool,
}

/// Groups some of the sets all claims fall into, as if none were grouped yet. Stores only the
/// model calls.
pub async fn sample(store: &Store, company: &CompanyRow, opts: &Sample<'_>) -> Result<String> {
    let claims = store.claims_to_group(company.id, false).await?;
    let sets = candidates(&claims, &[]);
    let mut open: Vec<&Set> = sets.iter().filter(|s| !s.is_alone()).collect();
    let mut md = format!(
        "# {}: grouping claims into facts\n\n{} claims: {} resemble nothing, the others fall into {} sets of up to {} claims, {} calls for all.\n\n",
        company.name,
        claims.len(),
        sets.len() - open.len(),
        open.len(),
        open.iter().map(|s| s.size()).max().unwrap_or(0),
        pack(&open).len(),
    );
    if let Some(about) = opts.about {
        let about = about.to_lowercase();
        open.retain(|s| {
            s.claims
                .iter()
                .any(|c| c.statement.to_lowercase().contains(&about))
        });
    }
    open.sort_by_key(|s| shuffled(s.claims[0].id as u64, opts.seed));
    let mut size = 0;
    open.retain(|s| {
        let fits = size < opts.claims;
        size += if fits { s.size() } else { 0 };
        fits
    });
    if opts.dry_run {
        for s in &open {
            for c in &s.claims {
                writeln!(md, "- #{} {}", c.id, c.statement)?;
            }
            md.push('\n');
        }
        return Ok(md);
    }

    let client = OpenAi::from_env()?;
    let by_id: HashMap<i64, &Claim> = claims.iter().map(|c| (c.id, c)).collect();
    let batches = pack(&open);
    let mut pairs: Vec<Vec<(i64, i64)>> = Vec::new();
    for model in opts.models {
        let mut totals = Totals::default();
        let mut facts = Vec::new();
        let mut rejected = Vec::new();
        let mut calls = ask(&client, model, company, &batches);
        while let Some((batch, started_at, call)) = calls.next().await {
            if let Some((_, c)) =
                settle(store, company, &batch, started_at, call, &mut totals).await?
            {
                facts.extend(c.facts);
                rejected.extend(c.rejected);
            }
        }
        facts.sort_by_key(|f| (std::cmp::Reverse(f.members.len()), f.members[0].claim));
        writeln!(
            md,
            "## {model}\n\n{size} claims in {} sets became {} facts; {} left out, {} failed calls; {} input / {} output tokens{}.\n",
            open.len(),
            totals.facts,
            totals.missing,
            totals.failed_calls,
            totals.input_tokens,
            totals.output_tokens,
            price(model, &totals),
        )?;
        for f in &facts {
            writeln!(
                md,
                "**{}** ({} claims, {} origins)\n",
                f.statement,
                f.members.len(),
                f.origins()
            )?;
            for m in &f.members {
                let c = by_id[&m.claim];
                writeln!(
                    md,
                    "- #{} [{}; {}] {}",
                    c.id,
                    m.origin,
                    c.site.as_deref().unwrap_or("?"),
                    c.statement
                )?;
            }
            md.push('\n');
        }
        for r in &rejected {
            writeln!(md, "- rejected: {r}")?;
        }
        pairs.push(joined(&facts));
    }
    if let [a, b] = &pairs[..] {
        writeln!(
            md,
            "\n## Agreement\n\n{} pairs of claims joined by both, {} only by {}, {} only by {}.",
            a.iter().filter(|p| b.contains(p)).count(),
            a.iter().filter(|p| !b.contains(p)).count(),
            opts.models[0],
            b.iter().filter(|p| !a.contains(p)).count(),
            opts.models[1],
        )?;
    }
    Ok(md)
}

/// Every two claims of one fact.
fn joined(facts: &[Fact]) -> Vec<(i64, i64)> {
    let mut out = Vec::new();
    for f in facts {
        let mut ids: Vec<i64> = f.members.iter().map(|m| m.claim).collect();
        ids.sort_unstable();
        for (i, a) in ids.iter().enumerate() {
            out.extend(ids[i + 1..].iter().map(|b| (*a, *b)));
        }
    }
    out
}

/// A repeatable random order (splitmix64).
fn shuffled(id: u64, seed: u64) -> u64 {
    let mut z = id.wrapping_add((seed + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15));
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}
