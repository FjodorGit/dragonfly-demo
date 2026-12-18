-- A figure we read at the wrong scale: the same digits as another, a thousand times larger,
-- with no scale word in its quote.
alter table figure_check drop constraint figure_check_standing_check;
alter table figure_check add constraint figure_check_standing_check
    check (standing in ('current', 'replaced', 'outweighed', 'disputed', 'misread'));
