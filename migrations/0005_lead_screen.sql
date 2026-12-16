-- Whether a lead is worth following for a company. Append-only: the newest row per
-- (lead, company) counts. Rule rows have no labels; model rows keep the labels code decided on.
create table lead_screen (
    id            bigint generated always as identity primary key,
    lead_id       bigint not null references lead,
    company_id    bigint not null references company,
    method        text not null constraint lead_screen_method_check check (method in ('rule', 'model')),
    verdict       text not null constraint lead_screen_verdict_check check (verdict in ('follow', 'skip')),
    reason        text not null,
    subject       text,
    kind          text,
    materiality   smallint,
    enough_info   boolean,
    question_ids  bigint[] not null default '{}',
    model_call_id bigint references model_call,
    rule_version  text not null,
    screened_at   timestamptz not null default now()
);

create index lead_screen_lead on lead_screen (lead_id, company_id, id desc);
