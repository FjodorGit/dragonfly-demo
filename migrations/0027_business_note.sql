-- What the latest annual report says about how the company earns, whom it competes with and
-- what could hurt it: verbatim passages under a short subject, in the report's order of importance.
create table business_note (
    id          bigint generated always as identity primary key,
    company_id  bigint not null references company,
    document_id bigint not null references document,
    kind        text not null check (kind in ('revenue', 'competition', 'risk')),
    subject     text not null,
    quote       text not null,
    position    integer not null,
    created_at  timestamptz not null default now()
);

create index business_note_company on business_note (company_id, kind, position);
