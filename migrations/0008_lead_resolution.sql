-- The publisher URL behind a lead that links to Google News. Append-only: the newest row with
-- a URL counts. Rows with an error record that Google had no answer, so it is not asked again.
create table lead_resolution (
    id         bigint generated always as identity primary key,
    lead_id    bigint not null references lead,
    method     text not null constraint lead_resolution_method_check check (method in ('google_batchexecute')),
    url        text,
    error      text,
    created_at timestamptz not null default now(),
    constraint lead_resolution_result_check check ((url is null) <> (error is null))
);

create index lead_resolution_lead on lead_resolution (lead_id, id desc);
