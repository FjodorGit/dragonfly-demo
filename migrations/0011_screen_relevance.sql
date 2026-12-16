-- Screen version 2 rates relevance in percent: once per open question, and once in general
-- (what matters to an investor regardless of the questions; it counts with coverage).
alter table lead_screen add column general_relevance smallint
    constraint lead_screen_general_relevance_check check (general_relevance between 0 and 100);

create table lead_screen_question (
    screen_id   bigint not null references lead_screen,
    question_id bigint not null references question,
    relevance   smallint not null
                constraint lead_screen_question_relevance_check check (relevance between 0 and 100),
    primary key (screen_id, question_id)
);
