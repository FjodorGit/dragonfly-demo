mod agents;
mod analyst;
mod api;
mod extract;
mod fetch;
mod group;
mod headline;
mod ingest;
mod people;
mod profile;
mod questions;
mod report;
mod resolve;
mod screen;
mod sec;
mod select;
mod sources;
mod store;
mod tools;

use anyhow::{Context, Result, bail};
use chrono::{Duration, Utc};
use clap::{Parser, Subcommand};
use domain::lead::Query;
use domain::plan::{plan, ranked};

use sources::entry::{EntryPoints, Search};
use sources::google_resolve::GoogleResolver;
use sources::http::Http;
use sources::web::Web;
use store::claims::Purpose;
use store::model::CompanyRow;
use store::{CompanyId, Store};

/// Mid-tier reasoning model for one-off calls per company. Override with DRAGONFLY_MODEL_SELECT.
const DEFAULT_SELECT_MODEL: &str = "gpt-6.1-terra";
/// Name matching is easy; the cheapest model. Override with DRAGONFLY_MODEL_RESOLVE.
const DEFAULT_RESOLVE_MODEL: &str = "gpt-6-luna";
/// Labels many short leads; the cheapest model. Override with DRAGONFLY_MODEL_SCREEN.
const DEFAULT_SCREEN_MODEL: &str = "gpt-6-luna";
/// Reads documents into claims. Override with DRAGONFLY_MODEL_EXTRACT.
const DEFAULT_EXTRACT_MODEL: &str = "gpt-6-luna";
/// One call per run that shapes everything read after it, so the stronger model.
const DEFAULT_QUESTIONS_MODEL: &str = "gpt-6.1-terra";
/// One call, and the first thing the reader sees. Override with DRAGONFLY_MODEL_HEADLINE.
const DEFAULT_HEADLINE_MODEL: &str = "gpt-6.1-terra";
const DEFAULT_ANALYST_MODEL: &str = "gpt-6.1-terra";
/// Documents read per company and run.
const EXTRACT_DOCUMENTS: usize = 50;
const SCREEN_BATCH: usize = 25;
/// Stories fetched per company and run; each document is later read by a model.
const FETCH_STORIES: usize = 100;
/// Google News links resolved per company and run; each costs a page, and Google limits those.
const RESOLVE_STORIES: usize = 10;
/// What publishers see; the contact in DRAGONFLY_USER_AGENT goes only to the SEC and Wikimedia.
/// Override with DRAGONFLY_WEB_USER_AGENT.
const DEFAULT_WEB_USER_AGENT: &str = "dragonfly/0.1";

/// Follow a company from its name. Companies are named by name, ticker or id.
#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Set up a company: identity, officers and peers from SEC filings, the annual report's
    /// products and competitors, and what to search for.
    Add {
        name: String,
        /// An open question to steer the search; repeat for several.
        #[arg(long = "question", short)]
        questions: Vec<String>,
    },
    /// List companies with their open questions and pipeline counts.
    List,
    /// Add an open question; what to search for is chosen again to cover it.
    Ask { company: String, question: String },
    /// Search for new leads and process them. All companies unless one is named.
    Run {
        company: Option<String>,
        /// Most leads to screen per company in this run.
        #[arg(long, default_value_t = 2000)]
        screen_limit: i64,
        /// Most stories to fetch per company in this run.
        #[arg(long, default_value_t = FETCH_STORIES)]
        fetch_stories: usize,
        /// Most documents to read into claims per company in this run.
        #[arg(long, default_value_t = EXTRACT_DOCUMENTS)]
        extract_documents: usize,
    },
    /// Serve the primer: the read API, and the built interface if there is one.
    Serve {
        #[arg(long, default_value = "127.0.0.1:8080")]
        listen: std::net::SocketAddr,
        #[arg(long, default_value = "web/dist")]
        web: std::path::PathBuf,
    },
    /// Run one pipeline step on its own, for development.
    #[command(subcommand)]
    Step(Step),
    /// Call one of the agents' database tools by hand and print its answer; the call is logged.
    Tool {
        company: String,
        /// Tool name; omit to list the tools with their arguments.
        name: Option<String>,
        /// Arguments as JSON, e.g. '{"question_id": 2}'.
        #[arg(default_value = "{}")]
        arguments: String,
    },
    /// Query entry points by hand and print JSON. Stores nothing.
    #[command(subcommand)]
    Debug(Debug),
}

