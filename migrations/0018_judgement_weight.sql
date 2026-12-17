-- Whether a claim shows the hypothesis's outcome itself or an early sign of it; null before judge/2.
alter table judgement_hypothesis
    add column weight text constraint judgement_hypothesis_weight_check check (weight in ('direct', 'indirect'));
