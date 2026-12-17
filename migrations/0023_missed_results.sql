-- What a search left out: a cap reached, or a time range the source no longer covers.
alter table entry_run add column missed text;
