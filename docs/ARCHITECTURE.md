# Architecture

Status: draft for discussion, 2026-12-16. Deadline: Friday 2026-12-18, 21:00.

## Goal

Given only a company name, find sources, turn them into traceable claims, and keep a primer current for a portfolio manager (PM). The system makes three decisions on its own:

1. Which sources to trust
2. What to believe when they disagree
3. What the PM needs to know

## Principles

- **The claim ledger is the product.** The primer is a view of it.
- **Models read and argue; code decides.** Scores, thresholds and arithmetic are plain Rust.
- **Nothing is overwritten.** Revisions and decisions are appended.
- **Sources are data.** No company, publisher or question is named in code or prompts.
- **Missing and stale are normal answers**, never silent gaps.

## Data flow

```mermaid
flowchart LR
  N[News and filing feeds] --> F[Filter]
  Q[Open questions] --> G[Evidence gaps]
  F --> I[Investigate and trace origin]
  G --> I
  I --> D[Documents]
  I --> S[Candidate sources]
  S --> T[Trial] --> W[Followed sources]
  W --> D
  D --> X[Extract claims] --> L[(Claim ledger)]
  L --> R[Resolve conflicts] --> L
  L --> A[Write and critique] --> P[Primer and changes]
  P --> B[PM feedback]
  B --> U[Usefulness]
  R --> V[Reliability]
  U --> S
  V --> S
```

Two triggers start an investigation:

- **News:** something happened that may affect an open question.
- **Gaps:** a question has thin, old or one-sided evidence.

The second matters because important evidence, such as a filing footnote, often never trends.

### Entry points

We choose the search infrastructure; the system chooses the sources. These entry points are fixed and identical for every company. Only the company name, and entities found from it, go into the queries.

| Entry point | Used for | Limits | Tested 2026-12-16 |
|---|---|---|---|
| Wikidata | Resolve products, people and subsidiaries to improve every other query | Can be outdated; used for search terms, not evidence | Works |
| EDGAR ticker list and submissions | Resolve the company, list its filings | SEC registrants only | Works |
| EDGAR full-text search | What other companies' filings say about it | SEC filings only | Works |
| GDELT | Broad, worldwide news | Noisy; returns links, not article text | Works |
| Google News RSS | News by query, with publisher | Links are Google redirects; Google blocks automated resolution, so leads keep the Google link | Works |
| Hacker News search | Practitioner discussion and links to niche blogs | Mostly technology | Works |
| Bluesky search | Social media: public posts and the links they share | Noisy; smaller audience than X | Works |
| OpenAI web search | Evidence gaps, niche sources, companies outside EDGAR | Costs money | Not yet, needs the key |

An entry point supplies **leads, not evidence**. A claim is credited to the publisher or filing behind the link, and only those become followed sources. EDGAR is the exception: the company's own filings are followed from the start.

If one entry point fails, the others continue and we get an alert.

**In code** (`src/sources/`): one file per entry point, each with a pure `parse` tested on a saved response in `fixtures/`. Search entry points return `domain::lead::Lead`; Wikidata and EDGAR together resolve a name into `domain::entity::CompanyProfile`. A lead's `site` (the publisher's host) is what maps it to a source; for Google News it comes from the feed, since the link is a redirect. `entry.rs` dispatches with an enum and runs all searches concurrently; a failing entry point yields an error in its `Outcome` and never stops the others. Each API has its own `Pacer`; both EDGAR connectors share one, because the SEC limits per IP. SEC and Wikimedia reject requests without a real contact, so `DRAGONFLY_USER_AGENT="<name> <email>"` is required. Try it with `dragonfly entry resolve|search`.

**Persistence:** `dragonfly company add <name>` resolves the company, stores it and its entities, and saves a fixed query set from `domain::plan` (the company everywhere, subsidiaries, products qualified with the company name, top executives; capped per type). `dragonfly ingest` runs every active query from its cursor (last success minus one hour; 30 days on the first run) and stores the raw responses, one `lead` per canonical URL (`domain::canonical`) and a `lead_sighting` per appearance. A failed run keeps its cursor, so the next run retries the same window. An advisory lock prevents overlapping runs, and runs left open by a crash are closed at the next start. The command exits non-zero when an entry point failed on every query. The database keeps its data: schema changes are new numbered files in `migrations/`, applied with `sqlx migrate run`; applied migrations are never edited.

