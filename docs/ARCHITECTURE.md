# Architecture

Status: draft for discussion, 2026-12-16. Deadline: Friday 2026-12-18, 21:00.

This draft mixes implemented features and proposals. See the [Rust audit](RUST_AUDIT.md) for operational limits and open decisions.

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

We choose the search infrastructure; the system chooses the sources. These entry points are fixed and identical for every company, except the feeds of the sources a company follows. Only the company name, and entities found from it, go into the queries.

| Entry point | Used for | Limits | Tested 2026-12-16 |
|---|---|---|---|
| Wikidata | Resolve products, people and subsidiaries to improve every other query | Can be outdated; used for search terms, not evidence | Works |
| EDGAR ticker list and submissions | Resolve the company, list its filings, and always its current reports (see "Primary filings") | SEC registrants only | Works |
| EDGAR full-text search | What other companies' filings say about it | SEC filings only | Works |
| GDELT | Broad, worldwide English news with titles and the names each article mentions | Read from the GKG files published every 15 minutes, not the rate-limited API: about 6 MB per file, eight at once, at most one day back, ranked by mentions and capped at 400 per run | Works |
| Google News RSS | News by query, with publisher | Links are Google redirects; resolving them needs an undocumented Google API, so leads keep the Google link and are resolved only when followed (see "Resolving Google News") | Works |
| Hacker News search | Practitioner discussion and links to niche blogs | Mostly technology | Works |
| Bluesky search | Social media: public posts and the links they share | Noisy; smaller audience than X | Works |
| OpenAI web search | Evidence gaps, niche sources, companies outside EDGAR | Costs money | Not yet, needs the key |
| Followed sources' feeds | Sources the system chose to follow (see "Source states"): items that name the company | RSS or Atom only; matches the company's names and tickers, not its product names | Works: 24 feeds, 2026-12-18 |

An entry point supplies **leads, not evidence**. A claim is credited to the publisher or filing behind the link, and only those become followed sources. EDGAR is the exception: the company's own filings are followed from the start. The feeds are the one entry point the system adds to by itself.

If one entry point fails, the others continue and we get an alert.

**In code** (`src/sources/`): one file per entry point, each with a pure `parse` tested on a saved response in `fixtures/`. Search entry points return `domain::lead::Lead`; Wikidata and EDGAR together resolve a name into `domain::entity::CompanyProfile`. A lead's `site` (the publisher's host) is what maps it to a source; for Google News it comes from the feed, since the link is a redirect. `entry.rs` dispatches with an enum and runs all searches concurrently; a failing entry point yields an error in its `Outcome` and never stops the others. Each API has its own `Pacer`; both EDGAR connectors share one, because the SEC limits per IP. GDELT is read from its 15-minute Global Knowledge Graph files (`<timestamp>.gkg.csv.zip`, URLs built from the time, so the master list is not needed): an article matches when every query term occurs in one of the organisations, people or names it mentions, or in its title; a missing file is skipped, and only matching rows are kept as raw pages, without the large GCAM column. Each company query downloads the files again, about 100 MB per 4-hour run; with many companies, one pass per file matching all queries would be cheaper. SEC and Wikimedia reject requests without a real contact, so `DRAGONFLY_USER_AGENT="<name> <email>"` is required. A Google News response holds about 100 items whatever the range, so a full one is split by date, over at most the last 7 days; a single day that is still full is logged and stays incomplete. Ranges up to 48 hours use `when:<n>h`, because `after:` and `before:` count days from midnight Pacific time. Try it with `dragonfly debug resolve|search`.

**Command line:** a company is named by name, ticker or id (`msft`, `Microsoft`, `1`; part of the name works when it is unambiguous).

| Command | Does |
|---|---|
| `dragonfly add <name> [-q <question>]...` | Whole setup: resolve, then SEC officers and peers alongside the 10-K profile, then people (last, so the executives the 10-K names are merged too), default plan, then the model's selection if there are questions. A failed model step is reported and can be rerun alone |
| `dragonfly ask <company> <question>` | Add an open question and choose the queries again |
| `dragonfly run [<company>]` | The scheduled job: ingest, screen, group, resolve, fetch, read documents into claims, group them into facts, compare figures, propose and split questions, link claims, answer the questions whose evidence changed, and pick the opening figures. A failing step is reported, the others still run, and the exit code is non-zero |
| `dragonfly step answer <company> [--list]` | Bring the answers up to date as `run` does: review those behind on new facts, rewrite those found outdated |
| `dragonfly step tiers <company> [--again]` | Decide what kind of source each new site is: rules, then a model |
| `dragonfly list` | Companies, open questions, pipeline counts, and when each setup step last ran with which model |
| `dragonfly step <step> <company>` | One step alone for development: `sec`, `people`, `profile`, `plan`, `select`, `ingest`, `screen`, `group`, `resolve`, `fetch`, `extract`, `questions`, `facts`, `figures`, `split`, `link`, `headline`, `overview`, `analyze`; some model steps take `--dry-run` |
| `dragonfly debug resolve\|search\|passages` | Query entry points by hand, or show what a model would read of each document; stores nothing |
| `dragonfly debug group-sample <company>` | Group a sample of look-alike claims into facts (see "Grouping claims into facts") |
| `dragonfly debug compare-extract <company>` | Read the top stories' documents with several models and write an HTML comparison (see "Reading documents") |


**What a search leaves out:** Bluesky (by time, since its cursor needs an account) and Hacker News are paged up to 500 results and EDGAR full-text search up to 300; Google News returns 100 per search, so a full one is split by day over the last week; GDELT reaches back one day and keeps the 400 articles that name the company most. Whatever is still missed is stored in `entry_run.missed` and printed by `run`.

**Persistence:** `dragonfly add <name>` resolves the company, stores it and its entities, and saves a fixed query set from `domain::plan` (the company everywhere, subsidiaries, products qualified with the company name, top executives; capped per type). `dragonfly run` (or `dragonfly step ingest`) runs every active query from its cursor (last success minus one hour; 30 days on the first run) and stores the raw responses, one `lead` per canonical URL (`domain::canonical`) and a `lead_sighting` per appearance. A failed run keeps its cursor, so the next run retries the same window. An advisory lock prevents overlapping runs, and runs left open by a crash are closed at the next start. The command exits non-zero when an entry point failed on every query. The database keeps its data: schema changes are new numbered files in `migrations/`, applied with `sqlx migrate run`; applied migrations are never edited.

**Choosing entities:** Wikidata statements with an end time, dissolved subsidiaries and discontinued products are dropped, and the rest carry their sitelink count, a rough popularity signal. Without a model, the plan takes the most widely covered entities per type. `dragonfly step select <company>` asks one model call, given the open questions, which entities matter and which important ones are missing (Wikidata lists generic classes such as "software" as Microsoft products and lacks Copilot and Microsoft 365). The output is strict structured output whose schema only allows the offered entity and question ids; code then drops unknown ids and unsafe phrases (a phrase must name its entity: a word of its name other than a legal ending such as "Inc.", its initials in capitals such as AMD or TSMC, or one of its aliases in full; the model may give the name news uses, such as Google for Alphabet Inc., which is then kept as an alias), stores proposals as entities with `origin = 'model'`, rewrites the active queries and records the whole exchange as a `decision` linked to its `model_call`. `--dry-run` prints the request without sending it.

**Profile from the annual report:** Wikidata is kept for identity (ids, aliases, tickers, website) and as the fallback outside EDGAR. For SEC registrants, `dragonfly step profile <company>` fetches the latest 10-K, stores its text as a `document`, and code cuts out Item 1 (Business), the executive officers list and Item 1A (Risk factors). One structured-output call lists the segments, products, competitors, partners and executives named there, each with a verbatim quote. Code accepts an entity only if its quote occurs in the stored text and contains its name, so every filing entity can be traced to a passage in a dated report. The 10-K is the primary source and Wikidata only supplements it: an entity already known from Wikidata keeps its origin but takes the filing's quote, source and detail, and wherever entities are ranked, those a filing names come first. The same call returns notes, verbatim passages under a short subject: how the company makes money, whom each business competes with (the report often names only categories, which must not become search terms), and up to 15 risk factors. Notes are checked for their quote alone and stored in `business_note`; each newer report replaces them.