#[derive(Subcommand)]
enum Step {
    /// Refresh officers, directors (Forms 3/4) and the peer group (proxy statement).
    Sec { company: String },
    /// Merge duplicate people and set the names news uses for them.
    People {
        company: String,
        #[arg(long)]
        dry_run: bool,
    },
    /// Extract segments, products, competitors, partners and executives from the latest 10-K.
    Profile {
        company: String,
        #[arg(long)]
        dry_run: bool,
    },
    /// Replace the search queries with the default plan, without a model.
    Plan { company: String },
    /// Let a model choose which entities to search for, given the open questions.
    Select {
        company: String,
        #[arg(long)]
        dry_run: bool,
    },
    /// Run the search queries and store the leads.
    Ingest { company: Option<String> },
    /// Decide which leads are worth following.
    Screen {
        company: String,
        #[arg(long, default_value_t = 500)]
        limit: i64,
        #[arg(long, default_value_t = SCREEN_BATCH)]
        batch: usize,
        /// Print the first model request without sending it or saving anything.
        #[arg(long)]
        dry_run: bool,
    },
    /// Group followed leads into stories by headline.
    Group { company: String },
    /// Find the publisher URL for stories that only Google News links lead to.
    Resolve {
        company: String,
        #[arg(long, default_value_t = RESOLVE_STORIES)]
        stories: usize,
    },
    /// Fetch the best leads of the highest-ranked stories that have no document yet.
    Fetch {
        company: String,
        #[arg(long, default_value_t = FETCH_STORIES)]
        stories: usize,
    },
    /// Read fetched documents no main run has read yet, best-ranked first, into claims.
    Extract {
        company: String,
        #[arg(long, default_value_t = EXTRACT_DOCUMENTS)]
        limit: usize,
    },
    /// Argue open questions for and against through the database tools; writes a markdown report.
    Analyze {
        company: String,
        /// Question ids; default every open question with linked claims.
        #[arg(long = "question", short)]
        questions: Vec<i64>,
        #[arg(long, default_value = "reports/analysis.md")]
        out: std::path::PathBuf,
    },
    /// Pick the figure that opens the primer, from the claims read so far.
    Headline {
        company: String,
        /// Print the model request without sending it.
        #[arg(long)]
        dry_run: bool,
    },
    /// Propose open questions from the claims read so far; code keeps those several sources back.
    Questions {
        company: String,
        /// Print the model request without sending it.
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Subcommand)]
enum Debug {
    /// Read the highest-ranked stories' documents with several models, each with its own
    /// topics and metrics, and write an HTML page comparing them.
    CompareExtract {
        company: String,
        #[arg(long, default_value_t = 20)]
        documents: usize,
        #[arg(
            long,
            value_delimiter = ',',
            default_value = "gpt-6-luna,gpt-6.1-terra"
        )]
        models: Vec<String>,
        /// Only list the documents that would be read.
        #[arg(long)]
        list: bool,
        #[arg(long, default_value = "reports/extract-compare.html")]
        out: std::path::PathBuf,
    },
    /// Write the comparison page again for existing extraction runs.
    ExtractReport {
        runs: Vec<i64>,
        #[arg(long, default_value = "reports/extract-compare.html")]
        out: std::path::PathBuf,
    },
    /// Show which parts of the fetched documents a model would read.
    Passages {
        company: String,
        /// Print the selected text of one document.
        #[arg(long)]
        document: Option<i64>,
    },
    /// Resolve a company name through Wikidata and EDGAR.
    Resolve { name: String },
    /// Search one entry point, or `all` text searches. For edgar_submissions the phrase is a CIK.
    Search {
        entry_point: String,
        phrase: String,
        #[arg(long, default_value_t = 7)]
        days: i64,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "info,sqlx=warn".into());
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();
    let cli = Cli::parse();
    let user_agent = std::env::var("DRAGONFLY_USER_AGENT").map_err(|_| {
        anyhow::anyhow!(
            "set DRAGONFLY_USER_AGENT to \"<name> <contact email>\"; SEC rejects requests without a contact"
        )
    })?;
    let http = Http::new(&user_agent)?;
    let web_agent =
        std::env::var("DRAGONFLY_WEB_USER_AGENT").unwrap_or_else(|_| DEFAULT_WEB_USER_AGENT.into());
    let open = Http::new(&web_agent)?;
    let google = GoogleResolver::new(open.clone());
    let web = Web::new(open, http.clone());
    let entry = EntryPoints::new(http);

    match cli.command {
        Command::Add { name, questions } => {
            let store = open_store().await?;
            add(&store, &entry, &name, &questions).await?;
        }
        Command::List => {
            let store = open_store().await?;
            for c in store.companies().await? {
                let screens = store.screen_counts(c.id).await?;
                let stories = store.story_counts(c.id).await?;
                println!(
                    "{} {}: leads to follow {}, skipped {}, not screened {}; {} stories",
                    c.id, c.name, screens.follow, screens.skip, screens.pending, stories.stories
                );
                for (_, q) in store.questions(c.id).await? {
                    println!("    ? {q}");
                }
            }
        }
        Command::Ask { company, question } => {
            let store = open_store().await?;
            let c = company_arg(&store, &company).await?;
            store.add_question(c.id, &question, "user").await?;
            step_result(
                "select",
                &c,
                select::select(&store, &select_model(), c.id, false).await,
            );
        }
        Command::Run {
            company,
            screen_limit,
            fetch_stories,
            extract_documents,
        } => {
            let store = open_store().await?;
            run(
                &store,
                &entry,
                &web,
                &google,
                company.as_deref(),
                &Limits {
                    screen_limit,
                    fetch_stories,
                    extract_documents,
                },
            )
            .await?;
        }
        Command::Serve { listen, web } => api::serve(open_store().await?, listen, &web).await?,
        Command::Step(step) => {
            let store = open_store().await?;
            run_step(&store, &entry, &web, &google, step).await?;
        }
        Command::Tool {
            company,
            name,
            arguments,
        } => {
            let store = open_store().await?;
            let c = company_arg(&store, &company).await?;
            let out = match name {
                None => serde_json::Value::Array(tools::definitions()),
                Some(name) => {
                    let args: serde_json::Value =
                        serde_json::from_str(&arguments).context("arguments must be JSON")?;
                    let t = tools::Tools {
                        store: &store,
                        company: c.id,
                        agent: "cli",
                    };
                    t.call(&name, &args).await
                }
            };
            println!("{}", serde_json::to_string_pretty(&out)?);
        }
        Command::Debug(Debug::CompareExtract {
            company,
            documents,
            models,
            list,
            out,
        }) => {
            let store = open_store().await?;
            let c = company_arg(&store, &company).await?;
            compare_extract(&store, &c, documents, &models, &out, list).await?;
        }
        Command::Debug(Debug::ExtractReport { runs, out }) => {
            let store = open_store().await?;
            write_report(&store, &runs, &out).await?;
        }
        Command::Debug(Debug::Passages { company, document }) => {
            let store = open_store().await?;
            let c = company_arg(&store, &company).await?;
            debug_passages(&store, &c, document).await?;
        }
        Command::Debug(Debug::Resolve { name }) => {
            print(&entry.resolve(&name).await?)?;
        }
        Command::Debug(Debug::Search {
            entry_point,
            phrase,
            days,
            limit,
        }) => {
            let query = Query {
                phrase,
                since: Some(Utc::now() - Duration::days(days)),
                limit,
            };
            if entry_point == "all" {
                for outcome in entry.search_all(&query).await {
                    let name = outcome.search.entry_point().as_str();
                    match outcome.result {
                        Ok(leads) => {
                            eprintln!("{name}: {} leads", leads.len());
                            print(&leads)?;
                        }
                        Err(e) => eprintln!("{name}: FAILED: {e}"),
                    }
                }
            } else {
                let search = Search::from_name(&entry_point)
                    .ok_or_else(|| anyhow::anyhow!("unknown entry point {entry_point:?}"))?;
                print(&entry.run(search, &query).await.result?)?;
            }
        }
    }
    Ok(())
}

