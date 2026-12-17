-- A claim is for or against a hypothesis and has no side on a question. What earlier readings
-- and analyses said stays in model_call and analysis.verdict.
drop table claim_question;
drop table analysis_citation;

create table analysis_citation (
    analysis_id   bigint not null references analysis,
    claim_id      bigint not null references claim,
    hypothesis_id bigint references hypothesis,
    side          text not null constraint analysis_citation_side_check
                      check (side in ('balance', 'for', 'against')),
    constraint analysis_citation_hypothesis_check check ((side = 'balance') = (hypothesis_id is null)),
    constraint analysis_citation_key unique nulls not distinct (analysis_id, claim_id, hypothesis_id, side)
);

-- The breakdown whose hypotheses the verdict argues.
alter table analysis add column breakdown_id bigint references breakdown;

-- The side live claims take on the hypotheses of each company's newest breakdown.
create view claim_side as
select j.claim_id, jh.hypothesis_id, jh.side, jh.weight, jh.reason
from judgement j
join judgement_run r on r.id = j.run_id and r.purpose = 'main'
join breakdown b on b.id = r.breakdown_id
join judgement_hypothesis jh on jh.judgement_id = j.id
join live_claim l on l.id = j.claim_id
where b.id = (select max(n.id) from breakdown n where n.company_id = b.company_id);
