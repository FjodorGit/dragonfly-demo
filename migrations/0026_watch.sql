-- Every `run`, scheduled or by hand: when it ran and which steps failed.
create table job_run (
    id          bigint generated always as identity primary key,
    started_at  timestamptz not null default now(),
    finished_at timestamptz,
    -- "<company> <step>" for each failed step.
    failed      text[] not null default '{}',
    -- Why the run stopped before its steps, if it did.
    error       text
);

-- Whether facts found since an answer change it, checked before paying for a new one.
create table answer_review (
    id            bigint generated always as identity primary key,
    analysis_id   bigint not null references analysis,
    -- [{claim_id, effect, reason}], one per new fact; unjudged facts are absent.
    judgements    jsonb not null,
    confirms      integer not null,
    undermines    integer not null,
    neutral       integer not null,
    outcome       text not null constraint answer_review_outcome_check check (outcome in ('holds', 'rewrite')),
    -- What the new evidence changes, for the reader.
    summary       text,
    -- Null when there was nothing new to judge.
    model_call_id bigint references model_call,
    rule_version  text not null,
    created_at    timestamptz not null default now()
);

create index answer_review_analysis on answer_review (analysis_id);

-- Why an answer was written: unanswered, rules, subquestions, retired, figure, review or manual.
alter table analysis add column reason text;
alter table analysis add column review_id bigint references answer_review;
