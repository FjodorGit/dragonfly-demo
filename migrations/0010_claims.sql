-- A batch of documents read by one model. A trial run keeps its own topics and metrics, so
-- runs compared on the same documents neither share nor pollute the company's vocabulary.
create table extraction_run (
    id         bigint generated always as identity primary key,
    company_id bigint not null references company,
    model      text not null,
    purpose    text not null constraint extraction_run_purpose_check check (purpose in ('main', 'trial')),
    label      text,
    created_at timestamptz not null default now()
);

-- One reading of one document. Failed readings are kept, so cost and failures are visible.
create table extraction (
    id             bigint generated always as identity primary key,
    run_id         bigint not null references extraction_run,
    document_id    bigint not null references document,
    model_call_id  bigint references model_call,
    passage_method text not null,
    passage_chars  integer not null,
    summary        text,
    error          text,
    rule_version   text not null,
    created_at     timestamptz not null default now()
);

create index extraction_document on extraction (document_id, id desc);
create index extraction_run_idx on extraction (run_id);

-- Labels that grow. `run_id` null is the company's shared vocabulary; otherwise private to a
-- trial run. A proposal becomes active once a second, independent source uses it.
create table topic (
    id          bigint generated always as identity primary key,
    company_id  bigint not null references company,
    run_id      bigint references extraction_run,
    name        text not null,
    aliases     text[] not null default '{}',
    state       text not null default 'proposed'
                constraint topic_state_check check (state in ('proposed', 'active', 'retired')),
    created_at  timestamptz not null default now(),
    constraint topic_name_key unique nulls not distinct (company_id, run_id, name)
);

create table metric (
    id          bigint generated always as identity primary key,
    company_id  bigint not null references company,
    run_id      bigint references extraction_run,
    name        text not null,
    unit        text not null,
    aliases     text[] not null default '{}',
    state       text not null default 'proposed'
                constraint metric_state_check check (state in ('proposed', 'active', 'retired')),
    created_at  timestamptz not null default now(),
    constraint metric_name_key unique nulls not distinct (company_id, run_id, name)
);

-- What a document asserts, with the verbatim quote it rests on. Claims code rejected are kept
-- with the reason, to measure models and prompts; only rows without a rejection count.
create table claim (
    id              bigint generated always as identity primary key,
    extraction_id   bigint not null references extraction,
    document_id     bigint not null references document,
    company_id      bigint not null references company,
    statement       text not null,
    quote           text not null,
    claim_type      text not null constraint claim_type_check check (claim_type in
                    ('result', 'guidance', 'event', 'plan', 'assessment', 'opinion', 'rumor')),
    subject_entity  bigint references entity,
    subject_name    text not null,
    attributed_to   text not null,
    metric_id       bigint references metric,
    value           numeric,
    scale           text constraint claim_scale_check check (scale in ('one', 'thousand', 'million', 'billion', 'trillion')),
    unit            text,
    period          text,
    basis           text,
    rejection       text,
    rule_version    text not null,
    created_at      timestamptz not null default now()
);

create index claim_extraction on claim (extraction_id);
create index claim_document on claim (document_id);

create table claim_topic (
    claim_id bigint not null references claim,
    topic_id bigint not null references topic,
    primary key (claim_id, topic_id)
);

create index claim_topic_topic on claim_topic (topic_id);

create table claim_question (
    claim_id    bigint not null references claim,
    question_id bigint not null references question,
    stance      text not null constraint claim_question_stance_check check (stance in ('supports', 'contradicts', 'informs')),
    primary key (claim_id, question_id)
);
