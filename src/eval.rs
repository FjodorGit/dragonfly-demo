//! Gold sets: answers we work out ourselves, then score the system against. `export` writes the
//! cases to label, without the system's decisions; `score` compares the labels with what the
//! system decides now and lists every miss. Every third case is held out, to be scored only once
//! the rules stop changing.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use chrono::Utc;
use domain::eval::{Score, Tier, Told, Trust, Verdict, told};
use serde::{Deserialize, Serialize};

use crate::store::Store;
use crate::store::eval::FigureRow;
use crate::store::model::CompanyRow;

/// Never-compared groups offered for labelling: those about the company first, then the largest.
const UNFLAGGED_CASES: usize = 15;
/// Sites offered besides those in the figure cases, the most claims first.
const TOP_SOURCES: usize = 20;
const MAX_SOURCES: usize = 40;
const EXAMPLES: i64 = 3;

const FIGURES_HEADER: &str = "\
# Figures that differ for one quantity. For each case, set `verdict` to what they come to:
#   agree       they say the same, allowing for rounding, a bound (\"more than\") or precision
#   different   they measure different things (regions, tiers, time spans, vulnerabilities)
#   replaced    a later figure replaced the others
#   range       sources as good as each other disagree: tell the range
#   unverified  only weak sources: tell the range as unverified
# Set a figure's `label` to `misread` where we read the document wrong. Write why in `note`.
# Leave `verdict` empty to skip a case. Cases with `set = \"holdout\"` are scored only with
# `--holdout`. `dragonfly eval export` keeps what you wrote.

";

const SOURCES_HEADER: &str = "\
# Sites the system read. Set `tier` to what you judge each to be:
#   own       the company's own reports
#   official  a regulator, court, government, or the body that measured something
#   original  a publication that finds things out itself
#   outlet    a publication that mostly reports what others found
#   farm      rewrites others' stories, often automatically
#   social    posts by anyone
#   relay     not a source: a redirect, shortener or aggregator
# Write why in `note`. Leave `tier` empty to skip a site.

";

#[derive(Serialize, Deserialize, Default)]
struct FigureFile {
    #[serde(default, rename = "case")]
    cases: Vec<Case>,
}

#[derive(Serialize, Deserialize)]
struct Case {
    id: String,
    /// dev or holdout.
    set: String,
    quantity: String,
    #[serde(default)]
    verdict: String,
    #[serde(default)]
    note: String,
    #[serde(rename = "figure")]
    figures: Vec<Figure>,
}

#[derive(Serialize, Deserialize)]
struct Figure {
    claim: i64,
    site: String,
    published: String,
    value: String,
    period: String,
    quote: String,
    url: String,
    #[serde(default)]
    label: String,
}

#[derive(Serialize, Deserialize, Default)]
struct SourceFile {
    #[serde(default, rename = "source")]
    sources: Vec<Source>,
}

#[derive(Serialize, Deserialize)]
struct Source {
    site: String,
    claims: i64,
    documents: i64,
    examples: Vec<String>,
    #[serde(default)]
    tier: String,
    #[serde(default)]
    note: String,
}

pub fn dir(base: &Path, c: &CompanyRow) -> PathBuf {
    base.join(c.name.to_lowercase().replace(char::is_whitespace, "-"))
}

fn read<T: for<'de> Deserialize<'de> + Default>(path: &Path) -> Result<T> {
    if !path.exists() {
        return Ok(T::default());
    }
    let text = std::fs::read_to_string(path)?;
    toml::from_str(&text).with_context(|| format!("cannot read {}", path.display()))
}

fn write<T: Serialize>(path: &Path, header: &str, value: &T) -> Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(path, format!("{header}{}", toml::to_string(value)?))?;
    eprintln!("wrote {}", path.display());
    Ok(())
}

