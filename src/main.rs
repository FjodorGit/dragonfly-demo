mod agents;
mod alert;
mod analyst;
mod answers;
mod api;
mod eval;
mod evidence;
mod extract;
mod facts;
mod fetch;
mod figures;
mod follow;
mod group;
mod headline;
mod ingest;
mod needs;
mod overview;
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
mod subquestions;
mod tiers;
mod tools;

use anyhow::{Context, Result, bail};
use chrono::{Duration, Utc};
use clap::{Parser, Subcommand};
use domain::lead::{EntryPoint, Query};
use domain::plan::{plan, ranked};

use sources::entry::EntryPoints;
use sources::google_resolve::GoogleResolver;
use sources::http::Http;
use sources::web::Web;
use store::claims::Purpose;
use store::model::CompanyRow;
use store::{CompanyId, Store};

const ANALYSIS_REPORT: &str = "reports/analysis.md";
/// Claims linked per run, so that a new question is worked through over several runs.
const LINK_CLAIMS: usize = 300;
/// Questions analyzed at once.
const ANALYSTS: usize = 6;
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
        #[command(flatten)]
        limits: Limits,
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
    /// Inspect sources and compare models. Model comparisons log their calls.
    #[command(subcommand)]
    Debug(Debug),
    /// Score the system's decisions against answers we worked out ourselves.
    #[command(subcommand)]
    Eval(Eval),
}

#[derive(Subcommand)]
enum Eval {
    /// Write the figures, sources and what the reader needs to know to label, without the
    /// system's decisions; labels already written are kept.
    Export {
        company: String,
        #[arg(long, default_value = "eval")]
        dir: std::path::PathBuf,
    },
    /// Compare the labels with what the system decides now, and list every miss.
    Score {
        company: String,
        #[arg(long, default_value = "eval")]
        dir: std::path::PathBuf,
        /// Score the held-out cases too.
        #[arg(long)]
        holdout: bool,
    },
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
    /// Extract segments, products, competitors, partners, executives, revenue sources,
    /// competition and risks from the latest 10-K.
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
        #[arg(long, default_value_t = 500, value_parser = clap::value_parser!(i64).range(0..))]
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
    /// Read fetched documents into claims, best-ranked first. Reading one again retires the
    /// claims of its earlier reading.
    Extract {
        company: String,
        #[arg(long, value_enum, default_value_t = extract::Pick::Unread)]
        pick: extract::Pick,
        /// Only list the documents that would be read.
        #[arg(long)]
        list: bool,
        #[arg(long, default_value_t = EXTRACT_DOCUMENTS)]
        limit: usize,
        /// Only these documents, if `pick` takes them.
        #[arg(long = "document")]
        documents: Vec<i64>,
    },
    /// Answer the open questions through the database tools; writes a markdown report.
    Analyze {
        company: String,
        /// Question ids; default every open question with linked claims.
        #[arg(long = "question", short)]
        questions: Vec<i64>,
        #[arg(long, default_value = ANALYSIS_REPORT)]
        out: std::path::PathBuf,
    },
    /// Bring the answers up to date as `run` does: review those behind on new facts, and write
    /// again those the review finds outdated or that cite a replaced figure or retired claim.
    Answer {
        company: String,
        /// Only list the questions due and why, without a model call.
        #[arg(long)]
        list: bool,
    },
    /// Decide what kind of source each site is: rules first, then a model.
    Tiers {
        company: String,
        /// Judge every site anew.
        #[arg(long)]
        again: bool,
    },
    /// Pick the figure that opens the primer, from the claims read so far.
    Headline {
        company: String,
        /// Print the model request without sending it.
        #[arg(long)]
        dry_run: bool,
    },
    /// Write the sentences that open the primer, from the filings and what was found since.
    Overview {
        company: String,
        /// Print the model request without sending it.
        #[arg(long)]
        dry_run: bool,
    },
    /// Compare figures of one metric: which were replaced, which are disputed.
    Figures { company: String },
    /// Find the claims that help answer each subquestion.
    Link {
        company: String,
        #[arg(long, default_value_t = LINK_CLAIMS)]
        limit: usize,
    },
    /// Join claims that assert the same fact, and name who each rests on.
    Facts { company: String },
    /// Demote sites that keep refusing us, follow sources whose documents help answer the
    /// questions and quiet those that stopped, and poll the feeds of those followed.
    Sources { company: String },
    /// Split the open questions that were not split yet into the questions they ask.
    Split {
        company: String,
        /// Split all open questions, replacing their subquestions.
        #[arg(long)]
        again: bool,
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
    /// Group a sample of look-alike claims into facts with one or more models and write a
    /// markdown report; stores no facts.
    GroupSample {
        company: String,
        #[arg(long, default_value_t = 80)]
        claims: usize,
        /// Another seed draws another sample.
        #[arg(long, default_value_t = 0)]
        seed: u64,
        /// Only sets with a claim containing this text.
        #[arg(long)]
        about: Option<String>,
        #[arg(
            long,
            value_delimiter = ',',
            default_value = "gpt-6-luna,gpt-6.1-terra"
        )]
        models: Vec<String>,
        /// Only write which claims would be compared.
        #[arg(long)]
        dry_run: bool,
        #[arg(long, default_value = "reports/group-sample.md")]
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
        #[arg(long, default_value_t = 7, value_parser = clap::value_parser!(i64).range(0..=36500))]
        days: i64,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
}