**Choosing entities:** Wikidata statements with an end time, dissolved subsidiaries and discontinued products are dropped, and the rest carry their sitelink count, a rough popularity signal. Without a model, the plan takes the most widely covered entities per type. `dragonfly company select <id>` asks one model call, given the open questions, which entities matter and which important ones are missing (Wikidata lists generic classes such as "software" as Microsoft products and lacks Copilot and Microsoft 365). The output is strict structured output whose schema only allows the offered entity and question ids; code then drops unknown ids and unsafe phrases, stores proposals as entities with `origin = 'model'`, rewrites the active queries and records the whole exchange as a `decision` linked to its `model_call`. `--dry-run` prints the request without sending it.

**Profile from the annual report:** Wikidata is kept for identity (ids, aliases, tickers, website) and as the fallback outside EDGAR. For SEC registrants, `dragonfly company profile <id>` fetches the latest 10-K, stores its text as a `document`, and code cuts out Item 1 (Business), the executive officers list and Item 1A (Risk factors). One structured-output call lists the segments, products, competitors, partners and executives named there, each with a verbatim quote. Code accepts an entity only if its quote occurs in the stored text and contains its name, so every filing entity can be traced to a passage in a dated report. Entities already known from Wikidata keep their origin and gain the quote.

**Officers, directors and peers from SEC filings:** no model is involved. `company add` (and `company sec <id>`) reads the ownership reports (Forms 3 and 4) filed about the issuer in the last 24 months. They are structured XML with each person's name, officer or director status and current title. That makes them more current than the 10-K or Wikidata, and they also cover companies like Apple whose 10-K defers the officer list to the proxy statement. A person matches an existing entity by surname and compatible first name ("Tim Cook" / "Timothy D. Cook"); once filings name the executives, Wikidata-only executives are treated as former and are not searched. The latest proxy statement's compensation peer group is matched against the SEC ticker list and stored as `peer` entities with their CIK. A peer is a public company of similar size and talent market, not necessarily a product competitor, so peers are context and not search terms. Private competitors (Anthropic, OpenAI) appear in no SEC filing; they come from the open questions or a model's proposal. Every report and statement is stored as a `document`, and each run as a `decision`. `company people <id>` then sends the stored executives and board members to the cheapest model, which groups spellings of the same person (nicknames, surname-first filed forms) and names the form news uses (`search_name`). Code accepts a group only if its members share a surname and the search name ends in one of their words; duplicates are merged into the most widely covered entity, every spelling is kept in `aliases`, and queries search by `search_name`.

**Model server:** every model call goes through the OpenAI Responses API with strict JSON-schema output. `DRAGONFLY_LLM_URL` points it at any server speaking that API instead; in development that is a local Ollama from the dev shell (`ollama serve`, model `qwen3:8b`, set via `DRAGONFLY_MODEL_RESOLVE` / `DRAGONFLY_MODEL_SELECT`). The schema, the checks in code and the `model_call` log are the same either way. An 8B local model groups spellings reliably but knows fewer common names ("Bradford L. Smith" stays formal) and reads long filings slowly.

First run: resolve the company, find its website, products, executives, partners and competitors, and based on the open questions query every entry point with them.

**Deferred:** Apple podcast search. It works without a key and leads to show feeds; start with show notes and published transcripts.

**Ideas for later, not planned:**

| Entry point | Would add | Note |
|---|---|---|
| CourtListener | US lawsuits and filings | Needs an account token |
| GitHub search | Developer activity, public docs | Only for companies where it fits |
| arXiv, OpenAlex | Research on products and technology | Only for companies where it fits |
| Federal Register | US rules and agency notices | Very noisy by name |
| Bing News RSS | Second news index | Overlaps with GDELT and Google News; owned by Microsoft |

## Modules

| Module | Does | Must never |
|---|---|---|
| `domain` | Domain types and decision rules | Do I/O or call models |
| `store` | Postgres queries and migrations | Contain decision logic |
| `sources` | Feed, EDGAR and web adapters; probing | Judge trust |
| `agents` | Model client, prompts, agent tools | Access SQL directly |
| `cli` | Scheduled jobs: `discover`, `ingest`, `update`, `backup`; manual commands: `label`, `eval` | Contain business rules |
| `api` | Read endpoints and feedback | Call models |
| `web` | SolidJS and TypeScript interface; displays scores from `api` | Calculate scores itself |

The backend is **two crates**:

- **`domain`**: a library with the decision rules. It depends on neither the app nor any database, HTTP or async crate.
- **`dragonfly`**: the binary. `store`, `sources`, `agents`, `cli` and `api` are modules inside it.

