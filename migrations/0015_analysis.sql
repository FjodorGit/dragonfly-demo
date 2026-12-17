-- An analyst agent's verdict on one open question, as code accepted it, and the claims it cites.
create table analysis (
    id             bigint generated always as identity primary key,
    company_id     bigint not null references company,
    question_id    bigint not null references question,
    model          text not null,
    status         text not null constraint analysis_status_check
                       check (status in ('accepted', 'repaired', 'partial', 'failed')),
    verdict        jsonb,
    -- Points code dropped, and every problem found, per round.
    problems       jsonb not null default '[]',
    -- Code's measure of each side's evidence.
    strength       jsonb,
    model_call_ids bigint[] not null,
    tool_calls     integer not null,
    error          text,
    rule_version   text not null,
    created_at     timestamptz not null default now()
);

create table analysis_citation (
    analysis_id bigint not null references analysis,
    claim_id    bigint not null references claim,
    side        text not null constraint analysis_citation_side_check
                    check (side in ('balance', 'supports', 'contradicts')),
    primary key (analysis_id, claim_id, side)
);