fn contact_http() -> Result<Http> {
    let agent = std::env::var("DRAGONFLY_USER_AGENT")
        .context("set DRAGONFLY_USER_AGENT to \"<name> <contact email>\" for SEC and Wikimedia")?;
    Ok(Http::contact(&agent)?)
}

fn open_http() -> Result<Http> {
    let agent =
        std::env::var("DRAGONFLY_WEB_USER_AGENT").unwrap_or_else(|_| DEFAULT_WEB_USER_AGENT.into());
    Ok(Http::new(&agent)?)
}

fn entry_points() -> Result<EntryPoints> {
    Ok(EntryPoints::new(contact_http()?, open_http()?))
}

#[tokio::main]
async fn main() -> Result<()> {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "info,sqlx=warn".into());
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();
    match Cli::parse().command {
        Command::Add { name, questions } => {
            let store = open_store().await?;
            add(&store, &entry_points()?, &name, &questions).await?;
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
                println!("    setup: {}", setup_line(&store, &c).await?);
                for (_, q) in store.questions(c.id).await? {
                    println!("    ? {q}");
                }
            }
        }
        Command::Ask { company, question } => {
            let store = open_store().await?;
            let c = company_arg(&store, &company).await?;
            store.add_question(c.id, &question, "user").await?;
            follow_questions(&store, &c).await;
        }
        Command::Run { company, limits } => {
            run(&open_store().await?, company.as_deref(), limits).await?
        }
        Command::Serve { listen, web } => api::serve(open_store().await?, listen, &web).await?,
        Command::Step(step) => run_step(&open_store().await?, step).await?,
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
        Command::Debug(Debug::GroupSample {
            company,
            claims,
            seed,
            about,
            models,
            dry_run,
            out,
        }) => {
            let store = open_store().await?;
            let c = company_arg(&store, &company).await?;
            let opts = facts::Sample {
                claims,
                seed,
                about: about.as_deref(),
                models: &models,
                dry_run,
            };
            write_out(&out, &facts::sample(&store, &c, &opts).await?)?;
        }
        Command::Eval(Eval::Export { company, dir }) => {
            let store = open_store().await?;
            let c = company_arg(&store, &company).await?;
            eval::export(&store, &c, &dir).await?;
            needs::export(&store, &c, &eval::dir(&dir, &c)).await?;
        }
        Command::Eval(Eval::Score {
            company,
            dir,
            holdout,
        }) => {
            let store = open_store().await?;
            let c = company_arg(&store, &company).await?;
            let figures = eval::score(&store, &c, &dir, holdout).await;
            needs::score(&store, &c, &eval::dir(&dir, &c)).await?;
            figures?;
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
            print(&entry_points()?.resolve(&name).await?)?;
        }
        Command::Debug(Debug::Search {
            entry_point,
            phrase,
            days,
            limit,
        }) => {
            let entry = entry_points()?;
            let query = Query {
                phrase,
                since: Some(Utc::now() - Duration::days(days)),
                limit,
            };
            if entry_point == "all" {
                for outcome in entry.search_all(&query).await {
                    let name = outcome.search.as_str();
                    match outcome.result {
                        Ok(leads) => {
                            eprintln!("{name}: {} leads", leads.len());
                            print(&leads)?;
                        }
                        Err(e) => eprintln!("{name}: FAILED: {e}"),
                    }
                }
            } else {
                let search = EntryPoint::parse(&entry_point)
                    .ok_or_else(|| anyhow::anyhow!("unknown entry point {entry_point:?}"))?;
                let outcome = entry.run(search, &query).await;
                let leads = outcome.result?;
                print(&leads)?;
                eprintln!("{} leads", leads.len());
                if let Some(missed) = outcome.missed {
                    eprintln!("missed {missed}");
                }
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
        let profile_model = model("SELECT");
        let (filed, profiled) = tokio::join!(
            sec::refresh(store, &entry.edgar, id),
            profile::profile(store, entry, &profile_model, id, false),
        );
        report_sec(&filed?);
        step_result("profile", &c, profiled);
        // Last, so it also merges the executives the 10-K names.
        step_result(
            "people",
            &c,
            people::resolve(store, &model("RESOLVE"), id, false).await,
        );
    }
    default_plan(store, &c).await?;
    if store.questions(id).await?.is_empty() {
        eprintln!(
            "no open questions yet: add some with `dragonfly ask \"{}\" \"<question>\"`",
            c.name
        );
    } else {
        follow_questions(store, &c).await;
    }
    eprintln!("next: `dragonfly run \"{}\"`", c.name);
    Ok(())
}