/// Model steps that fail leave the company usable; each can be rerun with `step`.
async fn add(store: &Store, entry: &EntryPoints, name: &str, questions: &[String]) -> Result<()> {
    let profile = entry.resolve(name).await?;
    let id = store.save_company(&profile).await?;
    let c = CompanyRow {
        id,
        name: profile.name.clone(),
        cik: profile.cik,
    };
    eprintln!(
        "{} (id {id}, {} related in Wikidata)",
        c.name,
        profile.related.len()
    );
    for q in questions {
        store.add_question(id, q, "user").await?;
    }
    if c.cik.is_some() {
        report_sec(&sec::refresh(store, &entry.edgar, id).await?);
        step_result(
            "people",
            &c,
            people::resolve(store, &resolve_model(), id, false).await,
        );
        step_result(
            "profile",
            &c,
            profile::profile(store, entry, &select_model(), id, false).await,
        );
    }
    default_plan(store, &c).await?;
    if store.questions(id).await?.is_empty() {
        eprintln!(
            "no open questions yet: add some with `dragonfly ask \"{}\" \"<question>\"`",
            c.name
        );
    } else {
        step_result(
            "select",
            &c,
            select::select(store, &select_model(), id, false).await,
        );
    }
    eprintln!("next: `dragonfly run \"{}\"`", c.name);
    Ok(())
}

