//! Which answers to write again. An answer behind on a rule, a retired claim or a replaced figure
//! is written again at once; one behind only on new facts is first reviewed against them, and
//! written again only if they lean against it.

use std::collections::{BTreeMap, HashMap};

use anyhow::{Context, Result};
use chrono::Utc;
use domain::review::{Effect, MAX_FACTS, RawReview, tally};
use domain::verdict::RawVerdict;
use serde_json::{Value, json};

use crate::agents::openai::OpenAi;
use crate::agents::review_answer::{self, NewFact, TASK};
use crate::analyst::Why;
use crate::evidence::Subquestion;
use crate::store::Store;
use crate::store::analysis::{Due, NewReview};
use crate::store::model::CompanyRow;
use crate::store::tools::ClaimRow;

/// The questions to answer now, each with why. Reviews run here; a review that fails is
/// reported and its question left for the next run.
pub async fn plan(
    store: &Store,
    client: &OpenAi,
    model: &str,
    c: &CompanyRow,
    due: &[Due],
    subquestions: &[Subquestion],
) -> (Vec<(i64, Why)>, usize) {
    let mut jobs = Vec::new();
    let mut failed = 0;
    for d in due {
        let why = match d.reason.as_str() {
            "new_facts" => review(store, client, model, c, d, subquestions).await,
            "review" => pending(store, d).await.map(Some),
            _ => Ok(Some(Why {
                reason: d.reason.clone(),
                ..Why::default()
            })),
        };
        match why {
            Ok(Some(why)) => jobs.push((d.question, why)),
            Ok(None) => {}
            Err(e) => {
                eprintln!("{}: review of Q{}: {e:#}", c.name, d.question);
                failed += 1;
            }
        }
    }
    (jobs, failed)
}

/// Judge the facts the answer has not seen; a new answer only if they lean against it.
async fn review(
    store: &Store,
    client: &OpenAi,
    model: &str,
    c: &CompanyRow,
    due: &Due,
    subquestions: &[Subquestion],
) -> Result<Option<Why>> {
    let analysis = due.analysis.context("new facts but no answer")?;
    let pairs = store.unconsidered(analysis).await?;
    let mut save = NewReview {
        analysis,
        judgements: json!([]),
        confirms: 0,
        undermines: 0,
        neutral: 0,
        outcome: "holds",
        summary: None,
        model_call: None,
    };
    if pairs.is_empty() {
        store.save_review(&save).await?;
        return Ok(None);
    }
    let claims = store
        .claim_rows(&pairs.iter().map(|p| p.1).collect::<Vec<_>>())
        .await?;
    let facts = representatives(&pairs, &claims);

    let (verdict, at) = store.verdict_of(analysis).await?;
    let verdict: RawVerdict = serde_json::from_value(verdict)?;
    let question = store
        .question_rows(c.id)
        .await?
        .into_iter()
        .find(|q| q.id == due.question)
        .context("question gone")?
        .text;
    let offered: Vec<NewFact> = facts
        .iter()
        .map(|r| NewFact {
            claim_id: r.id,
            statement: &r.statement,
            quote: &r.quote,
            claim_type: &r.claim_type,
            attributed_to: r.attributed_to.as_deref(),
            source: r.site.as_deref().unwrap_or(&r.source_kind),
            own_report: r.own_report,
            published: r.published.map(|d| d.date_naive().to_string()),
        })
        .collect();
    let input = review_answer::Input {
        company: &c.name,
        question: &question,
        answer: as_read(&verdict, subquestions),
        answered_on: at.date_naive().to_string(),
        today: Utc::now().date_naive().to_string(),
        facts: &offered,
    };
    let call = review_answer::run(client, model, &input).await;
    let call_id = store.log_model_call(TASK, &call).await?;
    let raw: RawReview = call.result?;

    let ids: Vec<i64> = offered.iter().map(|f| f.claim_id).collect();
    let (kept, t) = tally(&raw, &ids);
    let rewrite = t.rewrite();
    save.judgements = json!(kept);
    save.confirms = t.confirms as i32;
    save.undermines = t.undermines as i32;
    save.neutral = t.neutral as i32;
    save.outcome = if rewrite { "rewrite" } else { "holds" };
    save.summary = Some(&raw.summary);
    save.model_call = Some(call_id);
    let id = store.save_review(&save).await?;
    eprintln!(
        "{}: Q{} review: {} confirm, {} undermine, {} neutral, {} unjudged; {}. {}",
        c.name,
        due.question,
        t.confirms,
        t.undermines,
        t.neutral,
        t.unjudged.len(),
        save.outcome,
        raw.summary
    );
    Ok(rewrite.then(|| Why {
        reason: "review".into(),
        review: Some(id),
        since_last_answer: Some(since(&verdict, &raw.summary, &kept)),
    }))
}

/// A review found the answer outdated, but the new one was never written.
async fn pending(store: &Store, due: &Due) -> Result<Why> {
    let id = due.review.context("no review")?;
    let (judgements, summary) = store.review_row(id).await?;
    let (verdict, _) = store.verdict_of(due.analysis.context("no answer")?).await?;
    let verdict: RawVerdict = serde_json::from_value(verdict)?;
    let kept: Vec<domain::review::Judgement> = serde_json::from_value(judgements)?;
    Ok(Why {
        reason: "review".into(),
        review: Some(id),
        since_last_answer: Some(since(&verdict, summary.as_deref().unwrap_or(""), &kept)),
    })
}

/// What the analyst is told about the answer it replaces.
fn since(old: &RawVerdict, summary: &str, judged: &[domain::review::Judgement]) -> Value {
    let against: Vec<Value> = judged
        .iter()
        .filter(|j| j.effect == Effect::Undermines)
        .map(|j| json!({ "claim_id": j.claim_id, "why": j.reason }))
        .collect();
    json!({
        "previous_conclusion": old.conclusion.text,
        "what_changed": summary,
        "undermining_claims": against,
    })
}

/// One claim per fact, the newest facts first: the company's own report if there is one, else
/// the newest report.
fn representatives<'a>(pairs: &[(i64, i64)], claims: &'a [ClaimRow]) -> Vec<&'a ClaimRow> {
    let by_id: HashMap<i64, &ClaimRow> = claims.iter().map(|r| (r.id, r)).collect();
    let mut order = Vec::new();
    let mut best: BTreeMap<i64, &ClaimRow> = BTreeMap::new();
    for (fact, claim) in pairs {
        let Some(&r) = by_id.get(claim) else { continue };
        match best.get(fact) {
            None => {
                order.push(*fact);
                best.insert(*fact, r);
            }
            Some(b) if (r.own_report, r.published) > (b.own_report, b.published) => {
                best.insert(*fact, r);
            }
            Some(_) => {}
        }
    }
    order
        .into_iter()
        .take(MAX_FACTS)
        .map(|f| best[&f])
        .collect()
}

/// The answer as the reader sees it: the conclusion, then the points under each subquestion.
fn as_read(v: &RawVerdict, subquestions: &[Subquestion]) -> Value {
    let parts: Vec<Value> = v
        .answers
        .iter()
        .map(|a| {
            let text = subquestions
                .iter()
                .find(|s| s.id == a.subquestion_id)
                .map(|s| s.text.as_str());
            let points: Vec<&str> = a.points.iter().map(|p| p.text.as_str()).collect();
            json!({ "subquestion": text, "points": points })
        })
        .collect();
    json!({ "conclusion": v.conclusion.text, "in_detail": parts, "gaps": v.gaps })
}
