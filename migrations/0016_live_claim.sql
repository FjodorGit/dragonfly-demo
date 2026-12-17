-- The claims that count: accepted, from the newest successful main reading of their document,
-- and from one copy of a filing (a 10-K can be stored at setup and again by fetching).
create view live_claim as
with reading as (
    select distinct on (e.document_id) e.id, e.document_id, d.company_id, d.filing_accession, d.filing_form
    from extraction e
    join extraction_run r on r.id = e.run_id and r.purpose = 'main'
    join document d on d.id = e.document_id
    where e.error is null
    order by e.document_id, e.id desc)
select c.id
from claim c
join reading x on x.id = c.extraction_id
where c.rejection is null
  and not exists (select 1 from reading o
                  where o.company_id = x.company_id and o.document_id < x.document_id
                    and o.filing_accession = x.filing_accession
                    and o.filing_form = x.filing_form);
