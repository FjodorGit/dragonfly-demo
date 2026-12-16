mod agents;
mod ingest;
mod people;
mod profile;
mod sec;
mod select;
mod sources;
mod store;

use anyhow::{Context, Result};
use chrono::{Duration, Utc};
use clap::{Parser, Subcommand};
use domain::lead::Query;
use domain::plan::{plan, ranked};

use sources::entry::{EntryPoints, Search};
use sources::http::Http;
use store::{CompanyId, Store};

/// Mid-tier reasoning model for one-off calls per company. Override with DRAGONFLY_MODEL_SELECT.
const DEFAULT_SELECT_MODEL: &str = "gpt-6.1-terra";
/// Name matching is easy; the cheapest model. Override with DRAGONFLY_MODEL_RESOLVE.
const DEFAULT_RESOLVE_MODEL: &str = "gpt-6-luna";

#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Resolve a company, store its profile and plan its queries.
    #[command(subcommand)]
    Company(CompanyCommand),
    /// Open questions per company; they steer what the system searches for.
    #[command(subcommand)]
    Question(QuestionCommand),
    /// Run every active query since its cursor and store the leads.
    Ingest {
        #[arg(long)]
        company_id: Option<CompanyId>,
    },
    /// Query entry points by hand and print JSON.
    #[command(subcommand)]
    Entry(EntryCommand),
}

#[derive(Subcommand)]
enum CompanyCommand {
    /// Resolve and store a company, read its officers and peers from SEC filings, and save
    /// the default plan.
    Add { name: String },
    /// Refresh officers and directors (Forms 3/4) and the peer group (proxy statement).
    Sec {
        company_id: CompanyId,
        /// Replace the active queries with the default plan; drops a model's selection.
        #[arg(long)]
        replan: bool,
    },
    /// Merge duplicate people and set the names news uses for them (cheap model call).
    People {
        company_id: CompanyId,
        /// Print the model request without sending it.
        #[arg(long)]
        dry_run: bool,
        /// Then replace the active queries with the default plan; drops a model's selection.
        #[arg(long)]
        replan: bool,
    },
    /// Extract segments, products, competitors, partners and executives from the latest 10-K.
    Profile {
        company_id: CompanyId,
        /// Fetch and store the report and print the model request without sending it.
        #[arg(long)]
        dry_run: bool,
    },
    /// Let a model choose which related entities to search for, given the open questions.
    Select {
        company_id: CompanyId,
        /// Print the model request without sending it.
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Subcommand)]
enum QuestionCommand {
    Add { company_id: CompanyId, text: String },
    List { company_id: CompanyId },
}

#[derive(Subcommand)]
enum EntryCommand {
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
    let entry = EntryPoints::new(Http::new(&user_agent)?);

    match cli.command {
        Command::Company(CompanyCommand::Add { name }) => {
            let store = open_store().await?;
            let profile = entry.resolve(&name).await?;
            let id = store.save_company(&profile).await?;
            eprintln!(
                "company {id}: {} ({} related in Wikidata)",
                profile.name,
                profile.related.len()
            );
            if profile.cik.is_some() {
                report_sec(&sec::refresh(&store, &entry.edgar, id).await?);
            }
            default_plan(&store, id, &profile.name, profile.cik).await?;
        }
        Command::Company(CompanyCommand::People {
            company_id,
            dry_run,
            replan,
        }) => {
            let store = open_store().await?;
            let model = std::env::var("DRAGONFLY_MODEL_RESOLVE")
                .unwrap_or_else(|_| DEFAULT_RESOLVE_MODEL.into());
            people::resolve(&store, &model, company_id, dry_run).await?;
            if replan && !dry_run {
                let company = store
                    .company(company_id)
                    .await?
                    .context("no such company")?;
                default_plan(&store, company_id, &company.name, company.cik).await?;
            }
        }
        Command::Company(CompanyCommand::Sec { company_id, replan }) => {
            let store = open_store().await?;
            report_sec(&sec::refresh(&store, &entry.edgar, company_id).await?);
            if replan {
                let company = store
                    .company(company_id)
                    .await?
                    .context("no such company")?;
                default_plan(&store, company_id, &company.name, company.cik).await?;
            }
        }
        Command::Company(CompanyCommand::Profile {
            company_id,
            dry_run,
        }) => {
            let store = open_store().await?;
            profile::profile(&store, &entry, &select_model(), company_id, dry_run).await?;
        }
        Command::Company(CompanyCommand::Select {
            company_id,
            dry_run,
        }) => {
            let store = open_store().await?;
            select::select(&store, &select_model(), company_id, dry_run).await?;
        }
        Command::Question(QuestionCommand::Add { company_id, text }) => {
            let store = open_store().await?;
            let id = store.add_question(company_id, &text, "user").await?;
            eprintln!("question {id}");
        }
        Command::Question(QuestionCommand::List { company_id }) => {
            let store = open_store().await?;
            for (id, text) in store.questions(company_id).await? {
                println!("{id}\t{text}");
            }
        }
        Command::Ingest { company_id } => {
            let store = open_store().await?;
            let summary = ingest::ingest(&store, &entry, company_id).await?;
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
                anyhow::bail!("entry points failed on every query: {broken:?}");
            }
        }
        Command::Entry(EntryCommand::Resolve { name }) => {
            print(&entry.resolve(&name).await?)?;
        }
        Command::Entry(EntryCommand::Search {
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

fn select_model() -> String {
    std::env::var("DRAGONFLY_MODEL_SELECT").unwrap_or_else(|_| DEFAULT_SELECT_MODEL.into())
}

async fn default_plan(
    store: &Store,
    company: CompanyId,
    name: &str,
    cik: Option<u64>,
) -> Result<()> {
    let planned = plan(name, cik, &ranked(&store.known(company).await?));
    let added = store.save_plan(company, &planned).await?;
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