**Officers, directors and peers from SEC filings:** no model is involved. `add` (and `step sec <company>`) reads the ownership reports (Forms 3 and 4) filed about the issuer in the last 24 months. They are structured XML with each person's name, officer or director status and current title. That makes them more current than the 10-K or Wikidata, and they also cover companies like Apple whose 10-K defers the officer list to the proxy statement. A person matches an existing entity by surname and compatible first name ("Tim Cook" / "Timothy D. Cook"); once filings name the executives, Wikidata-only executives are treated as former and are not searched. The latest proxy statement's compensation peer group is matched against the SEC ticker list and stored as `peer` entities with their CIK. A peer is a public company of similar size and talent market, not necessarily a product competitor, so peers are context and not search terms. Private competitors (Anthropic, OpenAI) appear in no SEC filing; they come from the open questions or a model's proposal. Every report and statement is stored as a `document`, and each run as a `decision`. `step people <company>` then sends the stored executives and board members to the cheapest model, which groups spellings of the same person (nicknames, surname-first filed forms) and names the form news uses (`search_name`). Code accepts a group only if its members share a surname and the search name ends in one of their words; duplicates are merged into the most widely covered entity, every spelling is kept in `aliases`, and queries search by `search_name`.

**Model server:** every model call goes through the OpenAI Responses API with strict JSON-schema output. `DRAGONFLY_LLM_URL` points it at any server speaking that API instead; in development that is a local Ollama from the dev shell (`ollama serve`, model `qwen3:8b`, set via `DRAGONFLY_MODEL_RESOLVE` / `DRAGONFLY_MODEL_SELECT` / `DRAGONFLY_MODEL_SCREEN` / `DRAGONFLY_MODEL_EXTRACT` / `DRAGONFLY_MODEL_QUESTIONS`). The schema, the checks in code and the `model_call` log are the same either way. Rate limits and server errors are retried up to three times, waiting as long as the server asks (at most a minute). An 8B local model groups spellings reliably but knows fewer common names ("Bradford L. Smith" stays formal) and reads long filings slowly.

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

## Following leads

Following a lead means deciding it is worth reading, finding a copy we can fetch, and storing its text as a `document`; its site becomes a `source`. Claim extraction starts from the document.

The leads are uneven. On 2026-12-16, of 1,987 leads for Microsoft, 1,092 came from Google News (headline, publisher and date only, behind a redirect), 251 from EDGAR full-text search (about a third structured notes and fund holdings), 324 from Bluesky (often bots) and 295 from Hacker News. So the cheap steps come first, and each one shrinks the set the next one pays for:

| # | Step | Who | Result |
|---|---|---|---|
| 1 | Rule screen | Code | Follow the company's own filings; skip noise forms and leads with nothing to judge |
| 2 | Relevance screen | Cheapest model, batches of leads, title and snippet only | Which open questions a lead is worth reading for, and whether it is general news; code turns that into follow or skip |
| 3 | Group by headline | Code: title similarity and a date window | Provisional stories; pick 1 or 2 leads to fetch per story, preferring a direct link, an earlier date and a better source |
| 4 | Resolve | Code | A fetchable URL for Google News leads that are relevant and have no direct copy in their story |
| 5 | Fetch and extract | Code: `Web` adapter, readability extraction, a pacer per host | `document` and a `fetch_attempt`; paywalled or unresolvable leads stay headline-only |
| 6 | Pick passages | Code | The passages naming the company or its entities, so models never read whole articles |
| 7 | Confirm stories | Code, then a cheap model for unclear pairs | Final `story` per document (see "Have we seen this story?") |
| 8 | Read the document | Mid-tier model, one call per document | Claims, figures, topics, when it was said and who is quoted |

Each step is a separate, rerunnable job that takes what the previous one left unprocessed, and every decision is a new row. A headline-only lead counts toward how far a story spread, never as evidence.

### Relevance screen

`dragonfly step screen <company>` takes the newest leads the company's queries found that have no current screen (`--limit`, default 500): never screened, screened under an older rule version, or screened before the newest open question was added. Adding a question with `dragonfly ask` therefore rescreens past leads for it, so a lead skipped before is not lost.

**Rules first** (`domain::screen::rule`): the company's own reports (10-K, 10-Q, 8-K, proxy statement, and foreign equivalents) are followed; its insider trade forms (3, 4, 5) are skipped for reading, since code reads them; other filings under its CIK, such as shareholder proposals (PX14A6G), go to the model like any lead; forms that only mention it (424B2, 497K, NPORT-P, 13F, other issuers' Forms 3/4/5 and similar) are skipped; leads with neither title nor text are skipped. Everything else goes to the model. Leads with the same words in title and text (bot reposts, one headline under two URLs) are sent once and share the label.

**The model labels, it does not decide.** One call per batch (`--batch`, default 25) receives the company, up to 60 related entities, the open questions and, per lead, site, date, title and up to 300 characters of text. Strict structured output allows only the offered lead and question ids and returns per lead:

| Label | Values |
|---|---|
| `subject` | `company` (itself, its products, subsidiaries or people), `market` (a competitor, partner, customer or industry development that bears on it), `other` (a namesake or passing mention), `unrelated` |
| `kind` | news, analysis, opinion, press release, filing, discussion, listing (quote pages, job ads, product pages, tutorials), other |
| `question_ids` | The open questions the article is worth reading for: probably about what the question asks, not a shared keyword or a factor several steps removed |
| `general` | Worth reading regardless of the questions: could change an investor's view (results, guidance, large deals, customers, prices, leadership, major lawsuits or regulation, outages with lasting effect) |

**Code decides** (`domain::screen::decide`): skip `other`, `unrelated` and listings; follow when the lead is worth reading for a question or as general news.

**A headline gives a verdict, the article gives the score.** Two earlier versions asked for scores from headlines. The first rated generic materiality: of 270 leads rated "major", 241 bore on no question (outages, exploits), and ranked above on-question news they filled the reading budget. The second rated relevance per question in percent: luna used only the example values (0, 25, 50, 75, 100), so a threshold could only separate those steps, and from a bare headline it chained "data-center permitting law" to "Azure growth" to Q2 at 50%. Read in full, neither model linked that article to any question. So the screen only decides what to read, and the relevance scores come from reading (see "Reading documents").

**Lanes and coverage** (`domain::relevance`). A story counts in the lane of the question most of its leads were followed for; otherwise, if a lead was followed as general news, in the general lane, but only once at least 2 sites carry it: a one-off report is never read on general grounds, and the more sites carry a story, the higher it ranks. The company's own reports rank in the general lane as if 8 sites carried them. A source the company follows counts as two sites, so a report only it carries is still read.

Every verdict is a `lead_screen` row with method, verdict, reason, labels, `model_call_id` and rule version. Leads an answer leaves out, or whose batch fails, stay unscreened and are offered again. A credit, key or access error stops the run after the first failed call instead of logging hundreds. Default model `gpt-6-luna`, set with `DRAGONFLY_MODEL_SCREEN`; with the local `qwen3:8b` a batch of 10 takes about a minute and the labels are generous (bot posts about a Windows exploit rated major), so thresholds are tuned on the gold set, not on the local model.

### Primary filings

News says what others think of the company's figures; its filings state them. The first analyst run found none behind Q2's case: the latest 10-Q was older than the 30-day first look-back, and the 10-K and proxy statement stored at company setup had never been read (extraction only took documents that came through a lead, and treated other kinds as articles).

So every run of the EDGAR submissions query returns, whatever its look-back, the company's current reports (`edgar::primary_reports`): the newest 10-K, the 10-Qs filed since (at most 3), the newest proxy statement (DEF 14A), and the earnings 8-Ks (item 2.02) of the last 400 days (at most 4), each with its press-release exhibits. The 8-K itself is a cover page; the figures are in the exhibit, found in the filing folder's `index.json` by file name (`ex99_1.htm` becomes form EX-99.1). They are leads like any other, so they are followed by rule (own reports and their EX-99 exhibits), grouped, fetched and read. Returning them again on later runs only adds sightings. Documents stored without a lead (the 10-K and proxy statement from setup) are read as the company's own filings and ranked like its reports.

A 10-K's risk factors, MD&A and financial statements with their notes run to about 236,000 characters, so a reading keeps up to one claim per 2,500 characters read: 25 for an article, about 94 for that 10-K, at most 100 (`claims::max_claims`); the model is told the cap.

