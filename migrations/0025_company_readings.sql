-- A URL is fetched once, but each company reads it against its own questions.
create or replace view live_claim as
with reading as (
    select distinct on (e.document_id, r.company_id)
           e.id, e.document_id, r.company_id, d.filing_accession, d.filing_form
    from extraction e
    join extraction_run r on r.id = e.run_id and r.purpose = 'main'
    join document d on d.id = e.document_id
    where e.error is null
    order by e.document_id, r.company_id, e.id desc)
select c.id
from claim c
join reading x on x.id = c.extraction_id and x.company_id = c.company_id
where c.rejection is null
  and not exists (select 1 from reading o
                  where o.company_id = x.company_id and o.document_id < x.document_id
                    and o.filing_accession = x.filing_accession
                    and o.filing_form = x.filing_form);
