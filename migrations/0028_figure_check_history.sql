-- Figure checks are appended: a recheck is a new row that supersedes the claim's previous one.
alter table figure_check drop constraint figure_check_pkey;
alter table figure_check add column id bigint generated always as identity primary key;
alter table figure_check add column supersedes_id bigint unique references figure_check;
alter table figure_check add column checked_at timestamptz;
update figure_check k set checked_at = m.started_at from model_call m where m.id = k.model_call_id;
alter table figure_check alter column checked_at set not null, alter column checked_at set default now();

-- One chain per claim.
create unique index figure_check_first on figure_check (claim_id) where supersedes_id is null;
create index figure_check_claim on figure_check (claim_id);

create view current_figure_check as
select k.* from figure_check k
where not exists (select 1 from figure_check n where n.supersedes_id = k.id);

-- The checks as they stood at a moment.
create function figure_check_at(at timestamptz) returns setof figure_check
language sql stable as $$
    select k.* from figure_check k
    where k.checked_at <= at
      and not exists (select 1 from figure_check n where n.supersedes_id = k.id and n.checked_at <= at)
$$;
