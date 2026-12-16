-- A resolved Google News lead becomes the publisher's lead. Its sighting keeps the Google link
-- in `via`, as for any link found through another page, so no separate table is needed.
with moved as (
    update lead l set url = r.url, site = split_part(r.url, '/', 3)
    from lead_resolution r
    where r.lead_id = l.id and r.url is not null
      and not exists (select 1 from lead o where o.url = r.url)
    returning l.id, l.url
)
update lead_sighting s set via = s.url, url = m.url from moved m where s.lead_id = m.id;

drop table lead_resolution;

-- One run can find an article through several links.
alter table lead_sighting drop constraint lead_sighting_lead_id_entry_run_id_key;
alter table lead_sighting add constraint lead_sighting_lead_run_via_key
    unique nulls not distinct (lead_id, entry_run_id, via);

create index lead_sighting_google_link on lead_sighting (via) where via like 'https://news.google.com/%';
