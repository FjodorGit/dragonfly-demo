-- Every spelling seen for an entity, and the form news uses, which queries search for.
alter table entity
    add column aliases text[] not null default '{}',
    add column search_name text;
