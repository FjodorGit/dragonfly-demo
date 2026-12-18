-- What kind of source a site is, decided by rule or by a model from measured evidence; a new
-- decision is a new row. Whether it is the company's own is decided per company when read.
create table source_tier (
    id            bigint generated always as identity primary key,
    site          text not null,
    tier          text not null check (tier in ('official', 'original', 'outlet', 'farm', 'social', 'relay')),
    method        text not null check (method in ('rule', 'model')),
    reason        text not null,
    -- What the decision was made from: counts and examples.
    evidence      jsonb not null,
    model_call_id bigint references model_call,
    rule_version  text not null,
    created_at    timestamptz not null default now()
);

create index source_tier_site on source_tier (site, id);

create view current_source_tier as
select distinct on (site) * from source_tier order by site, id desc;

-- Figures that disagree where only weak sources give them.
alter table figure_check drop constraint figure_check_standing_check;
alter table figure_check add constraint figure_check_standing_check
    check (standing in ('current', 'replaced', 'outweighed', 'disputed', 'misread', 'unverified'));
