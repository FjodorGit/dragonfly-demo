-- A publisher, keyed by its host without "www.". Created at the first fetch of one of its leads.
create table source (
    id                  bigint generated always as identity primary key,
    site                text not null unique,
    state               text not null default 'candidate' constraint source_state_check
                        check (state in ('candidate', 'trial', 'followed', 'demoted', 'retired')),
    discovered_via_lead bigint references lead,
    created_at          timestamptz not null default now()
);

-- Every try to read a lead, whatever came back. The body is kept as received (capped) so a
-- block or paywall can be checked and the text extracted again.
create table fetch_attempt (
    id            bigint generated always as identity primary key,
    lead_id       bigint not null references lead,
    story_id      bigint references story,
    source_id     bigint references source,
    url           text not null,
    final_url     text,
    outcome       text not null constraint fetch_attempt_outcome_check check (outcome in
                  ('ok', 'paywall', 'blocked', 'gone', 'not_article', 'robots', 'error')),
    reason        text,
    http_status   integer,
    content_type  text,
    text_chars    integer,
    body          text,
    rule_version  text not null,
    started_at    timestamptz not null,
    finished_at   timestamptz not null default now()
);

create index fetch_attempt_lead on fetch_attempt (lead_id);
create index fetch_attempt_source on fetch_attempt (source_id, outcome);

alter table document drop constraint document_kind_check;
alter table document add constraint document_kind_check check (kind in
    ('annual_report', 'ownership_report', 'proxy_statement', 'article', 'post', 'filing'));

alter table document
    add column lead_id          bigint references lead,
    add column source_id        bigint references source,
    add column fetch_attempt_id bigint references fetch_attempt;

create index document_lead on document (lead_id);