`dragonfly` depends on `domain`, never the reverse, and Cargo rejects a cycle. This makes the three decisions testable without a network, database or model. `web` is a separate folder.

```rust
enum Adapter {
    Feed(FeedAdapter),
    Edgar(EdgarAdapter),
    Web(WebAdapter),
}

impl Adapter {
    async fn probe(&self, url: &Url) -> Result<Probe> { /* match self */ }
    async fn fetch(&self, source: &Source, since: DateTime<Utc>) -> Result<Vec<RawDocument>> { /* match self */ }
}
```

The set of formats is small and known at compile time, so an enum is enough: no trait objects, no `async_trait`. A new format is a new variant. A new source is a new row.

## Database

**Postgres**, through `sqlx`. Claims, sources and questions are relational, full-text search is built in, and dump and restore are well understood. Add `pgvector` only if full-text search demonstrably misses relevant claims.

| Table | Holds |
|---|---|
| `company`, `entity` | Company, products, people, competitors, partners |
| `question` | Generated or user-added questions, with their origin |
| `source` | URL, kind, state, expected rhythm, how it was discovered |
| `story` | One event, grouping the documents that cover it |
| `document` | Raw text, content hash, story, published and fetched times |
| `topic`, `metric` | Growing labels: name, definition, aliases, state, merged into |
| `claim` | Type, subject, statement, metric, value, unit, basis, period, quote, origin |
| `claim_relation` | Pairs of claims that support or contradict each other, and how that was detected |
| `claim_question` | Whether a claim supports or opposes an answer |
| `decision` | Inputs, outcome, reason and rule version |
| `source_event` | Every event that changes a source's scores |
| `primer_version` | Primer content and the claims it cites |
| `feedback` | PM reactions |
| `job_run` | Status, cost, duration, errors |
| `model_call` | Every model request and raw response, with token counts, also when it failed |
| `search_query` | One phrase for one entry point, the entity it came from, and its cursor |
| `entry_run` | Each run of a query: since, status, leads found and new, error |
| `raw_page` | Every entry point response as received |
| `lead` | One row per canonical URL, as first seen |
| `lead_sighting` | Every time an entry point returned a lead, with rank, `via` and engagement |

**History:** each claim records the period it describes, when it was published and when we recorded it. A revision is a new row with `supersedes_id`. This can answer "what did we believe last Tuesday?"

**Origin:** claims that repeat the same original report share an `origin_id`, so ten articles about one leak count once.

**Restore proof:** `restore-test` dumps the database, restores it into an empty one, then compares row counts and table hashes.

## Code, model calls and agents

Use the simplest level that works:

| Level | Use when | Steps |
|---|---|---|
| **Code** | The rule can be written down | Exact duplicates, comparing numbers, scores, conflict rules, source states, citation checks |
| **Single model call** | It needs language understanding, but the input is known | Relevance filter, same-story check, claim extraction, comparing statements, critique |
| **Agent** | It must decide what to look up next | Scout, Analyst |

So there are only two agents:

| Agent | Job | Tools |
|---|---|---|
| Scout | Find leads, origins and candidate sources | `web_search`, `probe_source`, `list_gaps` |
| Analyst | Answer one question, for and against | `search_claims`, `get_metric`, `get_conflicts`, `get_source` |

### Have we seen this story?

1. **Code:** same canonical URL or content hash? Skip it.
2. **Code:** compare title, entities and date with recent stories using Postgres text similarity. Clearly different means a new story.
3. **Single model call**, only for unclear cases: same story, update or different?

A match is attached to the existing story, but its claims are still extracted, since a second article may add a fact or contradict the first.

| The new article | Result |
|---|---|
| Repeats the same origin | Link the source; confidence unchanged |
| Confirms it from a different origin | Link the source; confidence up |
| Adds or contradicts a fact | Store the new claim; resolve any conflict |

### Labels that grow

Topics and metrics are rows, not a fixed list in code. The model is not retrained; each call receives the current labels:

1. **Code** finds the 20 existing labels most similar to the text.
2. **The model** returns the IDs that fit, or proposes a new label with a one-line definition. The output schema allows only those IDs or a proposal.
3. **Code** compares a proposal with existing names and aliases. A near match becomes an alias; otherwise it is saved as `proposed`.
4. A proposed label becomes `active` once a second document from a different origin uses it. Labels added by a user are active immediately.

