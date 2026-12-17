-- When the figure or statement was given, if the document says so; articles repeat old ones.
alter table claim add column stated_on date;

-- A quantity several claims give different figures for.
create table disputed_quantity (
    id            bigint generated always as identity primary key,
    company_id    bigint not null references company,
    name          text not null,
    model_call_id bigint not null references model_call,
    created_at    timestamptz not null default now()
);

-- Every claim whose figure was compared with others of its metric.
create table figure_check (
    claim_id       bigint primary key references claim,
    -- Null when no other claim contradicts it.
    quantity_id    bigint references disputed_quantity,
    standing       text check (standing in ('current', 'replaced', 'outweighed', 'disputed')),
    -- With the scale applied.
    low            float8 not null,
    high           float8 not null,
    stated_on      date,
    model_call_id  bigint not null references model_call,
    rule_version   text not null,
    standing_since timestamptz not null default now(),
    check ((quantity_id is null) = (standing is null))
);

create index figure_check_quantity on figure_check (quantity_id) where quantity_id is not null;