/// Ingest, screen, group, resolve, fetch. A failing step is reported and the rest still run.
#[derive(Clone, Copy)]
struct Limits {
    screen_limit: i64,
    fetch_stories: usize,
    extract_documents: usize,
}

async fn run(
    store: &Store,
    entry: &EntryPoints,
    web: &Web,
    google: &GoogleResolver,
    company: Option<&str>,
    limits: &Limits,
) -> Result<()> {
    let Limits {
        screen_limit,
        fetch_stories,
        extract_documents,
    } = *limits;
    let companies = match company {
        Some(name) => vec![company_arg(store, name).await?],
        None => store.companies().await?,
    };
    let mut failed = Vec::new();

    match ingest_step(store, entry, company.map(|_| companies[0].id)).await {
        Ok(()) => {}
        Err(e) => {
            eprintln!("ingest: {e:#}");
            failed.push("ingest".to_string());
        }
    }
    for c in &companies {
        let opts = screen::Options {
            limit: screen_limit,
            batch: SCREEN_BATCH,
            dry_run: false,
        };
        if let Err(e) = screen_step(store, c, &opts).await {
            eprintln!("{}: screen: {e:#}", c.name);
            failed.push(format!("{} screen", c.name));
        }
        if let Err(e) = group_step(store, c).await {
            eprintln!("{}: group: {e:#}", c.name);
            failed.push(format!("{} group", c.name));
        }
        if let Err(e) = resolve_step(store, google, c, RESOLVE_STORIES).await {
            eprintln!("{}: resolve: {e:#}", c.name);
            failed.push(format!("{} resolve", c.name));
        }
        if let Err(e) = fetch_step(store, web, c, fetch_stories).await {
            eprintln!("{}: fetch: {e:#}", c.name);
            failed.push(format!("{} fetch", c.name));
        }
        if let Err(e) = extract_step(store, c, extract_documents).await {
            eprintln!("{}: extract: {e:#}", c.name);
            failed.push(format!("{} extract", c.name));
        }
        if let Err(e) = questions::propose(store, &questions_model(), c.id, false).await {
            eprintln!("{}: questions: {e:#}", c.name);
            failed.push(format!("{} questions", c.name));
        }
    }
    if !failed.is_empty() {
        bail!("failed: {}", failed.join(", "));
    }
    Ok(())
}

