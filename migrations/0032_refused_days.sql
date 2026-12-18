-- One run often refuses many pages of a site at once; that is one refused try, not many.
-- The wait before a site is tried again doubles per day it refused us, not per page.
create or replace view site_refusals as
select s.id as source_id, s.site, count(*) as refusals, max(f.finished_at) as last_refusal,
       array_agg(distinct f.outcome order by f.outcome) as outcomes,
       count(distinct (f.finished_at at time zone 'UTC')::date) as refused_days
from source s
join fetch_attempt f on f.source_id = s.id
where f.outcome in ('robots', 'blocked', 'paywall')
  and f.id > coalesce((select max(o.id) from fetch_attempt o where o.source_id = s.id and o.outcome = 'ok'), 0)
group by s.id, s.site;
