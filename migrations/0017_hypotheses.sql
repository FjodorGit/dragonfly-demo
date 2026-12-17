-- Open questions broken down by a model into what can be judged: statements that can turn out
-- true or false, and measures whose latest value matters. The newest breakdown counts.
create table breakdown (
    id            bigint generated always as identity primary key,
    company_id    bigint not null references company,
    model_call_id bigint not null references model_call,
    rule_version  text not null,
    created_at    timestamptz not null default now()
);

create index breakdown_company on breakdown (company_id, id desc);

-- The bad outcome a question asks about, as one statement.
create table question_worry (
    breakdown_id bigint not null references breakdown,
    question_id  bigint not null references question,
    worry        text not null,
    primary key (breakdown_id, question_id)
);

create table hypothesis (
    id               bigint generated always as identity primary key,
    breakdown_id     bigint not null references breakdown,
    statement        text not null,
    evidence_for     text not null,
    evidence_against text not null
);

create index hypothesis_breakdown on hypothesis (breakdown_id);

-- What the hypothesis being true does to the question's worry.
create table hypothesis_question (
    hypothesis_id bigint not null references hypothesis,
    question_id   bigint not null references question,
    effect        text not null constraint hypothesis_question_effect_check check (effect in ('raises', 'eases')),
    primary key (hypothesis_id, question_id)
);

create table measure (
    id           bigint generated always as identity primary key,
    breakdown_id bigint not null references breakdown,
    name         text not null,
    definition   text not null
);

create index measure_breakdown on measure (breakdown_id);

create table measure_question (
    measure_id  bigint not null references measure,
    question_id bigint not null references question,
    primary key (measure_id, question_id)
);

-- One pass of one model over claims; `trial` runs are for comparing and never count.
create table judgement_run (
    id           bigint generated always as identity primary key,
    breakdown_id bigint not null references breakdown,
    model        text not null,
    purpose      text not null constraint judgement_run_purpose_check check (purpose in ('main', 'trial')),
    created_at   timestamptz not null default now()
);

-- One row per claim judged, also when it bears on nothing.
create table judgement (
    id            bigint generated always as identity primary key,
    run_id        bigint not null references judgement_run,
    claim_id      bigint not null references claim,
    model_call_id bigint not null references model_call,
    rule_version  text not null,
    unique (run_id, claim_id)
);

create table judgement_hypothesis (
    judgement_id  bigint not null references judgement,
    hypothesis_id bigint not null references hypothesis,
    side          text not null constraint judgement_hypothesis_side_check check (side in ('for', 'against')),
    reason        text not null,
    primary key (judgement_id, hypothesis_id)
);

create table judgement_measure (
    judgement_id bigint not null references judgement,
    measure_id   bigint not null references measure,
    primary key (judgement_id, measure_id)
);
