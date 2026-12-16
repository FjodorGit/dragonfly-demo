-- Ownership reports (Forms 3/4) name officers and directors; proxy statements name the pay peer group.
alter table document drop constraint document_kind_check;
alter table document add constraint document_kind_check
    check (kind in ('annual_report', 'ownership_report', 'proxy_statement'));

-- A company in the proxy's compensation peer group: a public peer, not necessarily a competitor.
alter table entity drop constraint entity_relation_check;
alter table entity add constraint entity_relation_check check (relation in
    ('product', 'subsidiary', 'parent', 'executive', 'board_member', 'founder', 'industry',
     'competitor', 'partner', 'segment', 'peer'));

alter table entity add column cik bigint;