When a label becomes active, recent documents that match it by text search are classified again, so its history does not start empty. Duplicate labels are merged by pointing one to the other, never deleted.

Facts use the same find-then-decide pattern, but are **not labels**: the metric is the label, and each fact is a claim filed under it.

Proposed names come from untrusted text and reach later prompts, so code limits their length and characters, and prompts present them as data.

### Do two claims contradict each other?

Detection and resolution are separate. Detection asks "do these disagree?"; resolution asks "what do we believe?". Resolution is always code.

**Numbers: code.** Extraction gives every figure a subject, metric, unit, basis (such as GAAP or constant currency) and period. Code compares the new figure with stored ones:

| Comparison | Result |
|---|---|
| Different metric, basis or period | Not comparable |
| Same, and equal within the stated rounding ("about 40%" and 39.6%) | Agree |
| Same, but different values | Contradict |
| Basis or period unknown | Unclear: never treated as a contradiction |

**Statements: code narrows, a model call compares.** Code selects at most 10 stored claims about the same subject and question from an overlapping time. One model call labels each pair `supports`, `contradicts`, `different_scope` or `unrelated`, with a reason. The model sees no source names or trust scores, so reputation cannot influence the label.

**Known weak point:** the same metric under two names is never compared, so the conflict is missed silently. Extraction therefore picks from the known metrics or proposes a new one, and proposed names are checked against existing aliases. The gold set includes such pairs.

### What do we believe?

| Claim type | Rule |
|---|---|
| Reported figure | The filing wins. Only a restatement, newer filing, regulator or court can replace it |
| Company's view of itself | No automatic winner; independent evidence can outweigh it |
| Missing from the filing | Not a conflict; stored with its own confidence |
| Event after the filing date | The newer source, if reliable enough; the filing stays correct for its own date |
| Anything else | Higher reliability wins if the gap is large enough, otherwise unresolved |

When a source disagrees with a filing on a reported figure, re-check our extraction of both first. If the disagreement is real, the filing wins and the other source gets a contradiction.

### How agents read the database

Agents do not write queries. They call a named Rust function, which runs a fixed, parameterized query and returns a typed result:

```text
Analyst:  get_metric("cloud revenue growth", "2026-Q3")
Rust:     validates the arguments, runs a fixed query, checks freshness
Returns:  { "status": "stale", "data": [...], "note": "newer quarter expected" }
```

This limits what an agent can reach, makes each call testable and loggable, and forces it to notice missing or old data. Ordinary Rust code uses `store` directly and does not need these tools.

### Tool contract

Every tool result uses the same envelope:

```json
{
  "status": "ok | partial | stale | missing | error",
  "data": [],
  "as_of": "timestamp of the newest evidence",
  "truncated": false,
  "note": "what is missing and what to try next"
}
```

- `search_claims` returns at most 20 claims, always with quotes and IDs, and includes opposing evidence when it exists.
- `get_metric` returns an exact value or `missing`, never the nearest match.
- `stale` depends on the type of claim: a quarterly figure ages differently from a job posting.
- Every sentence containing a fact must cite claim IDs. Code rejects unknown IDs and numbers that do not match the cited claim.

### Injected instructions

Documents are untrusted. Extraction is a single model call with no tools, and it can only return the claim schema. Code then checks that each quote exists in the document. An injected instruction can at worst produce a bad claim, which still faces the trust rules. The Scout also reads search results, so its tools can only propose sources, not promote them.

## Staying current

| Job | Proposed schedule | Work |
|---|---|---|
| `ingest` | Every 4 hours | Poll feeds and followed sources, extract new documents |
| `update` | After `ingest` | Resolve conflicts, refresh only affected questions |
| `discover` | Daily | Fill gaps, test candidates, replace failed sources |
| `backup` | Daily | Dump the database |

- **Safe to rerun:** content hashes skip known documents, and a database lock prevents overlapping runs.
- **Source health:** compare each source with its own rhythm. Broken or unusually quiet sources trigger a search for a replacement covering the same topics.
- **Alerts:** failed steps notify us. An external heartbeat also detects runs that never started.
- **Cost:** each run has a hard spending cap and records its actual cost.

The plumbing is simple. The hard part is deciding whether a new claim **changes an answer**:

| Change | Result |
|---|---|
| Alters an answer or its confidence | Update the primer and lead with it |
| Adds meaningful evidence, same answer | Update the evidence, list it under changes |
| Repeats what we know | Store it, stay quiet |