async fn run_step(
    store: &Store,
    entry: &EntryPoints,
    web: &Web,
    google: &GoogleResolver,
    step: Step,
) -> Result<()> {
    match step {
        Step::Sec { company } => {
            let c = company_arg(store, &company).await?;
            report_sec(&sec::refresh(store, &entry.edgar, c.id).await?);
        }
        Step::People { company, dry_run } => {
            let c = company_arg(store, &company).await?;
            people::resolve(store, &resolve_model(), c.id, dry_run).await?;
        }
        Step::Profile { company, dry_run } => {
            let c = company_arg(store, &company).await?;
            profile::profile(store, entry, &select_model(), c.id, dry_run).await?;
        }
        Step::Plan { company } => {
            let c = company_arg(store, &company).await?;
            default_plan(store, &c).await?;
        }
        Step::Select { company, dry_run } => {
            let c = company_arg(store, &company).await?;
            select::select(store, &select_model(), c.id, dry_run).await?;
        }
        Step::Ingest { company } => {
            let id = match company {
                Some(name) => Some(company_arg(store, &name).await?.id),
                None => None,
            };
            ingest_step(store, entry, id).await?;
        }
        Step::Screen {
            company,
            limit,
            batch,
            dry_run,
        } => {
            let c = company_arg(store, &company).await?;
            screen_step(
                store,
                &c,
                &screen::Options {
                    limit,
                    batch,
                    dry_run,
                },
            )
            .await?;
        }
        Step::Group { company } => {
            let c = company_arg(store, &company).await?;
            group_step(store, &c).await?;
        }
        Step::Resolve { company, stories } => {
            let c = company_arg(store, &company).await?;
            resolve_step(store, google, &c, stories).await?;
        }
        Step::Fetch { company, stories } => {
            let c = company_arg(store, &company).await?;
            fetch_step(store, web, &c, stories).await?;
        }
        Step::Extract { company, limit } => {
            let c = company_arg(store, &company).await?;
            extract_step(store, &c, limit).await?;
        }
        Step::Analyze {
            company,
            questions,
            out,
        } => {
            let c = company_arg(store, &company).await?;
            analyze_step(store, &c, &questions, &out).await?;
        }
        Step::Headline { company, dry_run } => {
            let c = company_arg(store, &company).await?;
            headline::pick(store, &headline_model(), &c, dry_run).await?;
        }
        Step::Questions { company, dry_run } => {
            let c = company_arg(store, &company).await?;
            questions::propose(store, &questions_model(), c.id, dry_run).await?;
        }
    }
    Ok(())
}

async fn ingest_step(store: &Store, entry: &EntryPoints, company: Option<CompanyId>) -> Result<()> {
    let summary = ingest::ingest(store, entry, company).await?;
    for (entry_point, s) in &summary {
        eprintln!(
            "{:<18} runs ok {:>3}  failed {:>3}  leads found {:>5}  new {:>5}",
            entry_point.as_str(),
            s.ok,
            s.failed,
            s.found,
            s.new
        );
    }
    let broken = ingest::broken(&summary);
    if !broken.is_empty() {
        bail!("entry points failed on every query: {broken:?}");
    }
    Ok(())
}

async fn screen_step(store: &Store, c: &CompanyRow, opts: &screen::Options) -> Result<()> {
    let model =
        std::env::var("DRAGONFLY_MODEL_SCREEN").unwrap_or_else(|_| DEFAULT_SCREEN_MODEL.into());
    let s = screen::screen(store, &model, c.id, opts).await?;
    eprintln!(
        "{}: screen rules follow {} skip {}; model follow {} skip {}; unlabeled {}; failed batches {}; {} input / {} output tokens",
        c.name,
        s.rule_follow,
        s.rule_skip,
        s.model_follow,
        s.model_skip,
        s.unlabeled,
        s.failed_batches,
        s.input_tokens,
        s.output_tokens,
    );
    if !opts.dry_run {
        let n = store.screen_counts(c.id).await?;
        eprintln!(
            "{}: leads to follow {}, skipped {}, not screened {}",
            c.name, n.follow, n.skip, n.pending
        );
    }
    if let Some(why) = s.stopped {
        bail!("stopped: {why}");
    }
    Ok(())
}

async fn group_step(store: &Store, c: &CompanyRow) -> Result<()> {
    let s = group::group(store, c.id).await?;
    let n = store.story_counts(c.id).await?;
    eprintln!(
        "{}: group {} leads, {} joined a story, {} new, {} filings moved to their own story; {} stories from {} leads, {} with several leads, {} only on Google News",
        c.name,
        s.leads,
        s.joined,
        s.new_stories,
        s.moved,
        n.stories,
        n.leads,
        n.multi,
        n.google_only,
    );
    Ok(())
}

