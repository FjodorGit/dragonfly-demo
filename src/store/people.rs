//! People as one resolution sees them, and merging duplicates.

use domain::entity::Relation;
use domain::people::{Group, Person};

use super::{CompanyId, Store};

impl Store {
    /// Executives and board members with every spelling known for them.
    pub async fn people_to_resolve(&self, company: CompanyId) -> sqlx::Result<Vec<Person>> {
        let rows = sqlx::query!(
            r#"select id, relation, name, aliases, quote, description, origin, sitelinks from entity
             where company_id = $1 and relation in ('executive', 'board_member') order by id"#,
            company,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .filter_map(|r| {
                let mut aliases = r.aliases;
                aliases.extend(r.quote.filter(|q| !aliases.contains(q)));
                aliases.retain(|a| *a != r.name);
                Some(Person {
                    id: r.id,
                    relation: Relation::parse(&r.relation)?,
                    title: r.description,
                    name: r.name,
                    aliases,
                    origin: r.origin,
                    sitelinks: r.sitelinks as u32,
                })
            })
            .collect())
    }

    /// Per group: duplicates hand their queries, claims and filing to the kept entity and are
    /// deleted; the kept one gets every spelling and the search name.
    pub async fn apply_resolution(&self, groups: &[Group]) -> sqlx::Result<u64> {
        let mut tx = self.pool.begin().await?;
        let mut merged = 0;
        for g in groups {
            if !g.merge.is_empty() {
                sqlx::query!(
                    "update search_query set entity_id = $1 where entity_id = any($2)",
                    g.keep,
                    &g.merge
                )
                .execute(&mut *tx)
                .await?;
                sqlx::query!(
                    "update entity k set
                         document_id = m.document_id, quote = m.quote, description = coalesce(m.description, k.description)
                     from (select document_id, quote, description from entity
                           where id = any($2) and document_id is not null order by id desc limit 1) m
                     where k.id = $1 and k.document_id is null",
                    g.keep,
                    &g.merge,
                )
                .execute(&mut *tx)
                .await?;
                sqlx::query!(
                    "update claim set subject_entity = $1 where subject_entity = any($2)",
                    g.keep,
                    &g.merge
                )
                .execute(&mut *tx)
                .await?;
                merged += sqlx::query!("delete from entity where id = any($1)", &g.merge)
                    .execute(&mut *tx)
                    .await?
                    .rows_affected();
            }
            sqlx::query!(
                "update entity set aliases = $2, search_name = nullif($3, '') where id = $1",
                g.keep,
                &g.aliases,
                g.search_name,
            )
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(merged)
    }
}

#[cfg(test)]
mod tests {
    use sqlx::PgPool;

    use super::*;

    #[sqlx::test]
    async fn merge_moves_queries_and_filing_and_deletes_duplicates(pool: PgPool) {
        let store = Store::from_pool(pool.clone());
        let id = |sql: &'static str| {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, i64>(sql)
                    .fetch_one(&pool)
                    .await
                    .unwrap()
            }
        };
        id("insert into company (name) values ('X') returning id").await;
        let doc = id("insert into document (url, kind, content_hash, text) values ('u', 'ownership_report', 'h', 'x') returning id").await;
        let keep = id(
            "insert into entity (company_id, name, relation, sitelinks, origin)
                       values (1, 'Charlie Scharf', 'board_member', 12, 'wikidata') returning id",
        )
        .await;
        let dup = id("insert into entity (company_id, name, relation, quote, document_id, aliases, origin)
                      values (1, 'Charles W. Scharf', 'board_member', 'SCHARF CHARLES W', 1, '{SCHARF CHARLES W}', 'filing') returning id").await;
        let query = id(
            "insert into search_query (company_id, entity_id, entry_point, phrase)
                        values (1, 2, 'google_news', 'Charles W. Scharf') returning id",
        )
        .await;

        sqlx::raw_sql(
            "insert into extraction_run (company_id, model, purpose) values (1, 'm', 'main');
             insert into extraction (run_id, document_id, passage_method, passage_chars, rule_version)
             values (1, 1, 'whole', 1, 'v');
             insert into claim (extraction_id, document_id, company_id, statement, quote, claim_type,
                                subject_name, subject_entity, attributed_to, rule_version)
             values (1, 1, 1, 's', 'q', 'event', 'X', 2, 'X', 'v');",
        )
        .execute(&pool)
        .await
        .unwrap();

        let people = store.people_to_resolve(1).await.unwrap();
        assert_eq!(people[1].aliases, ["SCHARF CHARLES W"]);
        let group = Group {
            keep,
            merge: vec![dup],
            search_name: "Charlie Scharf".into(),
            aliases: vec![
                "Charles W. Scharf".into(),
                "Charlie Scharf".into(),
                "SCHARF CHARLES W".into(),
            ],
        };
        assert_eq!(store.apply_resolution(&[group]).await.unwrap(), 1);

        let (document, quote, aliases, search) =
            sqlx::query_as::<_, (Option<i64>, Option<String>, Vec<String>, Option<String>)>(
                "select document_id, quote, aliases, search_name from entity where id = $1",
            )
            .bind(keep)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(
            (document, quote.as_deref()),
            (Some(doc), Some("SCHARF CHARLES W"))
        );
        assert_eq!(aliases.len(), 3);
        assert_eq!(search.as_deref(), Some("Charlie Scharf"));
        let owner = sqlx::query_scalar::<_, Option<i64>>(
            "select entity_id from search_query where id = $1",
        )
        .bind(query)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(owner, Some(keep));
        let subject =
            sqlx::query_scalar::<_, Option<i64>>("select subject_entity from claim where id = 1")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(subject, Some(keep));
    }
}
