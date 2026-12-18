//! What the primer shows: the opening figures, each question's newest verdict, and the facts
//! behind it with every report of them.

use chrono::{DateTime, Utc};
use domain::claims::ClaimType;
use domain::tools::max_age;
use serde::Serialize;
use serde_json::Value;

use super::{CompanyId, Store, others_forms};
use crate::agents::pick_headline::TASK as HEADLINE;
use crate::agents::write_overview::TASK as OVERVIEW;

pub struct HeadlineClaim {
    pub id: i64,
    pub statement: String,
    pub quote: String,
    pub attributed_to: String,
    pub value: f64,
    pub scale: Option<String>,
    pub unit: Option<String>,
    pub period: Option<String>,
    /// The filing form, or else the site.
    pub source: String,
    pub published: Option<DateTime<Utc>>,
}

#[derive(Serialize)]
pub struct CompanyLink {
    pub id: CompanyId,
    pub name: String,
    pub ticker: Option<String>,
}

#[derive(Serialize)]
pub struct Reading {
    pub documents: i64,
    pub sites: i64,
    pub claims: i64,
    pub newest: Option<DateTime<Utc>>,
}

/// Something a filing names about the business itself, with the passage that names it.
#[derive(Serialize)]
pub struct Named {
    pub id: i64,
    pub relation: String,
    pub name: String,
    pub detail: Option<String>,
    pub quote: String,
    pub url: Option<String>,
    pub form: Option<String>,
    pub published: Option<DateTime<Utc>>,
}
/// A passage of the latest annual report under a short subject.
#[derive(Serialize)]
pub struct BusinessNote {
    pub id: i64,
    pub kind: String,
    pub subject: String,
    pub quote: String,
    pub url: String,
    pub form: Option<String>,
    pub published: Option<DateTime<Utc>>,
}

pub struct QuestionVerdict {
    pub id: i64,
    pub text: String,
    /// `user` or `model`.
    pub origin: String,
    pub reason: Option<String>,
    pub verdict: Option<Value>,
    pub status: Option<String>,
    pub answered_at: Option<DateTime<Utc>>,
}

/// One report of a fact.
#[derive(Serialize)]
pub struct Report {
    pub id: i64,
    /// A claim not grouped yet is a fact of its own.
    pub fact: i64,
    #[serde(skip)]
    pub fact_statement: String,
    pub own_report: bool,
    pub statement: String,
    pub quote: String,
    pub attributed_to: String,
    pub value: Option<f64>,
    pub scale: Option<String>,
    pub unit: Option<String>,
    pub site: String,
    pub publisher: Option<String>,
    pub form: Option<String>,
    pub title: Option<String>,
    pub url: String,
    pub published: Option<DateTime<Utc>>,
}

fn headline_cutoff() -> DateTime<Utc> {
    Utc::now() - max_age(ClaimType::Result)
}

