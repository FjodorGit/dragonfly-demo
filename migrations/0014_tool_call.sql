-- Every tool call an agent (or a person, from the CLI) made: what it asked and what it got.
create table tool_call (
    id          bigint generated always as identity primary key,
    company_id  bigint not null references company,
    agent       text not null,
    tool        text not null,
    arguments   jsonb not null,
    status      text not null constraint tool_call_status_check
                    check (status in ('ok', 'partial', 'stale', 'missing', 'error')),
    rows        integer not null,
    truncated   boolean not null,
    note        text,
    duration_ms integer not null,
    created_at  timestamptz not null default now()
);
create index tool_call_company_created on tool_call (company_id, created_at);
