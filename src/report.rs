//! A self-contained HTML page comparing extraction runs over the same documents.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use anyhow::Result;

use crate::store::Store;
use crate::store::claims::{
    ArticleScore, DocumentBrief, ExtractionRunId, RunClaim, RunInfo, RunLabel, RunReading,
};

/// USD per million input and output tokens, from third-party listings; matched by prefix.
const PRICES: &[(&str, f64, f64)] = &[("gpt-6.1-terra", 1.00, 5.00), ("gpt-6-luna", 0.10, 0.50)];

struct Run {
    info: RunInfo,
    readings: Vec<RunReading>,
    claims: Vec<RunClaim>,
    labels: Vec<RunLabel>,
    scores: Vec<ArticleScore>,
}

pub fn cost(model: &str, input: i64, output: i64) -> Option<f64> {
    PRICES
        .iter()
        .find(|(m, _, _)| model.starts_with(m))
        .map(|(_, i, o)| (input as f64 * i + output as f64 * o) / 1e6)
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub async fn compare(store: &Store, runs: &[ExtractionRunId]) -> Result<String> {
    let mut loaded = Vec::new();
    for id in runs {
        loaded.push(Run {
            info: store.extraction_run(*id).await?,
            readings: store.run_readings(*id).await?,
            claims: store.run_claims(*id).await?,
            labels: store.run_labels(*id).await?,
            scores: store.run_scores(*id).await?,
        });
    }
    let doc_ids: BTreeSet<i64> = loaded
        .iter()
        .flat_map(|r| r.readings.iter().map(|x| x.document))
        .collect();
    let docs = store
        .documents_brief(&doc_ids.into_iter().collect::<Vec<_>>())
        .await?;

    let mut h = String::new();
    h.push_str(HEAD);
    let names: Vec<String> = loaded
        .iter()
        .map(|r| match &r.info.label {
            Some(l) => format!("{} (run {}, {l})", r.info.model, r.info.id),
            None => format!("{} (run {})", r.info.model, r.info.id),
        })
        .collect();
    writeln!(h, "<h1>Claim extraction: {}</h1>", esc(&names.join(" vs ")))?;
    writeln!(
        h,
        "<p class=note>{} documents, the highest-ranked story each, read oldest first. Each run keeps its own topics and metrics. \
         A claim is kept only if its quote is in the text the model read, its number and scale are in the quote, and every id was offered. \
         Topics and metrics marked * are proposals used by one source only. Costs use third-party list prices.</p>",
        docs.len()
    )?;

    h.push_str("<h2>Summary</h2><table class=summary><tr><th></th>");
    for n in &names {
        write!(h, "<th>{}</th>", esc(n))?;
    }
    h.push_str("</tr>");
    type Row<'a> = (&'a str, Box<dyn Fn(&Run) -> String>);
    let rows: Vec<Row> = vec![
        (
            "documents read",
            Box::new(|r: &Run| {
                let failed = r.readings.iter().filter(|x| x.error.is_some()).count();
                format!(
                    "{}{}",
                    r.readings.len() - failed,
                    if failed > 0 {
                        format!(" ({failed} failed)")
                    } else {
                        String::new()
                    }
                )
            }),
        ),
        (
            "claims kept",
            Box::new(|r: &Run| {
                r.claims
                    .iter()
                    .filter(|c| c.rejection.is_none())
                    .count()
                    .to_string()
            }),
        ),
        (
            "claims rejected",
            Box::new(|r: &Run| {
                let mut by: BTreeMap<&str, usize> = BTreeMap::new();
                for c in r.claims.iter().filter_map(|c| c.rejection.as_deref()) {
                    *by.entry(c).or_default() += 1;
                }
                let total: usize = by.values().sum();
                let parts: Vec<String> = by.iter().map(|(k, v)| format!("{v} {k}")).collect();
                if total == 0 {
                    "0".into()
                } else {
                    format!("{total}: {}", parts.join(", "))
                }
            }),
        ),
        (
            "with a figure",
            Box::new(|r: &Run| {
                r.claims
                    .iter()
                    .filter(|c| c.rejection.is_none() && c.figure.is_some())
                    .count()
                    .to_string()
            }),
        ),
        (
            "on an open question",
            Box::new(|r: &Run| {
                r.claims
                    .iter()
                    .filter(|c| c.rejection.is_none() && !c.questions.is_empty())
                    .count()
                    .to_string()
            }),
        ),
        (
            "claim types",
            Box::new(|r: &Run| {
                let mut by: BTreeMap<&str, usize> = BTreeMap::new();
                for c in r.claims.iter().filter(|c| c.rejection.is_none()) {
                    *by.entry(&c.claim_type).or_default() += 1;
                }
                by.iter()
                    .map(|(k, v)| format!("{v} {k}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            }),
        ),
        (
            "topics (active)",
            Box::new(|r: &Run| label_count(&r.labels, "topic")),
        ),
        (
            "metrics (active)",
            Box::new(|r: &Run| label_count(&r.labels, "metric")),
        ),
        (
            "tokens in / out",
            Box::new(|r: &Run| {
                let (i, o) = tokens(r);
                format!("{i} / {o}")
            }),
        ),
        (
            "cost",
            Box::new(|r: &Run| {
                let (i, o) = tokens(r);
                cost(&r.info.model, i, o).map_or("?".into(), |c| format!("${c:.3}"))
            }),
        ),
        (
            "seconds per document",
            Box::new(|r: &Run| {
                let s: Vec<f64> = r.readings.iter().filter_map(|x| x.seconds).collect();
                if s.is_empty() {
                    "?".into()
                } else {
                    format!("{:.0}", s.iter().sum::<f64>() / s.len() as f64)
                }
            }),
        ),
    ];
    for (label, f) in &rows {
        write!(h, "<tr><th>{label}</th>")?;
        for r in &loaded {
            write!(h, "<td>{}</td>", esc(&f(r)))?;
        }
        h.push_str("</tr>");
    }
    h.push_str("</table>");

    scores_table(&mut h, &loaded, &docs)?;

    h.push_str("<h2>Documents</h2>");
    for d in &docs {
        let title = d.title.as_deref().unwrap_or(&d.url);
        write!(
            h,
            "<section><h3><a href=\"{}\">{}</a></h3><p class=meta>{} · {} · {}",
            esc(&d.url),
            esc(title),
            esc(d.site.as_deref().unwrap_or("")),
            esc(&d.kind),
            d.published_at
                .map(|p| p.date_naive().to_string())
                .unwrap_or_default(),
        )?;
        if let Some(x) = loaded
            .iter()
            .find_map(|r| r.readings.iter().find(|x| x.document == d.id))
        {
            write!(
                h,
                " · read {} ({} chars) · document {}",
                x.passage_method, x.passage_chars, d.id
            )?;
        }
        write!(h, " · headline screen: {}", esc(&screen(d)))?;
        h.push_str("</p><div class=cols>");
        for r in &loaded {
            h.push_str("<div class=col>");
            write!(h, "<h4>{}</h4>", esc(&r.info.model))?;
            match r.readings.iter().find(|x| x.document == d.id) {
                None => h.push_str("<p class=note>not read</p>"),
                Some(x) if x.error.is_some() => write!(
                    h,
                    "<p class=rejected>failed: {}</p>",
                    esc(x.error.as_deref().unwrap_or(""))
                )?,
                Some(x) => {
                    write!(
                        h,
                        "<p class=sum>{}</p>",
                        esc(x.summary.as_deref().unwrap_or(""))
                    )?;
                    h.push_str("<p class=scores>");
                    for s in r.scores.iter().filter(|s| s.document == d.id) {
                        write!(
                            h,
                            "<span title=\"{}\">Q{} <b>{}</b></span>",
                            esc(&s.reason),
                            s.question,
                            s.relevance
                        )?;
                    }
                    write!(
                        h,
                        "<span title=\"{}\">general <b>{}</b></span></p><ul class=why>",
                        esc(x.general_reason.as_deref().unwrap_or("")),
                        x.general_relevance.map_or("?".into(), |g| g.to_string())
                    )?;
                    for s in r
                        .scores
                        .iter()
                        .filter(|s| s.document == d.id && !s.reason.is_empty())
                    {
                        write!(h, "<li>Q{}: {}</li>", s.question, esc(&s.reason))?;
                    }
                    if let Some(g) = x.general_reason.as_deref().filter(|g| !g.is_empty()) {
                        write!(h, "<li>general: {}</li>", esc(g))?;
                    }
                    h.push_str("</ul>");
                    for c in r.claims.iter().filter(|c| c.document == d.id) {
                        claim(&mut h, c)?;
                    }
                }
            }
            h.push_str("</div>");
        }
        h.push_str("</div></section>");
    }

    h.push_str("<h2>Vocabulary</h2><div class=cols>");
    for r in &loaded {
        write!(h, "<div class=col><h4>{}</h4>", esc(&r.info.model))?;
        for kind in ["topic", "metric"] {
            write!(
                h,
                "<table class=vocab><tr><th>{kind}</th><th>claims</th><th>sources</th></tr>"
            )?;
            for l in r.labels.iter().filter(|l| l.kind == kind) {
                let unit = l
                    .unit
                    .as_deref()
                    .map(|u| format!(" [{u}]"))
                    .unwrap_or_default();
                let star = if l.state == "proposed" { "*" } else { "" };
                write!(
                    h,
                    "<tr><td>{}{}{star}</td><td>{}</td><td>{}</td></tr>",
                    esc(&l.name),
                    esc(&unit),
                    l.claims,
                    l.sources
                )?;
            }
            h.push_str("</table>");
        }
        h.push_str("</div>");
    }
    h.push_str("</div></body></html>\n");
    Ok(h)
}

/// What the headline screen followed a document's lead for.
fn screen(d: &DocumentBrief) -> String {
    if d.screen_method.as_deref() == Some("rule") {
        return "the company's own report".into();
    }
    let mut parts: Vec<String> = d.screen_questions.iter().map(|q| format!("Q{q}")).collect();
    if d.screen_general == Some(true) {
        parts.push("general".into());
    }
    if parts.is_empty() {
        "not followed".into()
    } else {
        format!("followed for {}", parts.join(", "))
    }
}

/// Every document's article scores side by side, with the headline screen's verdict.
fn scores_table(h: &mut String, runs: &[Run], docs: &[DocumentBrief]) -> std::fmt::Result {
    let questions: BTreeSet<i64> = runs
        .iter()
        .flat_map(|r| r.scores.iter().map(|s| s.question))
        .collect();
    h.push_str("<h2>Article scores</h2><p class=note>0 to 100, from the text each model read; hover a score for its reason.</p><table class=scoretable><tr><th>document</th><th>headline screen</th>");
    for r in runs {
        let span = questions.len() + 1;
        write!(h, "<th colspan={span}>{}</th>", esc(&r.info.model))?;
    }
    h.push_str("</tr><tr><th></th><th></th>");
    for _ in runs {
        for q in &questions {
            write!(h, "<th>Q{q}</th>")?;
        }
        h.push_str("<th>general</th>");
    }
    h.push_str("</tr>");
    for d in docs {
        let title: String = d
            .title
            .as_deref()
            .unwrap_or(&d.url)
            .chars()
            .take(70)
            .collect();
        write!(
            h,
            "<tr><td>{}</td><td>{}</td>",
            esc(&title),
            esc(&screen(d))
        )?;
        for r in runs {
            for q in &questions {
                match r
                    .scores
                    .iter()
                    .find(|s| s.document == d.id && s.question == *q)
                {
                    Some(s) => write!(
                        h,
                        "<td title=\"{}\" class=n>{}</td>",
                        esc(&s.reason),
                        s.relevance
                    )?,
                    None => h.push_str("<td class=n>–</td>"),
                }
            }
            match r
                .readings
                .iter()
                .find(|x| x.document == d.id)
                .and_then(|x| x.general_relevance.map(|g| (g, x)))
            {
                Some((g, x)) => write!(
                    h,
                    "<td title=\"{}\" class=n>{g}</td>",
                    esc(x.general_reason.as_deref().unwrap_or(""))
                )?,
                None => h.push_str("<td class=n>–</td>"),
            }
        }
        h.push_str("</tr>");
    }
    h.push_str("</table>");
    Ok(())
}

fn tokens(r: &Run) -> (i64, i64) {
    r.readings.iter().fold((0, 0), |(i, o), x| {
        (
            i + i64::from(x.input_tokens.unwrap_or(0)),
            o + i64::from(x.output_tokens.unwrap_or(0)),
        )
    })
}

fn label_count(labels: &[RunLabel], kind: &str) -> String {
    let all = labels.iter().filter(|l| l.kind == kind).count();
    let active = labels
        .iter()
        .filter(|l| l.kind == kind && l.state == "active")
        .count();
    format!("{all} ({active})")
}

fn claim(h: &mut String, c: &RunClaim) -> std::fmt::Result {
    let class = if c.rejection.is_some() {
        "claim rejected"
    } else {
        "claim"
    };
    write!(
        h,
        "<div class=\"{class}\"><p><span class=type>{}</span> {}</p>",
        esc(&c.claim_type),
        esc(&c.statement)
    )?;
    write!(
        h,
        "<blockquote>{}</blockquote><p class=tags>",
        esc(&c.quote)
    )?;
    write!(
        h,
        "<span>subject: {}</span><span>by: {}</span>",
        esc(&c.subject),
        esc(&c.attributed_to)
    )?;
    if let Some(f) = &c.figure {
        write!(h, "<span class=fig>{}</span>", esc(f))?;
    }
    for t in &c.topics {
        write!(h, "<span class=topic>{}</span>", esc(t))?;
    }
    for q in &c.questions {
        write!(h, "<span class=q>{}</span>", esc(q))?;
    }
    if let Some(r) = &c.rejection {
        write!(h, "<span class=why>rejected: {}</span>", esc(r))?;
    }
    h.push_str("</p></div>");
    Ok(())
}

const HEAD: &str = r#"<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8"><title>Claim extraction comparison</title>
<meta name="viewport" content="width=device-width, initial-scale=1">
<style>
:root { color-scheme: light dark; --line: #8884; --muted: #888; --accent: #3b6fd4; --bad: #c0392b; }
body { font: 14px/1.45 system-ui, sans-serif; margin: 2rem auto; max-width: 1400px; padding: 0 1rem; }
h1 { font-size: 1.4rem; } h2 { margin-top: 2.5rem; border-bottom: 1px solid var(--line); }
h3 { font-size: 1rem; margin: 0 0 .2rem; } h4 { margin: 0 0 .5rem; color: var(--muted); font-weight: 600; }
a { color: var(--accent); } .note, .meta { color: var(--muted); }
table { border-collapse: collapse; } th, td { text-align: left; padding: .3rem .8rem .3rem 0; border-bottom: 1px solid var(--line); vertical-align: top; }
.summary td { min-width: 18rem; }
section { margin: 1.8rem 0; padding-top: 1rem; border-top: 1px solid var(--line); }
.cols { display: grid; grid-template-columns: repeat(auto-fit, minmax(380px, 1fr)); gap: 1.5rem; }
.sum { font-style: italic; }
.scores span { margin-right: .8rem; } .why { margin: .2rem 0 .8rem; padding-left: 1.1rem; color: var(--muted); font-size: .9em; }
.scoretable td.n { text-align: right; font-variant-numeric: tabular-nums; } .scoretable td, .scoretable th { padding-right: .6rem; }
.claim { margin: 0 0 .9rem; padding-left: .6rem; border-left: 3px solid var(--accent); }
.claim p { margin: .1rem 0; } .claim.rejected { border-color: var(--bad); opacity: .75; }
.type { font-size: .75rem; text-transform: uppercase; letter-spacing: .04em; color: var(--muted); }
blockquote { margin: .2rem 0; color: var(--muted); font-size: .9em; }
.tags span { display: inline-block; font-size: .8em; margin: .1rem .4rem .1rem 0; padding: 0 .35rem; border: 1px solid var(--line); border-radius: 3px; }
.tags .fig { border-color: var(--accent); } .tags .why { border-color: var(--bad); color: var(--bad); }
.vocab { margin-bottom: 1rem; width: 100%; }
</style></head><body>
"#;
