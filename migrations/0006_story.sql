-- One event, grouping the leads (and later documents) that cover it.
create table story (
    id               bigint generated always as identity primary key,
    company_id       bigint not null references company,
    title            text not null,
    first_published_at timestamptz,
    created_at       timestamptz not null default now()
);

create index story_company on story (company_id, first_published_at);

-- Which story a lead belongs to. Append-only: the newest row per lead and company counts,
-- so a model that later splits or merges stories adds rows instead of rewriting them.
create table lead_story (
    id           bigint generated always as identity primary key,
    lead_id      bigint not null references lead,
    story_id     bigint not null references story,
    method       text not null constraint lead_story_method_check check (method in ('headline', 'model')),
    similarity   real,
    rule_version text not null,
    created_at   timestamptz not null default now()
);

create index lead_story_lead on lead_story (lead_id, id desc);
create index lead_story_story on lead_story (story_id);
