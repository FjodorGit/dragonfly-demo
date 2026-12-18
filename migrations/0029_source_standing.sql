-- Unused: a source's standing is now its newest source_event.
alter table source drop column state;

-- Where a followed source publishes its feed, once looked for.
alter table source add column feed_url text, add column feed_checked_at timestamptz;

-- Every change in a source's standing, with the counts behind it. Health (healthy, demoted) is
-- shared by every company; following (followed, quiet) is per company.
create table source_event (
    id           bigint generated always as identity primary key,
    source_id    bigint not null references source,
    company_id   bigint references company,
    state        text not null check (state in ('healthy', 'demoted', 'followed', 'quiet')),
    reason       text not null,
    -- When a demoted source's next lead may be tried.
    retry_at     timestamptz,
    rule_version text not null,
    created_at   timestamptz not null default now(),
    check ((company_id is null) = (state in ('healthy', 'demoted'))),
    check ((retry_at is not null) = (state = 'demoted'))
);

create index source_event_source on source_event (source_id, company_id, id);

create view source_standing as
select distinct on (source_id, company_id) *
from source_event
order by source_id, company_id, id desc;

-- Refusals (robots.txt, blocked, paywall) since the site's last readable fetch.
create view site_refusals as
select s.id as source_id, s.site, count(*) as refusals, max(f.finished_at) as last_refusal,
       array_agg(distinct f.outcome order by f.outcome) as outcomes
from source s
join fetch_attempt f on f.source_id = s.id
where f.outcome in ('robots', 'blocked', 'paywall')
  and f.id > coalesce((select max(o.id) from fetch_attempt o where o.source_id = s.id and o.outcome = 'ok'), 0)
group by s.id, s.site;