## Critique loop

"It was right" and "the PM liked it" are different signals. If dislikes lowered trust, the system would learn to hide accurate bad news. So each source has separate scores:

| Score | Question | Changed by | Controls |
|---|---|---|---|
| **Reliability** | Is it right? | Later evidence | What we believe |
| **Usefulness** | Does it help this PM? | PM feedback | Ranking and attention |
| **Health** | Does it still work? | Fetch results | Polling and replacement |

### Reliability

Tracked per source **and claim type**: a company filing is strong on revenue but self-interested about product adoption.

Start with a prior based on the type of source, then count confirmations and contradictions:

```text
reliability = (prior_right + confirmed) / (prior_right + prior_wrong + confirmed + contradicted)
```

Starting values live in a config file, so we can experiment and compare them on the gold set:

| Source type | Right / wrong | Score |
|---|---|---|
| Established newspaper | 8 / 2 | 0.80 |
| Specialist newsletter | 3 / 2 | 0.60 |
| Unknown blog | 2 / 2 | 0.50 |
| Anonymous post | 1 / 3 | 0.25 |

Higher counts take more evidence to move. Filings need no score for reported figures, where a fixed rule applies.

Example: an unknown blog starts at 2 right, 2 wrong = 0.50. Three confirmations make it 5/7 = 0.71. One contradiction then makes it 5/8 = 0.63. One event never decides everything, and the arithmetic can be explained by hand.

Rules:

- Only evidence from a **different origin** can confirm a claim.
- A figure that was right when published and later revised is not an error.
- Forecasts are scored only once their outcome is known.
- **Find the fault first.** If we misread the document, our extraction was wrong, not the source.

### PM feedback

| Reaction | Effect |
|---|---|
| Useful | Usefulness up |
| Already knew this | Novelty down for similar items |
| Not relevant | Usefulness down for that topic |
| This is wrong | Open a check; reliability changes only if the check confirms it |

Strong evidence **against** the current answer is always shown, whatever its usefulness score.

### Source states

```text
candidate -> trial -> followed -> demoted -> retired
                         ^            |
                         +------------+
```

- **Promote** after at least two useful, original claims from separate documents, with reliability above the threshold.
- **Demote** for low reliability, mostly repeated content or poor health. Low usefulness alone only reduces polling.
- Demoted sources can recover. Every transition records its reason.

For the first run, past articles from each candidate provide its initial track record.

### Improving the agents

Log tool calls, rejected citations, critic objections and cost. A proposed prompt or threshold change is adopted only if it improves the development gold set without lowering another key score. Build this last.

## Scoring the decisions

Labeling starts with the first real contradiction and continues as the system runs:

1. Detection finds a possible contradiction and queues it.
2. `label` shows us both claims, quotes, sources and dates, but **not the system's verdict**.
3. We record our answer and reason, and commit it.
4. Only then is the system's verdict revealed and scored.

Detected conflicts alone would hide the ones the system missed, so we also add:

- contradictions we find ourselves while reading the documents
- pairs that look contradictory but are not
- source trust and "would the PM care?" cases, sampled from all stories, including those filtered out

Every third case is held out until the end. Some cases come from a second, very different company.

| Decision | Measure |
|---|---|
| Trust | Agreement with our source ratings; share of expected sources found |
| Disagreement | Correct verdicts, including "unresolved" and "not comparable" |
| What to show | Important items missed; unimportant items shown |

Every miss is kept for the report.

## Interface

1. **First screen:** the big questions, current answer, confidence, best evidence each way, and what would change the answer.
2. **Return visit:** what changed since last time, and why it matters.
3. **Trail:** any number to its quote, source, and the decision to believe it.

## Build order

1. Schema, `domain` types, EDGAR and feed adapters
2. One path end to end: story, origin, claim, stored source, next poll
3. Cloud schedule, alerts and backup
4. Contradiction detection, blind labeling, then resolution and reliability scored against those labels
5. Analyst, critique and interface
6. PM feedback, second company, injection and restore tests

**Out of scope for now:** Reddit, X, podcasts, runtime plugins, vector search.

## Open decisions

| Decision | Proposal |
|---|---|
| Database host | Managed Postgres on a free tier |
| Job runner | GitHub Actions running the Rust binary |
| Models | Small model for filtering and extraction, strong model for the Analyst and critique; choose by gold set score and cost |
| Promotion threshold | Start at 0.6, tune on the development set |
| Source priors | Initial values set; tune on the development set |
