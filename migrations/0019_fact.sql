-- What claims assert, once each however often it is repeated.
create table fact (
    id         bigint generated always as identity primary key,
    company_id bigint not null references company,
    statement  text not null,
    created_at timestamptz not null default now()
);

create index fact_company on fact (company_id);

-- The fact a claim asserts, and whose knowledge or view it rests on: the origin, not the outlet
-- repeating it. Without a model call, nothing resembled the claim.
create table claim_fact (
    claim_id      bigint primary key references claim,
    fact_id       bigint not null references fact,
    origin        text not null,
    model_call_id bigint references model_call,
    rule_version  text not null,
    created_at    timestamptz not null default now()
);

create index claim_fact_fact on claim_fact (fact_id);

-- Evidence per fact: distinct origins confirm it, sites only repeat it.
create view fact_support as
select f.id, f.company_id, f.statement,
       count(*) as claims,
       count(distinct lower(cf.origin)) as origins,
       count(distinct coalesce(s.site, substring(d.url from '://(?:www\.)?([^/:]+)'))) as sites
from fact f
join claim_fact cf on cf.fact_id = f.id
join live_claim l on l.id = cf.claim_id
join claim c on c.id = cf.claim_id
join document d on d.id = c.document_id
left join source s on s.id = d.source_id
group by f.id;