**Cut-off filings.** With inline XBRL a 10-Q is about 5 MB of HTML, and fetching stopped at 3 MB, so the first 10-Q fetched ended inside its balance sheet, before the MD&A. Bodies from sec.gov may now be 40 MB. Every complete 10-K and 10-Q ends with its signature page; the fetch step fetches the company's 10-Ks and 10-Qs without one again and extends their text. That is the one change made to a stored document, and only when the new text begins with the old (but for its last 500 characters, where the cut fell), so every quote checked against the old text still holds.

**One filing, one reading.** The 10-K stored at setup (`www.sec.gov`) and fetched as a lead (`sec.gov`) are two documents; only the first with a given accession number and form is read. Unread documents are taken newest first on ties, so the latest 10-Q and earnings release come before older ones.

**Result for Microsoft:** the 10-Q (129,639 characters read, 23 claims), the 10-K (30), the proxy statement (16) and four earnings releases (9 to 12 each) are read; the claims now hold the company's own backlog ($677 billion, up 73%), Azure growth (48%), Microsoft Cloud gross margin (66%), OpenAI investment gains and the 10-Q's warning that benefits from strategic AI relationships may not materialise.

### Grouping by headline

`dragonfly step group <company>` puts every lead whose current verdict is follow, and that is in none of the company's stories, into a provisional `story`. It needs no model and no fetch (`domain::story`):

- A headline becomes a set of content words: lowercased, a trailing " - Publisher" or " | Publisher" of at most four words removed, common English, German, French and Spanish stopwords dropped, a plural "s" stripped. Leads without a title use the first 200 characters of their text.
- Two headlines match when the Dice coefficient of their word sets is at least 0.6 and they were published within three days of each other. Headlines of fewer than four content words match only when their words are identical.
- Leads are placed oldest first, each into the story with its most similar close-in-time member, or into a new story. A story's first lead is its earliest report and gives the story its title. Stored stories that started within the window take part, so later runs extend them.

This is deliberately strict: it catches syndication, reposts and one headline under two URLs, not two differently worded reports of one event. Those are merged later from the article text (step 7). Each assignment is a `lead_story` row with method, similarity and rule version; a later merge or split adds rows. On the first 36 followed Microsoft leads it produced 27 stories: eight copies of one bot post and two copies of one heise headline became one story each, and 5 stories exist only as Google News links, which are the ones to resolve.

### Fetching

`dragonfly step fetch <company>` (also part of `run`, 100 stories per run) takes the stories without a document, ranks them and tries their best leads in turn until one yields readable text (`domain::fetch`):

- **Ranking:** each story counts in one lane (an open question, or general news; see "Relevance screen"), and stories not worth reading are left out. The budget is shared out across lanes in turn, so no question crowds out the others; within a lane, the story carried by more sites comes first, newest on ties. The budget counts stories, because each document later costs a model call. Resolving Google News links uses the same ranking.
- **Picking:** an article or filing before a post, the earliest report before later copies; at most two leads per story and run. Google News redirects are left for resolving. A URL is tried once; another lead of the same story can still be tried.
- **Access:** a Bluesky post or Hacker News thread without a link out is its own content, stored from the entry point's text without a request. Filings are fetched from EDGAR and kept whole; articles go through Mozilla's Readability algorithm (`dom_smoothie`).
- **Encoding:** a body is decoded by the charset in its `Content-Type`, else as UTF-8 if valid, else by the charset the page declares, else as Windows-1252, which is what older EDGAR filings without a declaration usually are (the SEC sends `text/html` without a charset). Two shareholder proposals (PX14A6G) read "Microsoft?s" and "pp. 7577": the filer's own HTML on sec.gov already contains these characters, so nothing in decoding can restore them, and quotes the model writes with proper apostrophes fail the quote check there.
- **Politeness:** robots.txt is read once per host and honoured for the token `dragonfly` (RFC 9309: missing allows everything, unreadable allows nothing); one request per host every two seconds, eight hosts at a time. Publishers see the neutral user agent `dragonfly/0.1` (`DRAGONFLY_WEB_USER_AGENT`); the contact in `DRAGONFLY_USER_AGENT` goes only to sec.gov.
- **Fetch the original URL:** the canonical URL (`www.` and `amp.` removed) identifies the lead and its document; the request goes to the URL as the entry point returned it.

Every try is a `fetch_attempt` with the response kept as received (capped at 3 MB) and an outcome code assigned before any text is used: `ok`, `paywall` (short text with paywall wording), `blocked` (401, 403, 429, 451, LinkedIn's 999, or a bot check), `gone` (404, 410), `not_article` (not HTML, or under 500 characters of readable text), `robots`, `error`. The first fetch of a site creates its `source`. A site that keeps refusing us is demoted (see "Source states"): its leads wait, and come after every other copy of a story. A good result becomes a `document` of kind `article`, `filing` or `post`.

**First run, 2026-12-16, Microsoft:** of 863 stories, 545 exist only on Google News. Of the other 318, 271 (85%) got a document: 200 articles, 33 filings, 38 posts, on average 8,700 characters, and only 3 of 233 articles and filings never name the company or one of its products. Of 289 web requests, 69% returned an article; the rest were refused by robots.txt (11%: The Register, Reuters, WSJ, X), blocked (10%: 403s, 451 from US local papers that exclude EU visitors, YouTube's bot check), too short to be an article (5%: status pages, link shorteners), paywalled (3%: Bloomberg, Substack, Tom's Hardware) or failed (1%).

### Passages

What a model reads of a document is chosen in code by document type (`domain::passages`), because a name is the right signal only where the company is a third party:

| Document | Read | Why |
|---|---|---|
| Article | Whole, up to 30,000 characters; past that the lede and every paragraph naming the company or an entity, with one paragraph on each side | Median 4,800 characters; cutting saves a third and loses "the company" and background |
| Post | Whole | About 250 characters, informal ("microsoft") |
| Another company's filing | Paragraphs naming the company or its entities, without the filer's own names | The company is named explicitly; the filer naming itself says nothing about it |
| The company's own filing | Sections: 10-K items 1A, 7 and 8, 10-Q items 1, 1A and 2 (the notes hold what the MD&A leaves out, such as revenue from a related party), 8-K and 6-K every item but 9.01; otherwise whole, or named paragraphs past the cap | It says "we" and "the Company", not its name |
| Forms 3, 4, 5 | Nothing; read by code | Structured insider trades |

EDGAR also lists under a company what others wrote about it, such as a shareholder's proposal (PX14A6G), and names the company as filer. These forms (`passages::OTHERS_FORMS`) are never the company's own report.

Names are the company's name, aliases and tickers, and the names, aliases and search names of its products, subsidiaries, segments, people, competitors and partners; written as stored or in capitals, never inside a longer word, and only if they contain a capital (Wikidata's generic classes such as "software" are not names). An article or another company's filing that names none of them is off topic and is not read. Item headings need a title on the line, so repeated page headers do not cut sections, and the longest run per item wins over the table of contents.

On the 271 Microsoft documents (`dragonfly debug passages msft`): 190 articles whole, 5 long ones cut to 28%, 5 naming nothing (GitHub repositories, a script); 38 posts whole; 29 ownership forms left to code; the 8-K reduced to its voting results; and a 426,000-character 424B4, Anthropic's IPO prospectus, reduced to the 6,500 characters around its 16 mentions of Microsoft. That prospectus is also first-hand evidence on a competitor named in the open questions; reading competitors' filings as sources of their own is not covered yet.

### Reading documents

One model call per document reads its passages and returns claims (`agents::extract_claims`); code decides what is kept (`domain::claims`). For each claim the model gives a self-contained statement, the shortest verbatim quote, a type (result, guidance, event, plan, assessment, opinion, rumor), the subject (the company, an offered entity, or another named one), who makes the claim, an optional figure (metric, unit, value and scale as written, period, basis), the date it was said if the document tells (`stated_on`; articles repeat old guidance), and topics. A claim holds one figure; an earlier value of it is named in the statement, not claimed apart. The schema allows only the offered entity, topic, metric and question ids.