impl Store {
    /// Reported figures and guidance from main readings, most important documents first, at most
    /// `per_document` from one.
    pub async fn headline_candidates(
        &self,
        company: CompanyId,
        max: i64,
        per_document: i64,
    ) -> sqlx::Result<Vec<HeadlineClaim>> {
        sqlx::query_as!(
            HeadlineClaim,
            r#"select id as "id!", statement as "statement!", quote as "quote!",
                      attributed_to as "attributed_to!",
                      value as "value!", scale, unit, period, source as "source!", published
               from (select c.id, c.statement, c.quote, c.attributed_to,
                            c.value::float8 as value, c.scale, c.unit, c.period,
                            coalesce(l.filing_form, d.filing_form, s.site, d.kind) as source,
                            d.published_at as published, e.general_relevance,
                            row_number() over (partition by c.document_id order by c.id) as n
                     from claim c
                     join live_claim using (id)
                     join extraction e on e.id = c.extraction_id
                     join document d on d.id = c.document_id
                     left join lead l on l.id = d.lead_id
                     left join source s on s.id = d.source_id
                     where c.company_id = $1 and c.value is not null
                       and c.claim_type in ('result', 'guidance') and d.published_at >= $4
                       and not exists (select 1 from current_figure_check k
                                       where k.claim_id = c.id and k.standing <> 'current')) x
               where n <= $3
               order by general_relevance desc nulls last, id
               limit $2"#,
            company,
            max,
            per_document,
            headline_cutoff(),
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn company_links(&self) -> sqlx::Result<Vec<CompanyLink>> {
        sqlx::query_as!(
            CompanyLink,
            "select id, name, tickers[1] as ticker from company order by name"
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn reading(&self, company: CompanyId) -> sqlx::Result<Reading> {
        sqlx::query_as!(
            Reading,
            r#"select count(distinct d.id) as "documents!",
                      count(distinct coalesce(s.site, substring(d.url from '://(?:www\.)?([^/:]+)'), d.url)) as "sites!",
                      count(*) as "claims!", max(c.created_at) as newest
               from claim c
               join live_claim using (id)
               join document d on d.id = c.document_id
               left join source s on s.id = d.source_id
               where c.company_id = $1"#,
            company
        )
        .fetch_one(&self.pool)
        .await
    }

    /// Segments, products, executives, competitors, partners and peers that a filing names, in the order they
    /// were extracted; those without a quote are left out.
    pub async fn business(&self, company: CompanyId) -> sqlx::Result<Vec<Named>> {
        sqlx::query_as!(
            Named,
            r#"select e.id, e.relation, e.name, e.description as detail, e.quote as "quote!",
                      d.url as "url?", d.filing_form as form, d.published_at as published
               from entity e
               left join document d on d.id = e.document_id
               where e.company_id = $1 and e.quote is not null
                 and e.relation in ('segment', 'product', 'executive', 'competitor', 'partner', 'peer')
               order by e.id"#,
            company
        )
        .fetch_all(&self.pool)
        .await
    }

    /// How the company earns, whom it competes with and what could hurt it, in the report's order.
    pub async fn business_notes(&self, company: CompanyId) -> sqlx::Result<Vec<BusinessNote>> {
        sqlx::query_as!(
            BusinessNote,
            r#"select n.id, n.kind, n.subject, n.quote, d.url, d.filing_form as form, d.published_at as published
               from business_note n
               join document d on d.id = n.document_id
               where n.company_id = $1
               order by n.position"#,
            company
        )
        .fetch_all(&self.pool)
        .await
    }

    /// The inputs of the newest decision of this kind and rule, to skip a run that would repeat it.
    pub async fn last_inputs(
        &self,
        company: CompanyId,
        kind: &str,
        rule_version: &str,
    ) -> sqlx::Result<Option<Value>> {
        sqlx::query_scalar!(
            r#"select inputs from decision
               where company_id = $1 and kind = $2 and rule_version = $3
               order by id desc limit 1"#,
            company,
            kind,
            rule_version,
        )
        .fetch_optional(&self.pool)
        .await
    }

    /// The sentences of the newest overview that kept any.
    pub async fn overview(&self, company: CompanyId) -> sqlx::Result<Option<Value>> {
        sqlx::query_scalar!(
            r#"select outcome->'sentences' as "sentences!" from decision
               where company_id = $1 and kind = $2 and jsonb_array_length(outcome->'sentences') > 0
               order by id desc limit 1"#,
            company,
            OVERVIEW,
        )
        .fetch_optional(&self.pool)
        .await
    }

    /// Only still-current picks from the newest successful decision, in their original order.
    pub async fn figures(&self, company: CompanyId) -> sqlx::Result<Option<Value>> {
        sqlx::query_scalar!(
            r#"with latest as (
                 select outcome->'picks' as picks from decision
                 where company_id = $1 and kind = $2 and jsonb_array_length(outcome->'picks') > 0
                 order by id desc limit 1)
               select jsonb_agg(pick order by n) as "picks?"
               from latest cross join lateral jsonb_array_elements(picks) with ordinality as p(pick, n)
               join claim c on c.id = (pick->>'claim_id')::bigint and c.company_id = $1
               join live_claim using (id)
               join document d on d.id = c.document_id
               where d.published_at >= $3 and not exists (
                   select 1 from current_figure_check k where k.claim_id = c.id and k.standing <> 'current')"#,
            company,
            HEADLINE,
            headline_cutoff(),
        )
        .fetch_one(&self.pool)
        .await
    }

    /// A failed analysis does not hide a verdict, but withdrawn evidence does.
    pub async fn question_verdicts(
        &self,
        company: CompanyId,
    ) -> sqlx::Result<Vec<QuestionVerdict>> {
        sqlx::query_as!(
            QuestionVerdict,
            r#"select q.id, q.text, q.origin, q.reason, a.verdict as "verdict?",
                      a.status as "status?", a.created_at as "answered_at?"
               from question q
               left join lateral (select * from analysis a
                                  where a.question_id = q.id and a.verdict is not null
                                    and a.subquestion_ids = (select array_agg(s.id order by s.position)
                                                             from subquestion s
                                                             where s.question_id = q.id and s.active)
                                  order by a.id desc limit 1) a on not exists (
                   select 1 from analysis_citation ac
                   left join live_claim l on l.id = ac.claim_id
                   left join current_figure_check k on k.claim_id = ac.claim_id
                   where ac.analysis_id = a.id and (l.id is null or
                          (k.standing <> 'current' and k.standing_since > a.created_at)))
               where q.company_id = $1 and q.active
               order by q.id"#,
            company
        )
        .fetch_all(&self.pool)
        .await
    }

    /// The facts that help answer each open question, as (question, fact).
    pub async fn question_facts(&self, company: CompanyId) -> sqlx::Result<Vec<(i64, i64)>> {
        let rows = sqlx::query!(
            r#"select distinct s.question_id, coalesce(cf.fact_id, -sc.claim_id) as "fact!"
               from subquestion_claim sc
               join subquestion s on s.id = sc.subquestion_id
               join question q on q.id = s.question_id and q.active
               left join claim_fact cf on cf.claim_id = sc.claim_id
               where q.company_id = $1"#,
            company,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|r| (r.question_id, r.fact)).collect())
    }

    /// Every live claim that reports one of the facts or the same fact as a
    /// cited claim; the company's own reports first, then the oldest.
    pub async fn reports(&self, facts: &[i64], cited: &[i64]) -> sqlx::Result<Vec<Report>> {
        sqlx::query_as!(
            Report,
            r#"with wanted as (
                 select unnest($1::bigint[]) as fact
                 union
                 select coalesce(cf.fact_id, -i.id)
                 from unnest($2::bigint[]) as i(id) left join claim_fact cf on cf.claim_id = i.id)
               select c.id, w.fact as "fact!", coalesce(f.statement, c.statement) as "fact_statement!",
                      coalesce(l.filing_cik = co.cik and regexp_replace(l.filing_form, '/A$', '') <> all($3),
                               d.kind in ('annual_report', 'proxy_statement')) as "own_report!",
                      c.statement, c.quote, c.attributed_to, c.value::float8 as value,
                      c.scale, c.unit,
                      coalesce(s.site, substring(d.url from '://(?:www\.)?([^/:]+)'), d.url) as "site!",
                      l.publisher as "publisher?",
                      coalesce(l.filing_form, d.filing_form) as form, d.title, d.url,
                      d.published_at as published
               from claim c
               left join claim_fact cf on cf.claim_id = c.id
               join wanted w on w.fact = coalesce(cf.fact_id, -c.id)
               left join fact f on f.id = cf.fact_id
               join document d on d.id = c.document_id
               join company co on co.id = c.company_id
               left join lead l on l.id = d.lead_id
               left join source s on s.id = d.source_id
               join live_claim v on v.id = c.id
               order by 4 desc, d.published_at nulls last, c.id"#,
            facts,
            cited,
            &others_forms(),
        )
        .fetch_all(&self.pool)
        .await
    }
}

#[cfg(test)]
mod tests {
    use sqlx::PgPool;