/// What depends on the open questions: the searches, and what claims are collected for.
async fn follow_questions(store: &Store, c: &CompanyRow) {
    let (select_model, split_model) = (model("SELECT"), model("SPLIT"));
    let (selected, split) = tokio::join!(
        select::select(store, &select_model, c.id, false),
        subquestions::split(store, &split_model, c, false),
    );
    step_result("select", c, selected);
    step_result("split", c, split);
}

#[derive(clap::Args)]
struct Limits {
    /// Most leads to screen per company in this run.
    #[arg(long, default_value_t = 2000, value_parser = clap::value_parser!(i64).range(0..))]
    screen_limit: i64,
    /// Most stories to fetch per company in this run.
    #[arg(long, default_value_t = FETCH_STORIES)]
    fetch_stories: usize,
    /// Most documents to read into claims per company in this run.
    #[arg(long, default_value_t = EXTRACT_DOCUMENTS)]
    extract_documents: usize,
    /// Claims checked against the subquestions, at most.
    #[arg(long, default_value_t = LINK_CLAIMS)]
    link_claims: usize,
}

/// From search to answers. A failing step is reported and the rest still run; the operator is
/// pinged with the outcome, and each run is a `job_run`.
async fn run(store: &Store, company: Option<&str>, limits: Limits) -> Result<()> {
    let ping = alert::Ping::from_env();
    ping.start().await;
    let result = run_logged(store, company, limits).await;
    ping.finish(&result).await;
    result
}

async fn run_logged(store: &Store, company: Option<&str>, limits: Limits) -> Result<()> {
    let _lock = store
        .try_lock(store::RUN_LOCK)
        .await?
        .context("another run is active")?;
    let job = store.start_job().await?;
    let result = run_steps(store, company, limits).await;
    let (failed, error) = match &result {
        Ok(failed) => (failed.clone(), None),
        Err(e) => (Vec::new(), Some(format!("{e:#}"))),
    };
    store.finish_job(job, &failed, error.as_deref()).await?;
    result?;
    if !failed.is_empty() {
        bail!("failed: {}", failed.join(", "));
    }
    Ok(())
}