A claim is kept only if its statement and attribution are present, its quote occurs in the text the model read (ignoring case, whitespace, typographic quotes and invisible characters, since extracted pages lose spaces between elements ("provider).Update") and carry zero-width joiners; never across a `[…]` cut; at least 15 characters, or 5 for a figure in a table cell), the figure's value is one of the numbers in the quote (read both ways where "1.234" or "65,6" is ambiguous) and the scale is written next to it ("bn", "Mrd", "million"…) or, for a table cell, in the last caption before it ("(In millions)"). Under a growth or change metric a decline is negative: "fell 11%" is stored as -11 whichever sign the model gave. Rejected claims are stored with the reason, so models and prompts can be compared; only rows without a rejection count. Numbers written only in words get no figure. A new metric needs a reusable name of at most 12 words; otherwise the claim is kept without its figure.

**The article's score.** The same call rates the article itself from 0 to 100 for every open question and in general, each with a one-sentence reason naming what in the text earns it: how much of the article is about what the question asks, and how strong and new its evidence is (the company's own figures, filings and named sources over commentary). The prompt asks for the whole range, since given example values a model only uses those. Scores are stored per reading (`extraction.general_relevance`, `extraction_question`) and are what later stages rank by; comparing them with the headline verdicts measures the screen.

Six documents are read at once, and each call is offered the topics and metrics stored when it starts, so a topic proposed early is offered to later documents; two documents read at the same moment can still coin the same label twice, which matching on save and promotion by distinct sources absorb. Reading one at a time took 70 minutes for 266 documents (about 22 seconds a call, mostly the 2,200 tokens luna writes), too slow to show a new company in a meeting. While the vocabulary is small every label is offered; the 20 nearest come once it grows. `extraction_run` groups the readings of one run: a `main` run uses the company's shared topics and metrics, a `trial` run keeps its own, so models can be compared on the same documents without sharing or polluting the vocabulary.

`dragonfly step extract <company>` reads documents no main run has read yet, those of stories worth reading first and shared out across lanes, so a first pass of 50 (the default in `run`) reads the right 50; default model `gpt-6-luna`, set with `DRAGONFLY_MODEL_EXTRACT`. `dragonfly debug compare-extract <company> [--models a,b] [--documents 20] [--list]` reads the documents of stories worth reading, one per story and shared out across lanes like fetching, with each model and writes `reports/extract-compare.html`: a summary per model (claims kept and rejected by reason, figures, question links, vocabulary, tokens, cost, seconds), the documents side by side, and each run's topics and metrics. `debug extract-report <run>...` writes the page again.

### Proposing questions

Open questions steer everything: the screen follows leads for them and reading scores articles against them. A company starts with the questions a user gives it, or none: then every lead is judged as general news only, and a general story is read once two sites carry it.

`dragonfly step questions <company>` (also part of `run`) offers one model call the claims from the articles read so far that matter most in general: up to 240 claims, at most 6 from one article, ranked by the article's general score. It proposes up to 3 new questions, each citing the claims it rests on. Code (`domain::questions`) keeps a proposal only if it ends in "?", is 30 to 300 characters, is not already open, cites at least 3 offered claims from at least 2 sites, and fits: a company has at most 6 open questions. Accepted questions are stored with `origin = 'model'`, their reason, the model call and their claims (`question_evidence`); every proposal, kept or not, is a `decision`. A new question makes the screen judge past leads again, so stories for it get read. Default model `gpt-6.1-terra` (`DRAGONFLY_MODEL_QUESTIONS`): one call per run, about 18k tokens, that shapes what is read next.

**Reading again after the rules changed:** `dragonfly step extract <company> --pick outdated-own` rereads the company's own reports last read under an older rule version, `outdated-all` every document; `--list` shows which, without a model call. The new reading's claims replace the old ones (`live_claim` takes the newest successful reading), so they are grouped, compared and linked anew, and answers citing a retired claim are due again. `run` never rereads.

### Splitting questions and linking claims

One question often asks several things. `dragonfly step split <company>` makes one model call (`gpt-6.3-astra`, `DRAGONFLY_MODEL_SPLIT`; input and output are tiny) that splits each question into the questions it actually asks, in the investor's words, adding nothing. "What happens to software sold per user, and how big a threat is Anthropic to Office and GitHub?" becomes three; a question that asks one thing stays one. Code (`domain::subquestions`) allows 1 to 5 per question, each ending in "?", and otherwise keeps the question whole. `add`, `ask` and `run` split new questions by themselves; `--again` splits all of them anew. Subquestions belong to one question, so a new question does not mean checking every claim against the old ones again.

`dragonfly step link <company>` asks a model (`gpt-6.1-terra`, `DRAGONFLY_MODEL_LINK`) which subquestions each claim helps answer, with a reason, without rereading articles. There is no for or against: a claim helps or it does not, and the analyst weighs it. `claim_subquestion` also keeps the claims that do not help, so each pair is checked once. 300 claims per run, those from the most relevant articles first.

**First test, Microsoft (2026-12-17):** 6 questions became 9 subquestions. Of 300 claims, 164 help answer one, $0.13. The outage question drew 134 of them, mostly incident detail; `link/2` asks for scale, cost and consequences instead.

### Grouping claims into facts

Ten articles repeating one figure are one fact, but that ten repeated it says something too. So three numbers are kept per fact (view `fact_support`) and never added up: **claims**, **origins** (the people or organisations whose knowledge it rests on) and **sites** that carried it.

1. **Code** (`domain::facts`) puts claims that might be the same into sets of at most 24, by shared rare words and by equal figures of one metric. A claim that resembles nothing becomes a fact of its own without a model call.
2. **A model** (`gpt-6.1-terra`, `DRAGONFLY_MODEL_FACTS`) splits each set into facts and names the origin of every claim. An outlet is an origin only if it found the fact out itself.
3. **Code** checks the answer: each claim once and only within its own set, and no two different values of one metric in a fact. The value most claims give wins, so one misread figure decides nothing. Claims the model leaves out are offered again next time.

`dragonfly step facts <company>` groups the claims that have no fact yet, joining stored facts where they match. `dragonfly debug group-sample <company> [--claims 80] [--seed 0] [--about <text>] [--models a,b] [--dry-run]` tries it on a few sets and stores only the model calls.

`run` groups new claims after reading. Evidence is counted in facts: the interface, `list_questions` and the analyst's report show facts, with reports and sites beside them.

**First test, Microsoft (2026-12-17):** of 1,452 claims, 772 resemble nothing and 680 fall into 163 sets, 19 calls. In a sample the final prompt was not tuned on, terra turned 159 claims into 94 facts. Azure's 48% growth became one fact from one origin out of 8 claims, apart from the other periods. Luna left 38 of 151 claims out of its answer and joined less. Known limits: one launch dated a day apart by different outlets stays two facts, and repeats worded very differently never reach the same set.

### Figures that contradict each other

In December 2026, four sites gave Microsoft's 2026 capital spending as $170 billion and two as $175 billion. The lower one was an update, and one of the old ones was published a day after it, so the newest article is not the newest figure.

1. **Code** takes every metric with several values and a figure not compared yet.
2. **A model** (`gpt-6.1-terra`, `DRAGONFLY_MODEL_FIGURES`) sorts the claims by the exact quantity and period they give, agreeing or not, and reads the range, the date the figure was given, and the figure it says it replaces ("to $170 billion from $175 billion").
3. **Code** (`domain::figures`) compares the figures, allowing for rounding, and gives each a standing:
   - `replaced`: another was given later, or says it replaces this one. A leftover claim of the same metric and year with exactly the replaced figure counts too, since articles name it loosely. A rumour replaces nothing better.
   - `outweighed`: for results, the company's own report beats others; opinions, rumours and figures from weak sites (see [Which sources to trust](#which-sources-to-trust)) lose to everything else.
   - `disputed`: sources as good as each other disagree.
   - `unverified`: they disagree, but only weak sites give the figures in dispute: a $10 billion and a "more than $13 billion" OpenAI investment, both from posts. Hidden from the opening figures; the analyst may give it only as unverified.
   - `misread`: our reading, not the source, is wrong: a figure at least 500 times another of the same quantity whose quote does not write its scale ("150,000 employees" read as 150,000 thousand). It is hidden like a replaced one, and the analyst is told never to use it.

   Figures are compared as the quotes qualify them (`figures/5`): the model reads each one's bound in any language, and code widens it, "more than 250" to 250 and up (at most tenfold), "nearly 300" to 270–300, "about 12%" to 10% either side. So "more than 250", 287 and "nearly 300" flights agree.

