-- Screen version 3: from a headline the model only decides what to follow. It names the open
-- questions a lead is worth reading for (`question_ids`) and whether it is general news worth
-- reading regardless (`general`). Scores come from reading the article.
alter table lead_screen add column general boolean;

-- What a reading found the article itself to be worth, 0 to 100: per open question and in general.
alter table extraction
    add column general_relevance smallint
        constraint extraction_general_relevance_check check (general_relevance between 0 and 100),
    add column general_reason text;

create table extraction_question (
    extraction_id bigint not null references extraction,
    question_id   bigint not null references question,
    relevance     smallint not null
                  constraint extraction_question_relevance_check check (relevance between 0 and 100),
    reason        text not null,
    primary key (extraction_id, question_id)
);
