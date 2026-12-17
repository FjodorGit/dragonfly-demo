-- A question is split into the questions it asks; claims are collected for each, with no side.
-- Replaces hypotheses and measures; what the models answered stays in model_call.
drop view claim_side;
drop table analysis_citation;
alter table analysis drop column breakdown_id;
drop table judgement_measure, judgement_hypothesis, judgement, judgement_run;
drop table measure_question, measure, hypothesis_question, hypothesis, breakdown;

create table subquestion (
    id            bigint generated always as identity primary key,
    question_id   bigint not null references question,
    position      smallint not null,
    text          text not null,
    -- False once its question was split again.
    active        boolean not null default true,
    model_call_id bigint not null references model_call,
    rule_version  text not null,
    created_at    timestamptz not null default now()
);

create unique index subquestion_position on subquestion (question_id, position) where active;

-- Every claim checked against a subquestion, also when it does not help answer it.
create table claim_subquestion (
    claim_id       bigint not null references claim,
    subquestion_id bigint not null references subquestion,
    helps          boolean not null,
    reason         text,
    model_call_id  bigint not null references model_call,
    rule_version   text not null,
    created_at     timestamptz not null default now(),
    primary key (claim_id, subquestion_id)
);

create index claim_subquestion_helps on claim_subquestion (subquestion_id) where helps;

-- The live claims that help answer each current subquestion.
create view subquestion_claim as
select cs.subquestion_id, cs.claim_id, cs.reason
from claim_subquestion cs
join subquestion s on s.id = cs.subquestion_id and s.active
join live_claim l on l.id = cs.claim_id
where cs.helps;

-- The subquestions a verdict answers; it counts while they are the question's current ones.
alter table analysis add column subquestion_ids bigint[];

create table analysis_citation (
    analysis_id    bigint not null references analysis,
    claim_id       bigint not null references claim,
    -- Null for the conclusion.
    subquestion_id bigint references subquestion,
    constraint analysis_citation_key unique nulls not distinct (analysis_id, claim_id, subquestion_id)
);