async fn resolve_step(
    store: &Store,
    google: &GoogleResolver,
    c: &CompanyRow,
    stories: usize,
) -> Result<()> {
    let s = resolve::resolve(store, google, c.id, stories).await?;
    eprintln!(
        "{}: resolve {} Google News links, {} resolved, {} without an answer{}",
        c.name,
        s.planned,
        s.resolved,
        s.failed,
        if s.rate_limited {
            "; stopped, Google is limiting requests"
        } else {
            ""
        },
    );
    Ok(())
}

async fn debug_passages(store: &Store, c: &CompanyRow, document: Option<i64>) -> Result<()> {
    use domain::passages::{Doc, Method, select};
    use std::collections::BTreeMap;

    let names = store.passage_names(c.id).await?;
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut stats: BTreeMap<(String, Method), (usize, usize, usize)> = BTreeMap::new();
    for d in store.lead_documents(c.id).await? {
        let doc = match d.kind.as_str() {
            "post" => Doc::Post,
            "filing" | "annual_report" | "proxy_statement" => Doc::Filing {
                form: d.filing_form.as_deref().unwrap_or_default(),
                own: d.own,
                filer: d.filer.as_deref(),
            },
            _ => Doc::Article,
        };
        let s = select(doc, &d.text, &names);
        if document == Some(d.id) {
            println!(
                "{} ({}, {}):\n{}",
                d.title.as_deref().unwrap_or_default(),
                d.kind,
                s.method.as_str(),
                s.render(&d.text)
            );
            return Ok(());
        }
        let label = match doc {
            Doc::Filing { form, own, .. } => {
                format!("filing {form}{}", if own { " (own)" } else { "" })
            }
            _ => d.kind.clone(),
        };
        let e = stats.entry((label, s.method)).or_default();
        e.0 += 1;
        e.1 += d.text.chars().count();
        e.2 += s.chars(&d.text);
    }
    if document.is_some() {
        bail!("no fetched document with that id for {}", c.name);
    }
    println!(
        "{:<24} {:<11} {:>5} {:>11} {:>11} {:>5}",
        "document", "method", "docs", "chars", "selected", "kept"
    );
    for ((label, method), (docs, all, kept)) in stats {
        let pct = (kept * 100).checked_div(all).unwrap_or(0);
        println!(
            "{label:<24} {:<11} {docs:>5} {all:>11} {kept:>11} {pct:>4}%",
            method.as_str()
        );
    }
    Ok(())
}

async fn extract_step(store: &Store, c: &CompanyRow, limit: usize) -> Result<()> {
    let _lock = store
        .try_lock("extract")
        .await?
        .context("another extract is running")?;
    let docs = extract::unread(extract::prepare(store, c.id).await?, limit);
    if docs.is_empty() {
        eprintln!("{}: extract: nothing new to read", c.name);
        return Ok(());
    }
    let model = extract_model();
    let client = agents::openai::OpenAi::from_env()?;
    let run = store
        .create_extraction_run(c.id, &model, Purpose::Main, None)
        .await?;
    let s = extract::extract(store, &client, &model, c.id, run, None, &docs).await?;
    report_extract(&c.name, &model, &s);
    if let Some(stop) = s.stopped {
        bail!("stopped: {stop}");
    }
    Ok(())
}

fn report_extract(company: &str, model: &str, s: &extract::Summary) {
    let rejected: Vec<String> = s.rejected.iter().map(|(k, v)| format!("{v} {k}")).collect();
    let cost = report::cost(model, s.input_tokens as i64, s.output_tokens as i64)
        .map_or(String::new(), |c| format!(", about ${c:.3}"));
    eprintln!(
        "{company}: extract with {model}: {} documents ({} failed), {} claims kept, rejected: {}{}{}; {} input / {} output tokens{cost}",
        s.documents,
        s.failed,
        s.accepted,
        if rejected.is_empty() {
            "none".into()
        } else {
            rejected.join(", ")
        },
        if s.malformed > 0 {
            format!(", {} malformed", s.malformed)
        } else {
            String::new()
        },
        if s.figures_dropped > 0 {
            format!(", {} figures left off", s.figures_dropped)
        } else {
            String::new()
        },
        s.input_tokens,
        s.output_tokens,
    );
}