/// The failed steps, as "<company> <step>".
async fn run_steps(store: &Store, company: Option<&str>, limits: Limits) -> Result<Vec<String>> {
    let contact = contact_http()?;
    let open = open_http()?;
    let entry = EntryPoints::new(contact.clone(), open.clone());
    let google = GoogleResolver::new(open.clone());
    let web = Web::new(open, contact);
    let Limits {
        screen_limit,
        fetch_stories,
        extract_documents,
        link_claims,
    } = limits;
    let companies = match company {
        Some(name) => vec![company_arg(store, name).await?],
        None => store.companies().await?,
    };
    let mut failed = Vec::new();

    if let Err(e) = ingest_step(store, &entry, company.map(|_| companies[0].id)).await {
        eprintln!("ingest: {e:#}");
        failed.push("ingest".to_string());
    }
    for c in &companies {
        let mut note = |step: &str, result: Result<()>| {
            if let Err(e) = result {
                eprintln!("{}: {step}: {e:#}", c.name);
                failed.push(format!("{} {step}", c.name));
            }
        };
        let opts = screen::Options {
            limit: screen_limit,
            batch: SCREEN_BATCH,
            dry_run: false,
        };
        note("screen", screen_step(store, c, &opts).await);
        note("group", group_step(store, c).await);
        note(
            "resolve",
            resolve_step(store, &google, c, RESOLVE_STORIES).await,
        );
        note("fetch", fetch_step(store, &web, c, fetch_stories).await);
        note(
            "extract",
            extract_step(store, c, extract::Pick::Unread, extract_documents, &[]).await,
        );
        note("facts", facts::group(store, &model("FACTS"), c).await);
        note(
            "tiers",
            tiers::classify(store, &model("TIERS"), c, false).await,
        );
        note(
            "figures",
            figures::compare(store, &model("FIGURES"), c).await,
        );
        note(
            "questions",
            questions::propose(store, &model("QUESTIONS"), c.id, false).await,
        );
        note(
            "split",
            subquestions::split(store, &model("SPLIT"), c, false).await,
        );
        note(
            "link",
            subquestions::link(store, &model("LINK"), c, link_claims).await,
        );
        note("sources", sources_step(store, &entry, c).await);
        note("analyze", answer_step(store, c).await);
        note(
            "headline",
            headline::pick(store, &model("HEADLINE"), c, headline::Mode::Refresh).await,
        );
        note(
            "overview",
            overview::write(store, &model("OVERVIEW"), c, overview::Mode::Refresh).await,
        );
    }
    Ok(failed)
}