/// Adds the cases and sites not in the files yet; labels already written are kept.
pub async fn export(store: &Store, c: &CompanyRow, base: &Path) -> Result<()> {
    let dir = dir(base, c);
    let figures_path = dir.join("figures.toml");
    let mut file: FigureFile = read(&figures_path)?;

    let mut groups = group(store.disputed_figures(c.id).await?);
    let mut unflagged = group(store.unflagged_figures(c.id).await?);
    unflagged.sort_by_key(|(_, rows)| {
        let own = rows.iter().filter(|r| r.own_subject).count();
        std::cmp::Reverse((own * 2 >= rows.len(), rows.len()))
    });
    groups.extend(unflagged.into_iter().take(UNFLAGGED_CASES));

    let (mut new_cases, mut new_figures) = (0, 0);
    for (id, rows) in groups {
        let quantity = rows[0].quantity.clone();
        let at = match file.cases.iter().position(|k| k.id == id) {
            Some(i) => i,
            None => {
                let set = if file.cases.len() % 3 == 2 {
                    "holdout"
                } else {
                    "dev"
                };
                file.cases.push(Case {
                    id,
                    set: set.into(),
                    quantity,
                    verdict: String::new(),
                    note: String::new(),
                    figures: Vec::new(),
                });
                new_cases += 1;
                file.cases.len() - 1
            }
        };
        let case = &mut file.cases[at];
        let known: HashSet<i64> = case.figures.iter().map(|f| f.claim).collect();
        for r in rows.into_iter().filter(|r| !known.contains(&r.claim)) {
            case.figures.push(figure(r));
            new_figures += 1;
        }
    }
    write(&figures_path, FIGURES_HEADER, &file)?;

    let sources_path = dir.join("sources.toml");
    let mut sources: SourceFile = read(&sources_path)?;
    let known: HashSet<String> = sources.sources.iter().map(|s| s.site.clone()).collect();
    let in_cases: HashSet<&str> = file
        .cases
        .iter()
        .flat_map(|k| k.figures.iter().map(|f| f.site.as_str()))
        .collect();
    let rows = store.source_rows(c.id).await?;
    let wanted: Vec<_> = rows
        .iter()
        .enumerate()
        .filter(|(i, r)| *i < TOP_SOURCES || in_cases.contains(r.site.as_str()))
        .map(|(_, r)| r)
        .filter(|r| !known.contains(&r.site))
        .take(MAX_SOURCES.saturating_sub(known.len()))
        .collect();
    let sites: Vec<String> = wanted.iter().map(|r| r.site.clone()).collect();
    let mut examples: HashMap<String, Vec<String>> = HashMap::new();
    for e in store.source_examples(c.id, &sites, EXAMPLES).await? {
        let title = e.title.as_deref().unwrap_or("untitled");
        examples.entry(e.site).or_default().push(format!(
            "{title}: “{}” <{}>",
            e.quote.replace('\n', " "),
            e.url
        ));
    }
    for r in &wanted {
        sources.sources.push(Source {
            site: r.site.clone(),
            claims: r.claims,
            documents: r.documents,
            examples: examples.remove(&r.site).unwrap_or_default(),
            tier: String::new(),
            note: String::new(),
        });
    }
    write(&sources_path, SOURCES_HEADER, &sources)?;
    eprintln!(
        "{}: {new_cases} new cases, {new_figures} new figures, {} new sites to label",
        c.name,
        wanted.len()
    );
    Ok(())
}

fn group(rows: Vec<FigureRow>) -> Vec<(String, Vec<FigureRow>)> {
    let mut out: Vec<(String, Vec<FigureRow>)> = Vec::new();
    for r in rows {
        match out.last_mut() {
            Some((id, rs)) if *id == r.case => rs.push(r),
            _ => out.push((r.case.clone(), vec![r])),
        }
    }
    out
}

fn figure(r: FigureRow) -> Figure {
    let scale = r.scale.as_deref().filter(|s| *s != "one").unwrap_or("");
    let value = [
        format!("{}", r.value),
        scale.into(),
        r.unit.unwrap_or_default(),
    ]
    .into_iter()
    .filter(|s| !s.is_empty())
    .collect::<Vec<_>>()
    .join(" ");
    Figure {
        claim: r.claim,
        site: r.site,
        published: r
            .published
            .map(|d| d.date_naive().to_string())
            .unwrap_or_default(),
        value,
        period: r.period.unwrap_or_default(),
        quote: r.quote.replace('\n', " "),
        url: r.url,
        label: String::new(),
    }
}

