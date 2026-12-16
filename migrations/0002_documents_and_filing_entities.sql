-- Fetched documents, starting with annual reports. Text is stored once and never rewritten.
create table document (
    id            bigint generated always as identity primary key,
    company_id    bigint references company,
    url           text not null unique,
    kind          text not null check (kind in ('annual_report')),
    title         text,
    published_at  timestamptz,
    filing_accession text,
    filing_form   text,
    content_hash  text not null,
    text          text not null,
    fetched_at    timestamptz not null default now()
);

-- Entities from a filing carry the quote that names them and the document it comes from.
alter table entity
    add column quote text,
    add column document_id bigint references document;

alter table entity drop constraint entity_relation_check;
alter table entity add constraint entity_relation_check check (relation in
    ('product', 'subsidiary', 'parent', 'executive', 'board_member', 'founder', 'industry',
     'competitor', 'partner', 'segment'));

alter table entity drop constraint entity_origin_check;
alter table entity add constraint entity_origin_check check (origin in ('wikidata', 'model', 'user', 'filing'));