async fn compare_extract(
    store: &Store,
    c: &CompanyRow,
    documents: usize,
    models: &[String],
    out: &std::path::Path,
    list: bool,
) -> Result<()> {
    let docs = extract::most_relevant(extract::prepare(store, c.id).await?, documents);
    eprintln!(
        "{}: reading {} documents with {}",
        c.name,
        docs.len(),
        models.join(", ")
    );
    for p in &docs {
        eprintln!(
            "  {:>5} {:<8} {:>3.0}% {:<8} {:<28} {}",
            p.doc.id,
            match p.rank {
                Some((domain::relevance::Lane::Question(q), _)) => format!("Q{q}"),
                Some((domain::relevance::Lane::General, _)) => "general".into(),
                None => "-".into(),
            },
            p.rank.map_or(0.0, |r| r.1),
            p.doc.kind,
            p.doc.site.as_deref().unwrap_or(""),
            p.doc
                .title
                .as_deref()
                .unwrap_or("")
                .chars()
                .take(70)
                .collect::<String>()
        );
    }
    if list {
        return Ok(());
    }
    let client = agents::openai::OpenAi::from_env()?;
    let label = format!("compare {}", Utc::now().format("%Y-%m-%d %H:%M"));
    let mut runs = Vec::new();
    for m in models {
        runs.push(
            store
                .create_extraction_run(c.id, m, Purpose::Trial, Some(&label))
                .await?,
        );
    }
    let results = futures::future::join_all(
        models
            .iter()
            .zip(&runs)
            .map(|(m, run)| extract::extract(store, &client, m, c.id, *run, Some(*run), &docs)),
    )
    .await;
    for (m, r) in models.iter().zip(results) {
        match r {
            Ok(s) => report_extract(&c.name, m, &s),
            Err(e) => eprintln!("{}: {m}: {e:#}", c.name),
        }
    }
    write_report(store, &runs, out).await
}

async fn write_report(store: &Store, runs: &[i64], out: &std::path::Path) -> Result<()> {
    let html = report::compare(store, runs).await?;
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(out, html)?;
    eprintln!("wrote {} (runs {runs:?})", out.display());
    Ok(())
}

async fn fetch_step(store: &Store, web: &Web, c: &CompanyRow, stories: usize) -> Result<()> {
    let s = fetch::fetch(store, web, c.id, &fetch::Options { stories }).await?;
    let outcomes: Vec<String> = s
        .outcomes
        .iter()
        .map(|(o, n)| format!("{} {n}", o.as_str()))
        .collect();
    eprintln!(
        "{}: fetch {} stories, {} documents; attempts: {}; {} stories wait for Google News resolving",
        c.name,
        s.stories,
        s.documents,
        outcomes.join(", "),
        s.need_resolving,
    );
    let completed = fetch::complete_filings(store, web, c.id).await?;
    if completed > 0 {
        eprintln!("{}: fetch completed {completed} cut-off filings", c.name);
    }
    for n in store.fetch_counts(c.id).await? {
        eprintln!(
            "  all attempts: {:<12} {:>5} from {:>4} sites",
            n.outcome, n.attempts, n.sites
        );
    }
    Ok(())
}

/// A company by id, ticker, name or alias, or by part of its name if that is unambiguous.
async fn company_arg(store: &Store, query: &str) -> Result<CompanyRow> {
    let mut found = store.find_companies(query).await?;
    match found.len() {
        0 => bail!("no company matches {query:?}; add it with `dragonfly add \"{query}\"`"),
        1 => Ok(found.remove(0)),
        _ => {
            let names: Vec<String> = found
                .iter()
                .map(|c| format!("{} (id {})", c.name, c.id))
                .collect();
            bail!("{query:?} matches several companies: {}", names.join(", "))
        }
    }
}

fn step_result(step: &str, c: &CompanyRow, result: Result<()>) {
    if let Err(e) = result {
        eprintln!(
            "{step} failed: {e:#}; rerun with `dragonfly step {step} \"{}\"`",
            c.name
        );
    }
}

fn print<T: serde::Serialize>(value: &T) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

