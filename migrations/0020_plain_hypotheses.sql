-- Hypotheses are extracted from the questions without judging them: no worry, no effect on one,
-- no examples of evidence. Earlier answers stay in model_call.
drop table question_worry;
alter table hypothesis drop column evidence_for, drop column evidence_against;
alter table hypothesis_question drop column effect;
