//! The gold set for the third decision, what the reader needs to know: which figures open the
//! primer, and which questions the system adds. `export` writes candidates without the system's
//! choices; `score` compares the labels with what the system shows now.

use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::path::Path;

use anyhow::Result;
use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::store::Store;
use crate::store::model::CompanyRow;

/// Candidates offered for labelling besides the figures shown: the most relevant first.
const CANDIDATES: usize = 30;

const HEADER: &str = "\
# What a portfolio manager needs to know first.
# For each figure, set `need` to whether it belongs among the few that open the primer:
#   must     they need it before reading on
#   useful   good to have up front, but not essential
#   no       does not belong up front
# For each question the system proposed, set `keep` to yes or no: should it be one of the
# open questions (at most six)?
# Write why in `note`. Leave a label empty to skip. `dragonfly eval export` keeps what you wrote
# and adds new candidates; the system's choices are never shown here.

";

#[derive(Serialize, Deserialize, Default)]
struct NeedsFile {
    #[serde(default, rename = "figure")]
    figures: Vec<Figure>,
    #[serde(default, rename = "question")]
    questions: Vec<Question>,
}

#[derive(Serialize, Deserialize)]
struct Figure {
    claim: i64,
    statement: String,
    figure: String,
    period: String,
    source: String,
    published: String,
    #[serde(default)]
    need: String,
    #[serde(default)]
    note: String,
}

#[derive(Serialize, Deserialize)]
struct Question {
    text: String,
    why: String,
    claims: usize,
    sites: usize,
    #[serde(default)]
    keep: String,
    #[serde(default)]
    note: String,
}

#[derive(Deserialize)]
struct Proposal {
    text: String,
    why: String,
    claim_ids: Vec<i64>,
    sources: usize,
    rejection: Option<String>,
}

fn path(dir: &Path) -> std::path::PathBuf {
    dir.join("needs.toml")
}

fn read(dir: &Path) -> Result<NeedsFile> {
    let p = path(dir);
    if !p.exists() {
        return Ok(NeedsFile::default());
    }
    Ok(toml::from_str(&std::fs::read_to_string(&p)?)?)
}

/// The claims of the figures the primer opens with now.
async fn shown(store: &Store, c: &CompanyRow) -> Result<Vec<i64>> {
    let picks = store.figures(c.id).await?.unwrap_or_default();
    Ok(picks
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p["claim_id"].as_i64())
        .collect())
}

/// Each proposed question once, with code's last verdict: accepted if it ever was.
async fn proposals(store: &Store, c: &CompanyRow) -> Result<BTreeMap<String, Proposal>> {
    let mut out: BTreeMap<String, Proposal> = BTreeMap::new();
    for v in store.question_proposals(c.id).await? {
        let p: Proposal = serde_json::from_value(v)?;
        let accepted = out.get(&p.text).is_some_and(|o| o.rejection.is_none());
        if !accepted {
            out.insert(p.text.clone(), p);
        }
    }
    Ok(out)
}

pub async fn export(store: &Store, c: &CompanyRow, dir: &Path) -> Result<()> {
    let mut file = read(dir)?;

    let shown: HashSet<i64> = shown(store, c).await?.into_iter().collect();
    let known: HashSet<i64> = file.figures.iter().map(|f| f.claim).collect();
    let candidates = store.headline_candidates(c.id, 200, 8).await?;
    let mut added = 0;
    for (i, x) in candidates.into_iter().enumerate() {
        if known.contains(&x.id) || (i >= CANDIDATES && !shown.contains(&x.id)) {
            continue;
        }
        file.figures.push(Figure {
            claim: x.id,
            statement: x.statement,
            figure: [
                Some(format!("{}", x.value)),
                x.scale.filter(|s| s != "one"),
                x.unit,
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" "),
            period: x.period.unwrap_or_default(),
            source: x.source,
            published: x
                .published
                .map(|d| d.date_naive().to_string())
                .unwrap_or_default(),
            need: String::new(),
            note: String::new(),
        });
        added += 1;
    }
    // By claim, so the order does not give away the system's choice.
    file.figures.sort_by_key(|f| f.claim);

    let texts: HashSet<String> = file.questions.iter().map(|q| q.text.clone()).collect();
    let mut new_questions = 0;
    for (text, p) in proposals(store, c).await? {
        if texts.contains(&text) {
            continue;
        }
        file.questions.push(Question {
            text,
            why: p.why,
            claims: p.claim_ids.len(),
            sites: p.sources,
            keep: String::new(),
            note: String::new(),
        });
        new_questions += 1;
    }

    std::fs::create_dir_all(dir)?;
    std::fs::write(path(dir), format!("{HEADER}{}", toml::to_string(&file)?))?;
    eprintln!(
        "wrote {}: {added} new figures, {new_questions} new questions to label",
        path(dir).display()
    );
    Ok(())
}