async fn run_step(store: &Store, step: Step) -> Result<()> {
    match step {
        Step::Sec { company } => {
            let c = company_arg(store, &company).await?;
            report_sec(&sec::refresh(store, &entry_points()?.edgar, c.id).await?);
        }
        Step::People { company, dry_run } => {
            let c = company_arg(store, &company).await?;
            people::resolve(store, &model("RESOLVE"), c.id, dry_run).await?;
        }
        Step::Profile { company, dry_run } => {
            let c = company_arg(store, &company).await?;
            profile::profile(store, &entry_points()?, &model("SELECT"), c.id, dry_run).await?;
        }
        Step::Plan { company } => {
            let c = company_arg(store, &company).await?;
            default_plan(store, &c).await?;
        }
        Step::Select { company, dry_run } => {
            let c = company_arg(store, &company).await?;
            select::select(store, &model("SELECT"), c.id, dry_run).await?;
        }
        Step::Ingest { company } => {
            let id = match company {
                Some(name) => Some(company_arg(store, &name).await?.id),
                None => None,
            };
            ingest_step(store, &entry_points()?, id).await?;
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
            resolve_step(store, &GoogleResolver::new(open_http()?), &c, stories).await?;
        }
        Step::Fetch { company, stories } => {
            let c = company_arg(store, &company).await?;
            fetch_step(store, &Web::new(open_http()?, contact_http()?), &c, stories).await?;
        }
        Step::Extract {
            company,
            pick,
            list,
            limit,
            documents,
        } => {
            let c = company_arg(store, &company).await?;
            if list {
                for p in extract::choose(prepare_only(store, &c, pick, &documents).await?, limit) {
                    println!(
                        "{:>5} {:>7} chars  {}",
                        p.doc.id,
                        p.selection.chars(&p.doc.text),
                        p.doc.title.as_deref().unwrap_or("untitled")
                    );
                }
                return Ok(());
            }
            extract_step(store, &c, pick, limit, &documents).await?;
        }
        Step::Analyze {
            company,
            questions,
            out,
        } => {
            let c = company_arg(store, &company).await?;
            analyze_step(store, &c, &questions, &out).await?;
        }
        Step::Answer { company, list } => {
            let c = company_arg(store, &company).await?;
            if list {
                for d in store
                    .due_answers(c.id, domain::verdict::RULE_VERSION)
                    .await?
                {
                    let facts = match d.analysis {
                        Some(a) if d.reason == "new_facts" => {
                            let mut f: Vec<i64> = store
                                .unconsidered(a)
                                .await?
                                .into_iter()
                                .map(|p| p.0)
                                .collect();
                            f.dedup();
                            format!(", {} new facts", f.len())
                        }
                        _ => String::new(),
                    };
                    println!("Q{:<4} {}{facts}", d.question, d.reason);
                }
                return Ok(());
            }
            answer_step(store, &c).await?;
        }
        Step::Tiers { company, again } => {
            let c = company_arg(store, &company).await?;
            tiers::classify(store, &model("TIERS"), &c, again).await?;
        }
        Step::Headline { company, dry_run } => {
            let c = company_arg(store, &company).await?;
            let mode = if dry_run {
                headline::Mode::Preview
            } else {
                headline::Mode::Force
            };
            headline::pick(store, &model("HEADLINE"), &c, mode).await?;
        }
        Step::Overview { company, dry_run } => {
            let c = company_arg(store, &company).await?;
            let mode = if dry_run {
                overview::Mode::Preview
            } else {
                overview::Mode::Force
            };
            overview::write(store, &model("OVERVIEW"), &c, mode).await?;
        }
        Step::Link { company, limit } => {
            let c = company_arg(store, &company).await?;
            subquestions::link(store, &model("LINK"), &c, limit).await?;
        }
        Step::Sources { company } => {
            let c = company_arg(store, &company).await?;
            sources_step(store, &entry_points()?, &c).await?;
        }
        Step::Figures { company } => {
            let c = company_arg(store, &company).await?;
            figures::compare(store, &model("FIGURES"), &c).await?;
        }
        Step::Facts { company } => {
            let c = company_arg(store, &company).await?;
            facts::group(store, &model("FACTS"), &c).await?;
        }
        Step::Split { company, again } => {
            let c = company_arg(store, &company).await?;
            subquestions::split(store, &model("SPLIT"), &c, again).await?;
        }
        Step::Questions { company, dry_run } => {
            let c = company_arg(store, &company).await?;
            questions::propose(store, &model("QUESTIONS"), c.id, dry_run).await?;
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
        for m in &s.missed {
            eprintln!("  missed for {m}");
        }
    }
    let broken = ingest::broken(&summary);
    if !broken.is_empty() {
        bail!("entry points failed on every query: {broken:?}");
    }
    Ok(())
}

async fn screen_step(store: &Store, c: &CompanyRow, opts: &screen::Options) -> Result<()> {
    let model = model("SCREEN");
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
    use domain::passages::Method;
    use std::collections::BTreeMap;

    let mut stats: BTreeMap<(String, Method), (usize, usize, usize)> = BTreeMap::new();
    for p in extract::prepare(store, c.id, None).await? {
        let (d, s) = (p.doc, p.selection);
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
        let label = match d.filing_form {
            Some(form) => format!("filing {form}{}", if d.own { " (own)" } else { "" }),
            None => d.kind,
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

async fn extract_step(
    store: &Store,
    c: &CompanyRow,
    pick: extract::Pick,
    limit: usize,
    only: &[i64],
) -> Result<()> {
    let _lock = store
        .try_lock("extract")
        .await?
        .context("another extract is running")?;
    let docs = extract::choose(prepare_only(store, c, pick, only).await?, limit);
    if docs.is_empty() {
        eprintln!("{}: extract: nothing new to read", c.name);
        return Ok(());
    }
    let model = model("EXTRACT");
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

/// The documents `pick` takes, only those in `only` if it is not empty.
async fn prepare_only(
    store: &Store,
    c: &CompanyRow,
    pick: extract::Pick,
    only: &[i64],
) -> Result<Vec<extract::Prepared>> {
    let mut docs = extract::prepare(store, c.id, Some(pick)).await?;
    if !only.is_empty() {
        docs.retain(|p| only.contains(&p.doc.id));
    }
    Ok(docs)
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
    let docs = extract::most_relevant(extract::prepare(store, c.id, None).await?, documents);
    eprintln!(
        "{}: reading {} documents with {}",
        c.name,
        docs.len(),
        models.join(", ")
    );
    for p in &docs {
        eprintln!(
            "  {:>5} {:<8} rank {:>3} {:<8} {:<28} {}",
            p.doc.id,
            match p.rank {
                Some((domain::relevance::Lane::Question(q), _)) => format!("Q{q}"),
                Some((domain::relevance::Lane::General, _)) => "general".into(),
                None => "-".into(),
            },
            p.rank.map_or(0, |r| r.1),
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
    write_out(out, &html)
}

async fn fetch_step(store: &Store, web: &Web, c: &CompanyRow, stories: usize) -> Result<()> {
    let s = fetch::fetch(store, web, c.id, stories).await?;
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
    if s.completed > 0 {
        eprintln!(
            "{}: fetch completed {} cut-off filings",
            c.name, s.completed
        );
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

/// Answers the questions whose evidence changed since their last answer.
async fn answer_step(store: &Store, c: &CompanyRow) -> Result<()> {
    let due = store
        .due_answers(c.id, domain::verdict::RULE_VERSION)
        .await?;
    if due.is_empty() {
        eprintln!("{}: analyze: every answer is up to date", c.name);
        return Ok(());
    }
    let client = agents::openai::OpenAi::from_env()?;
    let subquestions = evidence::subquestions(store, c.id).await?;
    let (jobs, failed) =
        answers::plan(store, &client, &model("REVIEW"), c, &due, &subquestions).await;
    let written = if jobs.is_empty() {
        eprintln!("{}: analyze: the answers still hold", c.name);
        Ok(())
    } else {
        let out = format!("reports/analysis-{}.md", c.id);
        analyze_questions(store, c, jobs, std::path::Path::new(&out)).await
    };
    anyhow::ensure!(failed == 0, "{failed} reviews failed");
    written
}

async fn analyze_step(
    store: &Store,
    c: &CompanyRow,
    only: &[i64],
    out: &std::path::Path,
) -> Result<()> {
    let subquestions = evidence::subquestions(store, c.id).await?;
    let jobs = store
        .question_rows(c.id)
        .await?
        .into_iter()
        .filter(|q| {
            let mut of = subquestions.iter().filter(|s| s.question == q.id);
            if only.is_empty() {
                of.any(|s| s.evidence.claims > 0)
            } else {
                only.contains(&q.id) && of.next().is_some()
            }
        })
        .map(|q| {
            let why = analyst::Why {
                reason: "manual".into(),
                ..Default::default()
            };
            (q.id, why)
        })
        .collect();
    analyze_questions(store, c, jobs, out).await
}

async fn analyze_questions(
    store: &Store,
    c: &CompanyRow,
    jobs: Vec<(i64, analyst::Why)>,
    out: &std::path::Path,
) -> Result<()> {
    use futures::StreamExt;
    let model = model("ANALYST");
    let client = agents::openai::OpenAi::from_env()?;
    let texts: std::collections::HashMap<i64, String> = store
        .question_rows(c.id)
        .await?
        .into_iter()
        .map(|q| (q.id, q.text))
        .collect();
    let subquestions = evidence::subquestions(store, c.id).await?;
    let of = |q: i64| -> Vec<&evidence::Subquestion> {
        subquestions.iter().filter(|s| s.question == q).collect()
    };
    let jobs: Vec<(i64, String, analyst::Why)> = jobs
        .into_iter()
        .filter_map(|(id, why)| texts.get(&id).map(|t| (id, t.clone(), why)))
        .collect();
    if jobs.is_empty() {
        bail!("no open question to analyze; run `dragonfly step link` first");
    }
    eprintln!(
        "{}: analyzing {} questions with {model}",
        c.name,
        jobs.len()
    );
    let (client, model) = (&client, model.as_str());
    let results: Vec<Result<(String, analyst::Outcome)>> =
        futures::stream::iter(jobs.iter().map(|(id, text, why)| {
            let subquestions = of(*id);
            async move {
                let o = analyst::analyze(store, client, model, c, (*id, text), &subquestions, why)
                    .await?;
                Ok((text.clone(), o))
            }
        }))
        .buffered(ANALYSTS)
        .collect()
        .await;
    let outcomes: Vec<(String, analyst::Outcome)> = results.into_iter().collect::<Result<_>>()?;
    let (mut input, mut output) = (0, 0);
    for (_, o) in &outcomes {
        input += o.input_tokens;
        output += o.output_tokens;
        let points: usize = o
            .verdict
            .iter()
            .flat_map(|v| &v.answers)
            .map(|a| a.points.len())
            .sum();
        eprintln!(
            "  Q{}: {} (analysis {}), {} tool calls, {points} points{}",
            o.question,
            o.status,
            o.analysis,
            o.tool_calls,
            o.error
                .as_deref()
                .map(|e| format!(", error: {e}"))
                .unwrap_or_default()
        );
    }
    let cost = report::cost(model, input as i64, output as i64)
        .map_or(String::new(), |c| format!(", about ${c:.2}"));
    eprintln!("  {input} input / {output} output tokens{cost}");
    let md = analyst::report(store, c, &subquestions, &outcomes).await?;
    write_out(out, &md)?;
    let failed = outcomes.iter().filter(|(_, o)| o.verdict.is_none()).count();
    anyhow::ensure!(failed == 0, "analysis failed for {failed} questions");
    Ok(())
}

fn write_out(out: &std::path::Path, text: &str) -> Result<()> {
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(out, text)?;
    eprintln!("wrote {}", out.display());
    Ok(())
}

fn model(step: &str) -> String {
    let default = match step {
        "RESOLVE" | "SCREEN" | "EXTRACT" => "gpt-6-luna",
        "SPLIT" => "gpt-6.3-astra",
        _ => "gpt-6.1-terra",
    };
    std::env::var(format!("DRAGONFLY_MODEL_{step}")).unwrap_or_else(|_| default.into())
}

/// When each setup step last finished and which model decided, so a skipped step or a
/// development model shows.
async fn setup_line(store: &Store, c: &CompanyRow) -> Result<String> {
    let mut steps = vec![("select", agents::select_entities::TASK)];
    if c.cik.is_some() {
        steps.splice(
            0..0,
            [
                ("sec", sec::TASK),
                ("profile", agents::extract_profile::TASK),
                ("people", agents::resolve_people::TASK),
            ],
        );
    }
    let kinds: Vec<&str> = steps.iter().map(|(_, kind)| *kind).collect();
    let done = store.latest_decisions(c.id, &kinds).await?;
    Ok(steps
        .iter()
        .map(
            |(step, kind)| match done.iter().find(|(k, _, _)| k == kind) {
                None => format!("{step} NEVER RUN"),
                Some((_, model, at)) => format!(
                    "{step} {}{}",
                    at.format("%Y-%m-%d"),
                    model
                        .as_deref()
                        .map_or(String::new(), |m| format!(" ({m})"))
                ),
            },
        )
        .collect::<Vec<_>>()
        .join(", "))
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

async fn sources_step(store: &Store, entry: &EntryPoints, c: &CompanyRow) -> Result<()> {
    let s = follow::update(store, &entry.feeds, c.id).await?;
    let list = |what: &str, sites: &[String]| {
        if !sites.is_empty() {
            eprintln!("{}: sources {what}: {}", c.name, sites.join(", "));
        }
    };
    list("demoted", &s.demoted);
    list("restored", &s.restored);
    list("followed", &s.followed);
    list("quiet", &s.quiet);
    list("feeds found", &s.feeds_found);
    if s.polling_started + s.polling_stopped > 0 {
        eprintln!(
            "{}: sources: polling {} new feeds, stopped {}",
            c.name, s.polling_started, s.polling_stopped
        );
    }
    Ok(())
}