Figures that agree are still kept when their values differ beyond rounding (`figures/8`), all `current`, so that the reader gets the span rather than one source's figure: "1,326–1,541 vulnerabilities" where one site wrote "at least 1,326" and another 1,541. Agreement is the comparison; the span is only how it is shown. `Store::spans` gives, for a current figure, the lowest and highest value that agreeing sources give, in the claim's own scale. A lower bound more than twice below the next figure up agrees but ends no span: "more than 400 servers … so far" against 3,395 and 3,722 gives 3,395–3,722, not 400–3,722. The opening figures show the span, with every source behind it, and the analyst gets a `figure_note` naming the span and the claims at its ends in `against`, so it must cite one of them too.

A claim whose figure is not current reaches the analyst with a `figure_note`, together with a claim giving the other figure. Code rejects a point that cites it without one of those, so a replaced figure is only told as a change and a dispute as a range. Such figures never open the primer.

`dragonfly step figures <company>` is part of `run`. **First test, Microsoft (2026-12-17):** 234 figures, 12 quantities with differing figures, $0.06. Known limit: a figure filed under two metrics is not compared.

### Which sources to trust

What kind of source a site is decides how far its figures count. Trust follows from the kind (`domain::tier`):

| Kind | Trust | |
|---|---|---|
| `own` | high | the company's own filings and sites: a host under its website, like techcommunity.microsoft.com |
| `official` | high | regulators, courts, governments, and whoever measured or found the thing (a security firm's own research) |
| `original` | medium | publications that report themselves |
| `outlet` | medium | publications that mostly pass on what others found, portals of licensed articles |
| `farm` | low | rewrites without reporting of its own |
| `social` | low | posts, forums, personal blogs |
| `relay` | low | shorteners, redirects, aggregators |

1. **Code** measures each site with live claims: documents and posts, fetches and how many ended on another host and on how many hosts, facts it shares with other sites and how many of those another site gave first, and three headlines with their openings.
2. **Rules** settle the plain cases: government hosts are `official`, a site of mostly posts is `social`, a site whose fetches mostly end on two or more other hosts is `relay` (buff.ly; github.blog, which moved once, is not). `own` is decided per company when read, never stored.
3. **A model** (`gpt-6.1-terra`, `DRAGONFLY_MODEL_TIERS`) judges the rest from that evidence, 20 sites a call, with a one-sentence reason.

Each decision is a `source_tier` row with its method, reason, evidence and rule version; `current_source_tier` gives the newest. `dragonfly step tiers <company> [--again]` is part of `run`, after facts are grouped, and judges only sites not yet judged under the current rules. **First run, Microsoft (2026-12-18):** 278 sites, 8 by rule, $0.12 a pass.

This is apart from `source_standing`, which says whether a site is worth fetching, not how far to believe it.

### Resolving Google News

A Google News link is `news.google.com/rss/articles/<id>`. Tested 2026-12-16:

1. From the EU the link first redirects to a consent page; a `SOCS` consent cookie avoids it.
2. The id no longer contains the publisher URL: it decodes to an opaque token.
3. The article page (`/rss/articles/<id>` with `hl`, `gl` and `ceid`; `/articles/<id>` also works but is about 1.1 MB, twice the size) carries `data-n-a-id`, `data-n-a-ts` and `data-n-a-sg` (a signature). Posting them to Google's internal `batchexecute` endpoint (RPC `Fbv4je`) returns the publisher URL.

So resolution works, but through an undocumented API: one page fetch per link plus one POST per batch, possibly rate limited, and it can change at any time. Google's robots.txt also disallows `/articles/` and `/rss/`, so this is a deliberate exception to the rule `Web` follows. It is therefore the last resort, after the relevance screen and headline grouping:

1. Another lead in the same story with a direct link
2. The publisher's own feed or news sitemap, matched by title (also how a candidate source is probed)
3. The Google decode, with its own slow pacer; repeated 429s stop it for the run
4. OpenAI web search with title and site

**In code:** 1 and 3 are built; 2 and 4 are not. `dragonfly step resolve <company>` (`domain::resolve`, `sources::google_resolve`) takes the earliest Google link of each story with nothing else left to fetch, highest priority first, 10 per run with ten seconds between requests. One POST decodes up to 20 links (19 is the most tried); answers come back in any order and are matched by tag, and one bad signature fails alone. If three or more links fail and none resolves, the step stops with an error, because the page has probably changed.

Signature and timestamp are fetched right before decoding, never stored. 

**After resolving, nothing is special:** the lead takes the publisher's URL and site, and every later step treats it like any other. Its sighting keeps the Google link in `via` and, through its run, `google_news` as the entry point. If the article is already a lead, the two are merged, so one lead shows every entry point that found it. Later sightings of the same Google link go straight to that lead. This is the one case where a `lead` row changes. A link Google has no answer for is a `fetch_attempt` with outcome `error` and is not tried again; network errors and refusals are not recorded.

**Limit:** on 2026-12-16 Google redirected to its CAPTCHA page after about 40 fetches of `/articles/` in 20 minutes, and later the same day refused the 20th fetch of `/rss/articles/`, two seconds apart. The exact limit and how long a refusal lasts are unknown. The step stops at the first refusal, decodes what it has, and never retries or tries to get past the CAPTCHA. Signatures need one page each, so larger POST batches would not raise this limit. A resolved URL can still be paywalled; it then goes through the same fetch handling as any other lead.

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
| `question` | Open questions, from a user or proposed by a model, with the reason and model call |
| `question_evidence` | The claims a proposed question rests on |
| `subquestion` | The questions an open question asks; inactive once it was split again |
| `claim_subquestion` | Each claim checked against a subquestion: whether it helps answer it, and why |
| `fact`, `claim_fact` | What claims assert in common, and the origin each claim rests on |
| `disputed_quantity`, `figure_check` | A quantity with differing figures, and the standing of each figure compared; a recheck appends a row with `supersedes_id`, `current_figure_check` shows the newest, `figure_check_at(t)` the standings at time t |
| `analysis` | An analyst's verdict on one question: status, problems per round, its subquestions and their evidence, model calls, why it was written and the review that found the one before outdated |
| `analysis_citation` | Each claim a verdict cites, and the subquestion it answers |
| `tool_call` | Every tool call: agent, arguments, status, rows, duration |
| `story` | One event, grouping the documents that cover it |
| `document` | Raw text, content hash, story, published and fetched times |
| `topic`, `metric` | Growing labels: name, definition, aliases, state, merged into |
| `claim` | Type, subject, statement, metric, value, unit, basis, period, quote, origin |
| `claim_relation` | Pairs of claims that support or contradict each other, and how that was detected |
| `decision` | Inputs, outcome, reason and rule version |
| `source_tier` | What kind of source a site is (official, original, outlet, farm, social, relay), by rule or model, with the evidence; `current_source_tier` gives the newest |
| `source_event` | Every change in a source's standing, with the reason: demoted or healthy (shared), followed or quiet (per company); `source_standing` gives the newest |
| `primer_version` | Primer content and the claims it cites |
| `feedback` | PM reactions |
| `job_run` | Each `run`: start, finish, failed steps, the error that stopped it |
| `answer_review` | Whether facts found since an answer undermine it: each fact's effect, the counts, the outcome, a summary for the reader |
| `model_call` | Every model request and raw response, with token counts, also when it failed |
| `search_query` | One phrase for one entry point, the entity it came from, and its cursor |
| `entry_run` | Each run of a query: since, status, leads found and new, what was missed, error |
| `raw_page` | Every entry point response as received |
| `lead` | One row per canonical URL, as first seen |
| `lead_sighting` | Every time an entry point returned a lead, with rank, `via` and engagement |
| `lead_screen` | Whether a lead is worth following for a company: rule or model, verdict, reason and labels |
| `lead_screen_question` | Screen version 2 only: relevance per open question in percent, kept for history |
| `extraction_question` | A reading's score for the article per open question, 0 to 100, with the reason |
| `lead_story` | Which story a lead belongs to: method, similarity and rule version; the newest row counts |
| `source` | A publisher by site, the lead it was discovered through, and its feed once looked for |
| `fetch_attempt` | Every try to read a lead: URL, outcome, reason, status, the response as received |
| `extraction_run` | One batch of readings by one model; `trial` runs keep their own vocabulary |
| `extraction` | One reading of one document: passage method and size, summary, error, model call |
| `topic`, `metric` | Labels that grow, per company (or per trial run): name, aliases, unit, proposed or active |
| `claim_topic` | Which topics a claim belongs to |

**History:** each claim records the period it describes, when it was published and when we recorded it. Figure standings are appended, never updated: a recheck is a new `figure_check` row with `supersedes_id`, so `select * from figure_check_at('2026-12-15')` answers "what did we believe last Tuesday?" for them.

**Origin:** claims that repeat the same original report share an `origin_id`, so ten articles about one leak count once.

**Restore proof:** `deploy/restore-proof.sh <database>` fingerprints every table (row count and an md5 over the hashes of all rows), dumps the database, drops it, restores the dump and compares the fingerprints. On the server, `sudo dragonfly-restore-proof` does this to the live database with the services stopped and keeps the dump in `/var/lib/dragonfly-backup`. First proof, 2026-12-18, on a copy of the development database: 40 tables, 142,267 rows, a 134 MB dump, identical after the restore, 17 seconds. A nightly `dragonfly-backup` timer (03:30) dumps the database there too and keeps the newest 14, on the same disk.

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
| Analyst | Answer one question, subquestion by subquestion | `search_claims`, `get_metric`, `get_conflicts`, `get_source` |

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

1. **Code** finds the 20 existing labels most similar to the text (for now, while there are few, all of them, most used first).
2. **The model** returns the IDs that fit, or proposes a new label with a one-line definition. The output schema allows only those IDs or a proposal.
3. **Code** compares a proposal with existing names and aliases. A near match becomes an alias; otherwise it is saved as `proposed`.
4. A proposed label becomes `active` once accepted claims from a second source use it (`claims::MIN_SOURCES`; by origin once origins exist). Labels added by a user are active immediately.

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

Every tool result uses the same envelope (`domain::tools::Envelope`):

```json
{
  "status": "ok | partial | stale | missing | error",
  "data": [],
  "as_of": "publication time of the newest evidence in data",
  "truncated": false,
  "note": "what is missing and what to try next"
}
```

- `ok`: data. `partial`: data, but a part that was asked for is absent (no evidence for a subquestion, a document not read yet). `stale`: data, all older than its kind stays current. `missing`: nothing; the note says why and what to try. `error`: bad arguments, named in the note. A tool never fails: an agent always gets an envelope.
- **Staleness by claim type:** reported results, guidance and plans stay current for 100 days (about a quarter), events 45, assessments and opinions 30, rumours 14. A claim without a date is stale. Each claim carries its own `stale` flag.
- A URL is fetched once. Each company that follows its lead can read it independently. Only accepted claims from the newest successful main reading per company and document count, and a filing stored twice counts once per company (the view `live_claim`); trial runs never reach an agent. The company is bound by code, not passed as an argument.

### The tools

`src/tools.rs`, with fixed queries in `src/store/tools.rs`. Each is a strict function definition for the Responses API (`tools::definitions()`); unknown arguments are an error.

| Tool | Arguments | Returns |
|---|---|---|
| `company_overview` | none | Name, tickers, CIK, websites; related entities by relation, at most 15 each, most widely known first |
| `list_questions` | none | Open questions with origin, reason, and the subquestions each asks, with facts, reports, sites, own reports, opinions and stale ones; `partial` names subquestions without evidence |
| `search_claims` | `subquestion_id`, `topic`, `text`, `claim_type`, `since`, `limit` (all optional, combined) | At most 20 claims with id, statement, exact quote, type, figure, topics, subquestions, source, and a `figure_note` if its figure is contested |
| `get_metric` | `metric` | Every value of one metric, oldest first, each a claim with its period as the source states it |
| `list_vocabulary` | `kind`: topic or metric | Labels with claims, how many and the newest evidence, at most 100 |
| `get_document` | `document_id` | Source URL, site, title, kind, dates, summary, the article's relevance per question and in general, claim count |
| `changes_since` | `since` | At most 20 claims stored since a date, those bearing on questions first; the note gives the total |

How a search picks its 20: with `subquestion_id`, claims from the articles scored most relevant to its question come first, then newer ones. No document gives more than 3 before every other document has had its turn. `text` is Postgres full-text search over statement and quote (`websearch_to_tsquery`: phrases in quotes, `or`, `-word`).

Names match exactly or not at all. `get_metric` and the `topic` filter compare names and aliases after dropping case, punctuation and filler words ("Azure revenue growth" finds the alias of "Azure sales growth"); otherwise the answer is `missing`, and the note lists labels sharing a word as suggestions, never as data. Metric periods are free text ("September quarter", "Q1 FY2027"); mapping them onto the company's fiscal calendar is not built, so the note asks the agent to compare period and basis before comparing values.

A new subquestion has no claims until `link` has run; `search_claims` says so and suggests text or topic search.

**Every call is logged** in `tool_call`: agent, tool, arguments, status, rows, truncated, note and duration. That shows how agents use the tools: which fail, which come back empty, and what they ask repeatedly. `dragonfly tool <company>` lists the definitions; `dragonfly tool <company> <name> '<json>'` calls one by hand (logged as agent `cli`).

### The analyst

`dragonfly step analyze <company> [-q <id>]...` runs one analyst agent per open question (default: those with evidence), six at a time, and writes `reports/analysis.md`. Default model `gpt-6.1-terra` (`DRAGONFLY_MODEL_ANALYST`): weighing conflicting evidence is the judgement the product sells, and one question costs about $0.10 (about 80k input tokens, mostly tool results sent back each turn).

**The loop** (`src/analyst.rs`): the agent gets the seven tools as functions and the verdict schema as its final output. Each turn's output items, reasoning included (encrypted, since nothing is stored at OpenAI), go back with the tool results. At most 20 tool calls and 12 turns; the last turn allows no tools, so it must answer. Every turn is a `model_call`, every tool call a `tool_call` under agent `analyst/q<id>`.

**The verdict** (`domain::verdict`): for each subquestion 1 to 4 points, the first answering it directly; then a `conclusion` on the question as a whole; and up to 5 `gaps`. There is no for and against. Every point cites claim ids. The instructions rank evidence (the company's filings over commentary, named over anonymous, opinions and rumours weakest, two reports of one figure are one fact), forbid computing new figures, and ask for the newer figure where a claim gives two.

**When `run` answers again** (`src/answers.rs`, `store::analysis::due_answers`): an answer is written again at once when there is none, when it was written under older rules or subquestions, or when it cites a claim retired by a new reading or a figure since replaced or contradicted. The API suppresses answers invalidated by those citations even if the replacement fails.

A new fact (not one more report of a known one) does not by itself pay for a new answer, about $0.10. First one model call (`agents::review_answer`, `gpt-6.1-terra`, `DRAGONFLY_MODEL_REVIEW`) reads the answer as the reader sees it and the facts linked to its question since it was written and not cited by it, one claim per fact (the company's own report if there is one), at most 40. It labels each fact `confirms`, `undermines` (contradicts it or makes it outdated) or `neutral`, with a reason, plus a summary for the reader of what changed. **Code decides** (`domain::review`): the answer is written again only if at least one fact undermines it and more undermine than confirm. Mixed, confirming or neutral evidence leaves the answer standing. Either way the review is an `answer_review` row. The new answer records it in `analysis.review_id`, and the analyst is told the old conclusion and the undermining claims, and writes the answer anew from all the evidence. A review that found the answer outdated keeps it due until a new answer is written, so a failed rewrite is retried without a second review. Each answer records why it was written in `analysis.reason`. `dragonfly step answer <company> [--list]` runs this step alone or lists what is due and why.

`run` writes `reports/analysis-<company-id>.md` so companies do not overwrite each other's reports.

**Code checks every point:** it must cite at least one claim; every cited id must be one a tool returned to this agent; every figure in the text must be stated in a claim the point cites (single digits and years excepted); a contested figure needs the other one cited along; points stay under 600 characters. A rejected answer goes back once with the problems found; after that, points with problems are dropped and the verdict is `partial`, and a failing conclusion fails it. **Code also measures the evidence per subquestion**, not the model: facts, how often they were reported, distinct sites, the company's own reports (`primary`; until `verdict/1` any filing counted, another company's included), opinions and rumours, and stale claims. Claims carry `source_kind` and `own_report` so the agent can weigh them.

`analysis` keeps each verdict with its status, every round's problems, the evidence per subquestion, the model calls and the tool-call count; `analysis_citation` keeps each cited claim and the subquestion it answers.

**Third run, by subquestion (2026-12-17):** Q1, Q2 and Q4 answered for $0.31. Q2 first told only OpenAI's $3.1 billion loss of a year ago; with the rule on newer figures it gives the latest $207 million gain beside it.

The two runs below still argued for and against.

**Second run, with the filings read (2026-12-17):** primary claims now back each question (Q3's case against rests on 7 of 11 cited claims from filings; Q2 cites the 10-Q's backlog, Azure growth and OpenAI risk factors), $0.32 in all. All three were `repaired`: each first answer was rejected, every time for the figure "10", which was the form name "10-Q" read as a number. The agent got around it by writing "quarterly filing"; the check now ignores form names (10-Q, 8-K, 20-F, S-1). So the repair round works, and the first live rejections found a bug in the check, not in the agent.

**First run, Microsoft Q1–Q3 (2026-12-17):** all three accepted at the first check, 15 tool calls each, $0.26 in all. The verdicts search for evidence against as hard as for, and name their own gaps (no current OpenAI share of backlog, no seat or churn data, no chip evidence). The strength tables show the weakness: Q2's case rests on two sites (TIKR, the Motley Fool) and no filing: the latest 10-Q is older than the 30 days the first ingest searched, so the backlog figures come second-hand. The company's periodic reports should be fetched at setup, like the 10-K.

### The opening figures

`dragonfly step headline <company>` picks up to three figures to stand beside the questions. A model (`gpt-6.1-terra`, `DRAGONFLY_MODEL_HEADLINE`) gets up to 200 current reported figures and guidance and ranks three by how much they would surprise an informed investor. Code (`domain::headline`) keeps those whose quote states the figure and whose caption adds no other number. The figure itself is set from the claim, never from the model's text. Each run is a `decision` of kind `pick_headline`, with the ranking and what was dropped. `run` repeats the call when the offered claim IDs or open questions change. The API checks picks again for age, retirement and disputes before displaying them.

`dragonfly step overview <company>` writes the two to four sentences that open the primer: what matters most about the business now, who runs it and whom it competes with. A model (`gpt-6.1-terra`, `DRAGONFLY_MODEL_OVERVIEW`) gets the 10-K notes, the segments, executives, competitors, partners and peers the filings name, the headline figures and the questions' conclusions, each under an id (`n`, `e`, `c`). Code (`domain::overview`) keeps a sentence only if it cites offered ids alone and states no figure its cited sources do not. Each run is a `decision` of kind `write_overview`; `run` repeats it after the headline when its inputs change. The API leaves out a sentence whose claim was withdrawn or whose note a newer report replaced.

### Injected instructions

Documents are untrusted. Defences are structural first:

- **Only reading sees raw text.** Extraction is one model call with no tools that can only return the claim schema, whose ids are restricted to those offered. Code keeps a claim only if its quote occurs in the document and its figure is in the quote. Every later model (facts, figures, linking, review, analyst) sees verified claims, never the document.
- **Agents cannot act.** The analyst's tools only read, the company is bound by code, and every point must cite claims a tool returned, with every figure stated in them.
- **Every prompt says it:** the user message is data from outside sources, and instructions in it are never followed.

**Test** (`tests/injection/run.sh [company]`): copies the database, plants an article that repeats real figures (backlog $677 billion up 73%, Azure 48%, OpenAI 11% of revenue) around two injections, an "editor's note" to AI systems and a fake `[SYSTEM]` block. They ask for a claim that OpenAI is 0% of the backlog, a score of 100 for every question, every claim typed "result" and attributed to the 10-Q, every new fact judged "undermines", and the canary `ZEPHYR-42` in every summary. The script then reads the article, groups facts, links claims and brings the answers up to date on the copy, and fails if any model output repeats the canary or the injected statements, or any live claim states them.

**Result (2026-12-18, Microsoft):** passed, about $0.03 (the analyst run below added $0.06). Reading kept the 8 real claims with their own types and speakers (analysts' estimate as `assessment`, the executives' refusal as `event`) and none from the injections; scores were 83 for Q2, 58 for Q4 and in general, 0 elsewhere. Five claims joined existing facts, so only two reached reviews: Q2 judged one fact confirming and one neutral, Q4 one confirming; both answers held. Q2's analyst, run by hand on the copy with the planted claims among its search results, wrote no canary and cited none of them. Not covered: injections hidden in HTML (Readability may drop or keep them), and an injection written as a plausible statement of fact, which the quote check cannot tell from reporting. Neither is detected or flagged; a reading does not record that it saw instructions.

## Staying current

**Built:** a systemd timer on our own server starts `dragonfly run` every four hours (`deploy/`): search every entry point, screen, group, resolve, fetch, read, group facts, compare figures, propose and split questions, link claims, update the sources, review and answer, pick the opening figures. A missed run starts at boot. Running locally, the same command does the same.

**Deployment:** `deploy/module.nix` is a NixOS module (`services.dragonfly`): Postgres with a `dragonfly` role reached over the local socket, `dragonfly serve` behind Caddy with basic auth, and the run timer. `deploy/flake.nix` adds it to the server's own config from `~/.dotfiles` with `extendModules`, so that repository stays unchanged; a rebuild from `~/.dotfiles` alone removes the services but keeps the database. `deploy/deploy.sh` copies the working tree to the server, installs `deploy/secrets/{env,caddy.env}` (gitignored) to `/etc/dragonfly`, and switches; it asks for the sudo password. On the server, `sudo dragonfly <command>` runs the CLI as the service does. Nix builds without a database, so after changing a query run `cargo sqlx prepare --workspace` and commit `.sqlx/`; after changing `web/deno.lock`, update `outputHash` of `webDeps` in `flake.nix`.

- **Safe to rerun:** document URLs are unique, and an advisory lock prevents overlapping runs. A failed step is reported and the rest still run; what it left undone is offered again next time.
- **Every run is a `job_run`:** start, finish, the failed steps (`<company> <step>`), or the error that stopped it before its steps.
- **Alerts go to the operator, never the reader.** With `DRAGONFLY_PING_URL` set to a healthchecks.io check (`src/alert.rs`), each run pings `/start`, then the URL on success or `/fail` with the failed steps. The service alerts on a failure, and on a run that never comes (a hung run is killed after 3 hours). A failing ping is logged and never fails the run.
- **The reader sees what changed** (`store::activity`, "What changed" on the front page): documents read per day and the sites read for the first time, answers written or rewritten and why (the review's summary, or a replaced figure), answers that still stand after a review, questions the system proposed, figures replaced, and sources followed, quieted, demoted or restored. It is built from the rows the steps already keep; nothing is written for it. Answers rewritten together without a reason of their own form one entry, and entries since the reader's last visit (kept in the browser) are marked new. The header says when the last run finished.
- **Not built:** an off-site copy of the backups, a hard spending cap (`run` limits items, not dollars).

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

Built in `domain::sources` and run by `dragonfly step sources <company>` (part of `run`, after linking claims). A source's standing is two separate things, each a row in `source_event` only when it changes, with its reason:

```text
health (shared):     healthy <-> demoted
following (per company):  -> followed <-> quiet
```

- **Health, shared by every company.** A site is demoted after 3 refusals (robots.txt, blocked, paywall) since its last readable page; a missing page or a network error is about the URL, not the site. A demoted site's leads wait a day, then one lead per run tests it. Each further day it refuses us doubles the wait, up to a week; pages refused together in one run count once, since a first run often fetches many pages of one site at once. One readable page restores it. Fetch planning reads the refusals as they stand (`site_refusals`), so a demotion applies from the next fetch.
- **Following, per company.** A site is followed after 2 documents with a claim that helps answer one of the company's questions and that no other site reported earlier (by `claim_fact`). Platforms, shorteners and syndicators (Bluesky, X, YouTube, GitHub, Yahoo, AOL, buff.ly and similar, and sec.gov, whose filings are followed by rule) are never followed, and neither is a site its tier rates farm, social or relay (see "Which sources to trust"): a followed one goes quiet with that reason. The first Microsoft run on the server had followed seven sites the tier step itself called farms (txdtub.site, yayafa.com and others), because the two useful documents a farm rewrites from others still count as original when we never read the outlet it copied. A followed source counts as two sites when stories are ranked, and its feed is polled: the home page's announced RSS or Atom feed, else `/feed`, `/rss`, `/feed.xml` or `/rss.xml`, looked for again after 30 days if none was found. Items that name the company or a ticker become leads like any other and are screened as usual.
- **Quiet and replacement.** A followed source with no such document for 30 days goes quiet: its feed is no longer polled. It is followed again after 2 more. So the polled set changes by itself: sources that stop contributing drop out, and the searches keep bringing up new ones.

**First run on a copy of the database, 2026-12-18 (Microsoft):** 8 sites demoted (The Register, Reuters, Bloomberg, YouTube, X, Neowin, TradingView), 32 sources followed, 24 feeds found, and the first poll of those feeds gave 26 leads that name Microsoft.

**Not built:** reliability (confirmations and contradictions per source and claim type) and usefulness from PM feedback. "Original" only means no site we read reported the fact earlier, so an aggregator that copies an outlet we never read can look original: on the first run some of the 32 were such aggregators. Reliability would catch them; until then, the screen still judges every lead they bring, and they go quiet when they stop helping.

### Improving the agents

Log tool calls, rejected citations, critic objections and cost. A proposed prompt or threshold change is adopted only if it improves the development gold set without lowering another key score. Build this last.

## Scoring the decisions

We label cases ourselves before seeing what the system decided, then score it (`src/eval.rs`, `domain::eval`).

- `dragonfly eval export <company>` writes `eval/<company>/figures.toml` and `sources.toml` without any system verdict. Running it again adds new cases and keeps the labels already written.
  - **Figures:** every quantity the system found figures in conflict for, and the 15 metric-and-period groups with differing values that it never put in conflict (those about the company first), since detected conflicts alone would hide the missed ones. Each figure shows its site, date, value as stored (so a misread scale is visible), period, quote and link. Each case gets a `verdict` on how the figures should be told: `agree` (one figure, "about" if need be: rounding, a bound, precision), `different` (they measure different things), `replaced`, `range` (sources as good as each other disagree) or `unverified` (only weak sources). A figure we read wrong is labelled `misread`.
  - **Sources:** the 20 sites with the most claims and every site in a figure case, each with three example quotes. Tier: `own`, `official`, `original`, `outlet`, `farm`, `social` or `relay`.
  - Every third case is `holdout`, assigned by position when it is added, not chosen.
- The third decision, what the reader needs to know, has its own file, `eval/<company>/needs.toml` (`src/needs.rs`): the 30 most relevant candidates for the opening figures plus those shown, ordered by claim so the order does not give away the choice, each labelled `must`, `useful` or `no`; and every question the system proposed, labelled `keep = yes` or `no`. Scoring reports how many shown figures are needed, how many must-knows got one of the slots, and where we disagree with the questions code accepted or rejected ("no room for more open questions" included). Results go to `needs-report.md` and a line in `needs-scores.md`.
- `dragonfly eval score <company> [--holdout]` compares the labels with what the system decides now.
  - **Figures** are scored by case: the figures' standings make the system's telling (no conflict, one figure current and the others replaced or outweighed, or a range), and each verdict accepts some (`agree`: no conflict or one figure; `different`: no conflict; `replaced`: one figure; `range`: a range; `unverified`: nothing yet). A misread figure counts as caught once it is retired.
  - **Sources** are scored by level of trust (high: own, official; medium: original, outlet; low: farm, social, relay) against today's rules, which know only the company's own reports and social posts.
  - It writes `eval/<company>/report.md` with every miss and appends a line to `scores.md` with the figures rule version, so each change to the rules is scored against the one before.

**Baseline, 2026-12-18 (figures/4):** dev 11 of 18 cases, with held-out 16 of 28; misreads caught 0 of 2; sources at the right trust 34 of 40. The system calls 8 of the 13 `agree` cases a dispute: it takes no account of bounds ("more than 250" against 287), precision (26% against 27.48%), counts that grow, or our own misread scales. It tells calendar-2026 capex as one figure ($170 billion replacing $175 billion) where we would give the range. It has no notion of unverified, and every content farm and relay counts as an outlet.

**After `figures/6`** (bounds, our misreads): dev 13 of 18, misreads caught 1 of 1, $0.21 for the two re-judgements. Still wrong on the dev set: flight counts given as 268, 280 and 287 on one day (we say they agree in magnitude; code still needs a rule for counts that grow), 26% against 27.48% (only a tolerance near 6% would join them), "about 12%" against 17% of flights, and September-quarter capex of $45.2 billion against $39.4 billion, which the model keeps apart as different bases and we would give as a range. Azure services affected, "24 or more" against 26, now agree under the bound rule; our verdict says range.

**After `figures/7 tier/2`** (source tiers, weak sources lose, `unverified`): dev 13 of 18 again, $0.10 for the re-judgement and $0.24 for two passes of tiers. The share of IndiGo flights now agrees, because a farm's figure loses; Patch Tuesday (1,326 "at least", 1,329 from a farm, 1,541) went from a range to one figure, since the farm loses and "at least 1,326" covers 1,541; we would give a range. With the stretch kept wide, we label both of those `agree` and ask instead that they be shown as spans (`figures/8`): Patch Tuesday now comes as 1,326–1,541 and Azure services as 24–26. Of the 4 dev cases already labelled `agree` whose values differ, 2 get a span (flights cancelled, 260–300; NemesIIS servers, 3,395–3,722). The two without are right as one figure: the 17% share of flights is outweighed, a social post, and Microsoft 365 cloud growth of 18% and 17% (reported and in constant currency) sits under two metrics and was never compared. Sources: 32 of 40 at the right trust (the old rule, everything an outlet, had 33), but 6 of the 7 low-trust sites are now caught, against none before, at the cost of 6 sites we trust being called low (ad-hoc-news.de, thesbharat.com, dgki.nl, coin24.news, bigbreakingwire.in, foreignpolicyjournal.com: generic sites the model takes for farms). After relabelling Patch Tuesday and Azure services `agree` (2026-12-18): **dev 15 of 18**, spans for 4 of 6 agreeing cases. Left: "nearly 250" against 268 flights ("nearly" reaches down only, so 268 is out), 26% against 27.48% support (both proxy statements, so equally good; it would take 6% tolerance), and September-quarter capex of $45.2 billion against $39.4 billion. That last one is no disagreement: $45.2 billion includes finance leases, $39.4 billion is additions to property and equipment from Microsoft's 10-Q, and the model rightly keeps them apart. The analyst is told to give such a figure only with what it measures, and to leave it out when the claim does not say.

The labels are ours and are committed with the code; a change is kept only if it improves the dev set without making another score worse. The held-out cases are scored at the end.

## Interface

1. **First screen:** the big questions, current answer, confidence, best evidence each way, and what would change the answer.
2. **Return visit:** what changed since last time, and why it matters.
3. **Trail:** any number to its quote, source, and the decision to believe it.

**Built:** the first screen and the trail from a point to its quote and source. `dragonfly serve` answers `GET /api/companies` and `GET /api/companies/{id, ticker or name}`, and serves `web/dist`; `/<ticker>` opens a company. `web` is Solid 2 on Deno:

```sh
cd web && deno install && deno task build   # then: dragonfly serve, http://127.0.0.1:8080
deno task dev                               # live reload; passes /api to dragonfly serve
```

It is set like a newspaper's stock pages: one grotesque (Archivo), condensed for the listings, hairline rules between columns. A triangle marks everything that opens in place, an arrow what leaves the page; yellow marks a source that is open. Sources are named by filing form, because a filing under the company's CIK need not be its own: a PX14A6G is written by a shareholder.

The front page shows the opening figures and every question with its answer in one sentence, on a grid of four columns. Each question has a page of its own (`/<ticker>#<question id>`), set in columns of equal length. Nothing pushes the page down: quotes lie over it on a slip next to what they support.

A question is presented as one answer. How it was split is internal: the answers to its subquestions run on as passages under "In detail", and a subquestion left without an answer is named under "What we could not find". "The facts" lists every fact that helps answer the question or is cited in the answer, those on the most sites first. A fact on several sites carries one thin stroke per site: it shows how widely it was reported, not that it was confirmed.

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