    use super::*;

    #[sqlx::test]
    async fn headline_picks_must_still_be_current(pool: PgPool) {
        let store = Store::from_pool(pool.clone());
        sqlx::raw_sql("insert into company (name) values ('X');
            insert into document (company_id, url, kind, content_hash, text, published_at)
            select 1, 'https://a.com/' || n, 'article', 'h', 'x',
                   now() - case when n = 1 then interval '1 year' else interval '1 day' end
            from generate_series(1, 4) n;
            insert into extraction_run (company_id, model, purpose) values (1, 'm', 'main');
            insert into extraction (run_id, document_id, passage_method, passage_chars, rule_version)
            select 1, n, 'whole', 1, 'v' from generate_series(1, 4) n;
            insert into claim (extraction_id, document_id, company_id, statement, quote, claim_type,
                               subject_name, attributed_to, rule_version, value)
            select n, n, 1, 's', 'q', 'result', 'X', 'X', 'v', n from generate_series(1, 4) n;
            insert into model_call (task, model, request, started_at) values ('t', 'm', '{}', now());
            insert into disputed_quantity (company_id, name, model_call_id) values (1, 'q', 1);
            insert into figure_check (claim_id, quantity_id, standing, low, high, model_call_id, rule_version)
            values (2, 1, 'disputed', 1, 1, 1, 'v');
            insert into extraction (run_id, document_id, passage_method, passage_chars, rule_version)
            values (1, 3, 'whole', 1, 'v');")
            .execute(&pool).await.unwrap();
        let picks =
            serde_json::json!([{"claim_id":1}, {"claim_id":2}, {"claim_id":3}, {"claim_id":4}]);
        store
            .save_decision(&crate::store::model::DecisionLog {
                kind: HEADLINE,
                company: Some(1),
                model_call: Some(1),
                inputs: serde_json::json!({"claim_ids":[1,2,3,4]}),
                outcome: serde_json::json!({"picks": picks}),
                reason: None,
                rule_version: domain::headline::RULE_VERSION,
            })
            .await
            .unwrap();
        assert_eq!(store.headline_candidates(1, 1, 1).await.unwrap()[0].id, 4);
        assert_eq!(
            store.figures(1).await.unwrap(),
            Some(serde_json::json!([{"claim_id":4}]))
        );
    }

    #[sqlx::test]
    async fn a_fact_comes_with_every_report_of_it(pool: PgPool) {
        sqlx::raw_sql(
            "insert into company (name) values ('X');
             insert into question (company_id, text, origin) values (1, 'A and B?', 'user');
             insert into model_call (task, model, request, started_at) values ('t', 'm', '{}', now());
             insert into subquestion (question_id, position, text, model_call_id, rule_version)
             values (1, 1, 'A?', 1, 'v'), (1, 2, 'B?', 1, 'v');
             insert into document (company_id, url, kind, content_hash, text) values
                 (1, 'https://www.a.com/1', 'article', 'h', 'x'), (1, 'https://b.com/2', 'article', 'i', 'y');
             insert into extraction_run (company_id, model, purpose) values (1, 'm', 'main');
             insert into extraction (run_id, document_id, passage_method, passage_chars, rule_version)
             values (1, 1, 'whole', 1, 'v'), (1, 2, 'whole', 1, 'v');
             insert into claim (extraction_id, document_id, company_id, statement, quote, claim_type,
                                subject_name, attributed_to, rule_version)
             values (1, 1, 1, 'one', 'q', 'event', 'X', 'X', 'v'),
                    (2, 2, 1, 'one again', 'q', 'event', 'X', 'X', 'v'),
                    (2, 2, 1, 'alone', 'q', 'event', 'X', 'X', 'v');
             insert into fact (company_id, statement) values (1, 'one');
             insert into claim_fact (claim_id, fact_id, origin, rule_version)
             values (1, 1, 'X', 'v'), (2, 1, 'X', 'v');
             insert into claim_subquestion (claim_id, subquestion_id, helps, model_call_id, rule_version)
             values (1, 1, true, 1, 'v'), (1, 2, true, 1, 'v');",
        )
        .execute(&pool)
        .await
        .unwrap();
        let store = Store::from_pool(pool);
        assert_eq!(store.question_facts(1).await.unwrap(), [(1, 1)]);
        assert_eq!(store.reading(1).await.unwrap().sites, 2);

        let reports = store.reports(&[1], &[3]).await.unwrap();
        let seen: Vec<_> = reports
            .iter()
            .map(|r| (r.id, r.fact, r.fact_statement.as_str(), r.site.as_str()))
            .collect();
        assert_eq!(
            seen,
            [
                (1, 1, "one", "a.com"),
                (2, 1, "one", "b.com"),
                (3, -3, "alone", "b.com")
            ]
        );
    }
}
