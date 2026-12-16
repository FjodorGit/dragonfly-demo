-- Edited in place until the first deploy: reset the database after changing it.

create table company (
    id          bigint generated always as identity primary key,
    name        text not null,
    wikidata_id text unique,
    cik         bigint unique,
    aliases     text[] not null default '{}',
    tickers     text[] not null default '{}',
    websites    text[] not null default '{}',
    created_at  timestamptz not null default now(),
    updated_at  timestamptz not null default now()
);

create table entity (
    id          bigint generated always as identity primary key,
    company_id  bigint not null references company,
    name        text not null,
    relation    text not null check (relation in
                ('product', 'subsidiary', 'parent', 'executive', 'board_member', 'founder', 'industry',
                 'competitor', 'partner')),
    wikidata_id text,
    description text,
    sitelinks   integer not null default 0,
    origin      text not null check (origin in ('wikidata', 'model', 'user')),
    created_at  timestamptz not null default now(),
    unique (company_id, relation, name)
);

create table question (
    id          bigint generated always as identity primary key,
    company_id  bigint not null references company,
    text        text not null,
    origin      text not null check (origin in ('user', 'model')),
    active      boolean not null default true,
    created_at  timestamptz not null default now(),
    unique (company_id, text)
);

-- Every model call: what was asked, what came back, and what it cost in tokens.
create table model_call (
    id            bigint generated always as identity primary key,
    task          text not null,
    model         text not null,
    request       jsonb not null,
    response      jsonb,
    error         text,
    input_tokens  integer,
    output_tokens integer,
    started_at    timestamptz not null,
    finished_at   timestamptz not null default now()
);

-- Decisions the system made on its own: inputs, outcome, reason and rule version.
create table decision (
    id            bigint generated always as identity primary key,
    kind          text not null,
    company_id    bigint references company,
    model_call_id bigint references model_call,
    inputs        jsonb not null,
    outcome       jsonb not null,
    reason        text,
    rule_version  text not null,
    created_at    timestamptz not null default now()
);

-- One phrase sent to one entry point. Its cursor is the start of its last successful run.
create table search_query (
    id              bigint generated always as identity primary key,
    company_id      bigint not null references company,
    entity_id       bigint references entity,
    entry_point     text not null,
    phrase          text not null,
    active          boolean not null default true,
    last_success_at timestamptz,
    created_at      timestamptz not null default now(),
    unique (company_id, entry_point, phrase)
);

create table entry_run (
    id              bigint generated always as identity primary key,
    search_query_id bigint not null references search_query,
    since           timestamptz,
    started_at      timestamptz not null,
    finished_at     timestamptz,
    status          text not null default 'running' check (status in ('running', 'ok', 'error')),
    leads_found     integer,
    leads_new       integer,
    error           text
);

create index entry_run_failures on entry_run (started_at) where status = 'error';

-- Responses exactly as received, for reparsing and audit.
create table raw_page (
    id           bigint generated always as identity primary key,
    entry_run_id bigint not null references entry_run,
    url          text not null,
    body         text not null,
    fetched_at   timestamptz not null default now()
);

-- One row per canonical URL, as first seen. Later sightings never overwrite it.
create table lead (
    id             bigint generated always as identity primary key,
    url            text not null unique,
    site           text,
    title          text,
    snippet        text,
    publisher      text,
    author         text,
    language       text,
    published_at   timestamptz,
    filing_cik       bigint,
    filing_filer     text,
    filing_accession text,
    filing_form      text,
    filing_filed     date,
    filing_period    date,
    first_seen_at  timestamptz not null default now()
);

create index lead_site on lead (site);
create index lead_published_at on lead (published_at);

-- Every time an entry point returned a lead. Repeats are signal: how far a story spread.
create table lead_sighting (
    id           bigint generated always as identity primary key,
    lead_id      bigint not null references lead,
    entry_run_id bigint not null references entry_run,
    url          text not null,
    via          text,
    engagement   integer,
    rank         integer not null,
    seen_at      timestamptz not null default now(),
    unique (lead_id, entry_run_id)
);