/// Scores the labels against the system's decisions now; writes the report and appends a line
/// to `scores.md`.
pub async fn score(store: &Store, c: &CompanyRow, base: &Path, holdout: bool) -> Result<()> {
    let dir = dir(base, c);
    let file: FigureFile = read(&dir.join("figures.toml"))?;
    let sources: SourceFile = read(&dir.join("sources.toml"))?;
    if file.cases.is_empty() && sources.sources.is_empty() {
        bail!("nothing to score; run `dragonfly eval export` and label the files first");
    }
    let sets: &[&str] = if holdout {
        &["dev", "holdout"]
    } else {
        &["dev"]
    };

    let mut bad = Vec::new();
    let mut judged: Vec<(&Case, Verdict)> = Vec::new();
    let mut misread: Vec<(&Case, &Figure)> = Vec::new();
    let mut skipped = 0;
    for case in file.cases.iter().filter(|k| sets.contains(&k.set.as_str())) {
        match Verdict::parse(&case.verdict) {
            Some(v) => judged.push((case, v)),
            None if case.verdict.trim().is_empty() => skipped += 1,
            None => bad.push(format!("{}: verdict {:?}", case.id, case.verdict)),
        }
        for f in &case.figures {
            match f.label.trim() {
                "" => {}
                "misread" => misread.push((case, f)),
                other => bad.push(format!("{} claim {}: label {other:?}", case.id, f.claim)),
            }
        }
    }
    for s in &sources.sources {
        if !s.tier.trim().is_empty() && Tier::parse(&s.tier).is_none() {
            bad.push(format!("{}: tier {:?}", s.site, s.tier));
        }
    }
    if !bad.is_empty() {
        bail!("unknown labels: {}", bad.join("; "));
    }
    let tiers: Vec<(&Source, Tier)> = sources
        .sources
        .iter()
        .filter_map(|s| Some((s, Tier::parse(&s.tier)?)))
        .collect();

    let ids: Vec<i64> = file
        .cases
        .iter()
        .flat_map(|k| k.figures.iter().map(|f| f.claim))
        .collect();
    let now: HashMap<i64, (bool, Option<String>)> = store
        .standings(&ids)
        .await?
        .into_iter()
        .map(|s| (s.claim, (s.live, s.standing)))
        .collect();

    let mut md = format!(
        "# {}: decisions scored against our answers\n\n{} · {} · sets: {}\n\n",
        c.name,
        Utc::now().format("%Y-%m-%d %H:%M UTC"),
        domain::figures::RULE_VERSION,
        sets.join(", ")
    );

    let stated = store.stated(&ids).await?;
    let spanned: HashSet<i64> = store
        .spans(&ids)
        .await?
        .into_iter()
        .map(|s| s.claim_id)
        .collect();
    let (mut spread, mut shown, mut unspanned) = (0, 0, Vec::new());

    let mut cases: Score<Verdict> = Score::default();
    let mut by_verdict: BTreeMap<Verdict, (usize, usize)> = BTreeMap::new();
    let mut table: BTreeMap<(Verdict, Told), usize> = BTreeMap::new();
    let mut misses = String::new();
    for (case, verdict) in &judged {
        let system = told(case.figures.iter().filter_map(|f| match now.get(&f.claim) {
            Some((true, standing)) => Some(standing.as_deref()),
            _ => None,
        }));
        let right = verdict.accepts(system);
        cases.total += 1;
        cases.right += usize::from(right);
        let e = by_verdict.entry(*verdict).or_default();
        e.0 += usize::from(right);
        e.1 += 1;
        *table.entry((*verdict, system)).or_default() += 1;
        let values: Vec<f64> = case
            .figures
            .iter()
            .filter(|f| f.label.is_empty())
            .filter_map(|f| stated.get(&f.claim).copied())
            .collect();
        let differ = values.iter().any(|a| {
            values
                .iter()
                .any(|b| (a - b).abs() > domain::figures::ROUNDING * a.abs().max(b.abs()))
        });
        if *verdict == Verdict::Agree && right && differ {
            spread += 1;
            if case.figures.iter().any(|f| spanned.contains(&f.claim)) {
                shown += 1;
            } else {
                unspanned.push(case.quantity.as_str());
            }
        }
        if !right {
            writeln!(
                misses,
                "| {} | {verdict:?} | {system} | {} |",
                case.quantity,
                case.note.replace('\n', " ")
            )?;
        }
    }
    writeln!(
        md,
        "## Figures: how each set is told\n\n{} of {} cases told as we would ({}); {skipped} \
         cases without a verdict.\n",
        cases.right,
        cases.total,
        percent(cases.rate()),
    )?;
    md.push_str("| Our verdict | Right | Of | System: no conflict | one figure | range | unverified |\n|---|---|---|---|---|---|---|\n");
    for (v, (right, of)) in &by_verdict {
        let n = |t| table.get(&(*v, t)).copied().unwrap_or(0);
        writeln!(
            md,
            "| {v:?} | {right} | {of} | {} | {} | {} | {} |",
            n(Told::Unflagged),
            n(Told::OneFigure),
            n(Told::Range),
            n(Told::Unverified)
        )?;
    }
    writeln!(
        md,
        "\nAgreeing figures given with different values, told as a span: {shown} of {spread}{}.",
        if unspanned.is_empty() {
            String::new()
        } else {
            format!("; one figure for {}", unspanned.join("; "))
        }
    )?;
    if !misses.is_empty() {
        md.push_str("\n### Misses\n\n| Quantity | Ours | System | Our note |\n|---|---|---|---|\n");
        md.push_str(&misses);
    }
    let caught = misread
        .iter()
        .filter(|(_, f)| is_caught(now.get(&f.claim)))
        .count();
    writeln!(
        md,
        "\n### Our misreadings\n\n{caught} of {} figures we misread are retired or marked misread.\n",
        misread.len()
    )?;
    for (case, f) in &misread {
        if !is_caught(now.get(&f.claim)) {
            writeln!(
                md,
                "- {}: {} stored as {} from “{}”",
                case.quantity, f.site, f.value, f.quote
            )?;
        }
    }

    let judged = store.tiers(c.id).await?;
    let unjudged = sources
        .sources
        .iter()
        .filter(|s| !judged.contains_key(&s.site))
        .count();
    let mut baseline: HashMap<String, Tier> = store
        .source_rows(c.id)
        .await?
        .into_iter()
        .filter_map(|r| Some((r.site, Tier::parse(&r.baseline)?)))
        .collect();
    baseline.extend(judged);
    let mut trust: Score<Trust> = Score::default();
    let mut exact: Score<Tier> = Score::default();
    let mut source_misses = String::new();
    for (s, ours) in &tiers {
        let Some(system) = baseline.get(&s.site).copied() else {
            continue;
        };
        trust.add(ours.trust(), system.trust());
        exact.add(*ours, system);
        if ours.trust() != system.trust() {
            writeln!(
                source_misses,
                "| {} | {ours} ({:?}) | {system} ({:?}) | {} |",
                s.site,
                ours.trust(),
                system.trust(),
                s.note.replace('\n', " ")
            )?;
        }
    }
    writeln!(
        md,
        "\n## Sources: how far each is trusted\n\nThe system's tiers (`{}`); {unjudged} sites not \
         judged yet count as own report, social or outlet by the old rules.\n\n{} of {} sites at \
         the right level of trust ({}); {} of {} of the right kind.\n",
        domain::tier::RULE_VERSION,
        trust.right,
        trust.total,
        percent(trust.rate()),
        exact.right,
        exact.total
    )?;
    let low = |ours: bool, system: bool| {
        trust
            .table
            .iter()
            .filter(|((o, s), _)| (*o == Trust::Low) == ours && (*s == Trust::Low) == system)
            .map(|(_, n)| n)
            .sum::<usize>()
    };
    writeln!(
        md,
        "Low trust (farm, social, relay): {} of {} caught; {} sites we trust called low.\n",
        low(true, true),
        low(true, true) + low(true, false),
        low(false, true)
    )?;
    if !source_misses.is_empty() {
        md.push_str("| Site | Ours | System | Our note |\n|---|---|---|---|\n");
        md.push_str(&source_misses);
    }

    print!("{md}");
    let log = dir.join("scores.md");
    let mut line = String::new();
    if !log.exists() {
        line.push_str("| When | Rules | Sets | Cases right | Misreads caught | Sources right |\n|---|---|---|---|---|---|\n");
    }
    writeln!(
        line,
        "| {} | {} {} | {} | {}/{} | {}/{} | {}/{} |",
        Utc::now().format("%Y-%m-%d %H:%M"),
        domain::figures::RULE_VERSION,
        domain::tier::RULE_VERSION,
        sets.join("+"),
        cases.right,
        cases.total,
        caught,
        misread.len(),
        trust.right,
        trust.total
    )?;
    use std::io::Write as _;
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)?
        .write_all(line.as_bytes())?;
    std::fs::write(dir.join("report.md"), &md)?;
    eprintln!(
        "wrote {} and appended to {}",
        dir.join("report.md").display(),
        log.display()
    );
    Ok(())
}

/// A misread figure is caught once retired or marked misread.
fn is_caught(now: Option<&(bool, Option<String>)>) -> bool {
    match now {
        Some((true, standing)) => standing.as_deref() == Some("misread"),
        _ => true,
    }
}

fn percent(rate: Option<f64>) -> String {
    rate.map_or("n/a".into(), |r| format!("{:.0}%", r * 100.0))
}