async fn open_store() -> Result<Store> {
    let url = std::env::var("DATABASE_URL").context("DATABASE_URL is not set")?;
    let store = Store::connect(&url).await?;
    store.migrate().await?;
    Ok(store)
}

fn extract_model() -> String {
    std::env::var("DRAGONFLY_MODEL_EXTRACT").unwrap_or_else(|_| DEFAULT_EXTRACT_MODEL.into())
}

async fn analyze_step(
    store: &Store,
    c: &CompanyRow,
    only: &[i64],
    out: &std::path::Path,
) -> Result<()> {
    use futures::StreamExt;
    let model = analyst_model();
    let client = agents::openai::OpenAi::from_env()?;
    let open = store.question_rows(c.id).await?;
    let questions: Vec<(i64, String)> = open
        .into_iter()
        .filter(|q| {
            if only.is_empty() {
                q.supports + q.contradicts + q.informs > 0
            } else {
                only.contains(&q.id)
            }
        })
        .map(|q| (q.id, q.text))
        .collect();
    if questions.is_empty() {
        bail!("no open question to analyze");
    }
    eprintln!(
        "{}: analyzing {} questions with {model}",
        c.name,
        questions.len()
    );
    let (client, model) = (&client, model.as_str());
    let results: Vec<Result<(String, analyst::Outcome)>> =
        futures::stream::iter(questions.iter().map(|(id, text)| async move {
            let o = analyst::analyze(store, client, model, c, (*id, text)).await?;
            Ok((text.clone(), o))
        }))
        .buffered(3)
        .collect()
        .await;
    let outcomes: Vec<(String, analyst::Outcome)> = results.into_iter().collect::<Result<_>>()?;
    let (mut input, mut output) = (0, 0);
    for (_, o) in &outcomes {
        input += o.input_tokens;
        output += o.output_tokens;
        let v = o.verdict.as_ref();
        eprintln!(
            "  Q{}: {} (analysis {}), {} tool calls, {} for / {} against{}",
            o.question,
            o.status,
            o.analysis,
            o.tool_calls,
            v.map_or(0, |v| v.supports.len()),
            v.map_or(0, |v| v.contradicts.len()),
            o.error
                .as_deref()
                .map(|e| format!(", error: {e}"))
                .unwrap_or_default()
        );
    }
    let cost = report::cost(model, input as i64, output as i64)
        .map_or(String::new(), |c| format!(", about ${c:.2}"));
    eprintln!("  {input} input / {output} output tokens{cost}");
    let md = analyst::report(store, c, &outcomes).await?;
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(out, md)?;
    eprintln!("wrote {}", out.display());
    Ok(())
}

fn analyst_model() -> String {
    std::env::var("DRAGONFLY_MODEL_ANALYST").unwrap_or_else(|_| DEFAULT_ANALYST_MODEL.into())
}

fn questions_model() -> String {
    std::env::var("DRAGONFLY_MODEL_QUESTIONS").unwrap_or_else(|_| DEFAULT_QUESTIONS_MODEL.into())
}

fn headline_model() -> String {
    std::env::var("DRAGONFLY_MODEL_HEADLINE").unwrap_or_else(|_| DEFAULT_HEADLINE_MODEL.into())
}

fn select_model() -> String {
    std::env::var("DRAGONFLY_MODEL_SELECT").unwrap_or_else(|_| DEFAULT_SELECT_MODEL.into())
}

fn resolve_model() -> String {
    std::env::var("DRAGONFLY_MODEL_RESOLVE").unwrap_or_else(|_| DEFAULT_RESOLVE_MODEL.into())
}

async fn default_plan(store: &Store, c: &CompanyRow) -> Result<()> {
    let planned = plan(&c.name, c.cik, &ranked(&store.known(c.id).await?));
    let added = store.save_plan(c.id, &planned).await?;
    eprintln!("{added} new of {} planned queries", planned.len());
    Ok(())
}

fn report_sec(s: &sec::Summary) {
    eprintln!(
        "SEC: {} officers and directors ({} new), {} peers ({} new)",
        s.people, s.people_new, s.peers, s.peers_new
    );
    for e in &s.errors {
        eprintln!("  {e}");
    }
}
