-- Questions a model proposed from stored claims: why, which call, and the claims they rest on.
alter table question
    add column reason        text,
    add column model_call_id bigint references model_call;

create table question_evidence (
    question_id bigint not null references question,
    claim_id    bigint not null references claim,
    primary key (question_id, claim_id)
);