pub async fn score(store: &Store, c: &CompanyRow, dir: &Path) -> Result<()> {
    let file = read(dir)?;
    let mut bad = Vec::new();
    let needs: BTreeMap<i64, (&str, &Figure)> = file
        .figures
        .iter()
        .filter_map(|f| match f.need.trim() {
            "" => None,
            n @ ("must" | "useful" | "no") => Some((f.claim, (n, f))),
            other => {
                bad.push(format!("claim {}: need {other:?}", f.claim));
                None
            }
        })
        .collect();
    let keeps: Vec<(&Question, bool)> = file
        .questions
        .iter()
        .filter_map(|q| match q.keep.trim() {
            "" => None,
            "yes" => Some((q, true)),
            "no" => Some((q, false)),
            other => {
                bad.push(format!("question {:?}: keep {other:?}", q.text));
                None
            }
        })
        .collect();
    if !bad.is_empty() {
        anyhow::bail!("labels not understood in needs.toml:\n  {}", bad.join("\n  "));
    }
    if needs.is_empty() && keeps.is_empty() {
        eprintln!("needs.toml: nothing labelled yet; run `dragonfly eval export` and label it");
        return Ok(());
    }

    let mut md = String::from("# What the reader needs to know\n\n");

    let shown = shown(store, c).await?;
    let label = |id: &i64| needs.get(id).map(|(n, _)| *n);
    let judged: Vec<i64> = shown.iter().copied().filter(|id| label(id).is_some()).collect();
    let needed = judged.iter().filter(|id| label(id) != Some("no")).count();
    let must = needs.values().filter(|(n, _)| *n == "must").count();
    let must_shown = shown.iter().filter(|id| label(id) == Some("must")).count();
    let slots = must.min(shown.len());
    writeln!(md, "## Opening figures\n")?;
    writeln!(
        md,
        "Shown: {} figures, {} labelled, {needed} needed (must or useful).",
        shown.len(),
        judged.len()
    )?;
    writeln!(
        md,
        "Must-knows: {must} labelled, {must_shown} shown in {} slots ({must_shown} of {slots} possible).\n",
        shown.len()
    )?;
    let mut misses = String::new();
    for id in &shown {
        match needs.get(id) {
            Some(("no", f)) => writeln!(misses, "| shown, not needed | {} | {} |", f.statement, f.note)?,
            None => writeln!(misses, "| shown, not labelled | claim {id} | |")?,
            _ => {}
        }
    }
    for (id, (n, f)) in &needs {
        if *n == "must" && !shown.contains(id) {
            writeln!(misses, "| must, not shown | {} | {} |", f.statement, f.note)?;
        }
    }
    if !misses.is_empty() {
        md.push_str("| Miss | Figure | Our note |\n|---|---|---|\n");
        md.push_str(&misses);
        md.push('\n');
    }

    let system = proposals(store, c).await?;
    let mut agreed = 0;
    let mut question_misses = String::new();
    for (q, keep) in &keeps {
        let Some(p) = system.get(&q.text) else { continue };
        let accepted = p.rejection.is_none();
        if accepted == *keep {
            agreed += 1;
        } else {
            writeln!(
                question_misses,
                "| {} | {} | {} | {} |",
                q.text,
                if *keep { "keep" } else { "drop" },
                p.rejection.as_deref().unwrap_or("accepted"),
                q.note
            )?;
        }
    }
    writeln!(md, "## Questions the system proposed\n")?;
    writeln!(md, "Agreed: {agreed} of {}.\n", keeps.len())?;
    if !question_misses.is_empty() {
        md.push_str("| Question | Ours | System | Our note |\n|---|---|---|---|\n");
        md.push_str(&question_misses);
    }

    print!("{md}");
    let log = dir.join("needs-scores.md");
    let mut line = String::new();
    if !log.exists() {
        line.push_str("| When | Rules | Shown and needed | Must-knows shown | Questions agreed |\n|---|---|---|---|---|\n");
    }
    writeln!(
        line,
        "| {} | {} {} | {needed}/{} | {must_shown}/{slots} | {agreed}/{} |",
        Utc::now().format("%Y-%m-%d %H:%M"),
        domain::headline::RULE_VERSION,
        domain::questions::RULE_VERSION,
        judged.len(),
        keeps.len()
    )?;
    use std::io::Write as _;
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)?
        .write_all(line.as_bytes())?;
    std::fs::write(dir.join("needs-report.md"), &md)?;
    eprintln!(
        "wrote {} and appended to {}",
        dir.join("needs-report.md").display(),
        log.display()
    );
    Ok(())
}
