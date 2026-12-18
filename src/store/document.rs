//! Fetched documents and the entities extracted from them.

use chrono::{DateTime, Utc};
use domain::entity::Relation;
use domain::filing_profile::{FilingEntity, Note};
use domain::plan::Known;

use super::{CompanyId, Store};

pub type DocumentId = i64;

pub struct NewDocument<'a> {
    pub company: Option<CompanyId>,
    pub url: &'a str,
    pub kind: &'a str,
    pub title: Option<&'a str>,
    pub published_at: Option<DateTime<Utc>>,
    pub filing_accession: Option<&'a str>,
    pub filing_form: Option<&'a str>,
    pub text: &'a str,
}

impl Store {
    /// Stores a document once per URL; a known URL returns the existing id unchanged.
    pub async fn save_document(&self, d: &NewDocument<'_>) -> sqlx::Result<DocumentId> {
        let inserted = sqlx::query_scalar!(
            "insert into document (company_id, url, kind, title, published_at, filing_accession, filing_form,
                                   content_hash, text)
             values ($1, $2, $3, $4, $5, $6, $7, encode(sha256(convert_to($8, 'UTF8')), 'hex'), $8)
             on conflict (url) do nothing returning id",
            d.company,
            d.url,
            d.kind,
            d.title,
            d.published_at,
            d.filing_accession,
            d.filing_form,
            d.text,
        )
        .fetch_optional(&self.pool)
        .await?;
        match inserted {
            Some(id) => Ok(id),
            None => {
                sqlx::query_scalar!("select id from document where url = $1", d.url)
                    .fetch_one(&self.pool)
                    .await
            }
        }
    }

    /// Adds entities named in a document. The filing is the better source: an entity already
    /// known, from Wikidata or a model, takes its quote, source and detail, and keeps its origin.
    pub async fn add_filing_entities(
        &self,
        company: CompanyId,
        document: DocumentId,
        entities: &[FilingEntity],
    ) -> sqlx::Result<u64> {
        let mut tx = self.pool.begin().await?;
        let mut added = 0;
        for e in entities {
            let inserted = sqlx::query_scalar!(
                r#"insert into entity (company_id, name, relation, description, quote, document_id, origin)
                 values ($1, $2, $3, $4, $5, $6, 'filing')
                 on conflict (company_id, relation, name) do update set
                     quote = excluded.quote,
                     document_id = excluded.document_id,
                     description = coalesce(excluded.description, entity.description)
                 returning (xmax = 0) as "inserted!""#,
                company,
                e.name,
                e.relation.as_str(),
                e.detail,
                e.quote,
                document,
            )
            .fetch_one(&mut *tx)
            .await?;
            added += u64::from(inserted);
        }
        tx.commit().await?;
        Ok(added)
    }

    /// Replaces what an earlier report said with what this one says, in its order.
    pub async fn replace_business_notes(
        &self,
        company: CompanyId,
        document: DocumentId,
        notes: &[Note],
    ) -> sqlx::Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query!("delete from business_note where company_id = $1", company)
            .execute(&mut *tx)
            .await?;
        for (position, n) in notes.iter().enumerate() {
            sqlx::query!(
                "insert into business_note (company_id, document_id, kind, subject, quote, position)
                 values ($1, $2, $3, $4, $5, $6)",
                company,
                document,
                n.kind.as_str(),
                n.subject,
                n.quote,
                position as i32,
            )
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await
    }

    /// Executives and board members already stored, for matching people by name.
    pub async fn people(&self, company: CompanyId) -> sqlx::Result<Vec<(i64, String)>> {
        let rows = sqlx::query!(
            "select id, name from entity
             where company_id = $1 and relation in ('executive', 'board_member') order by id",
            company,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|r| (r.id, r.name)).collect())
    }

    /// Records a person's newest ownership report: on a matched entity (any origin) or as a
    /// new one. The title replaces the description, since the newest report wins.
    pub async fn save_person(&self, p: &Person<'_>) -> sqlx::Result<i64> {
        match p.matched {
            Some(id) => {
                sqlx::query!(
                    "update entity set description = coalesce($2, description), quote = $3, document_id = $4,
                         aliases = case when $3 = any(aliases) then aliases else aliases || $3 end
                     where id = $1",
                    id,
                    p.title,
                    p.name_as_filed,
                    p.document,
                )
                .execute(&self.pool)
                .await?;
                Ok(id)
            }
            None => {
                sqlx::query_scalar!(
                    "insert into entity (company_id, name, relation, description, quote, document_id, aliases, origin)
                     values ($1, $2, $3, $4, $5, $6, array[$5], 'filing')
                     on conflict (company_id, relation, name) do update set
                         description = coalesce(excluded.description, entity.description),
                         quote = excluded.quote, document_id = excluded.document_id,
                         aliases = case when excluded.quote = any(entity.aliases) then entity.aliases
                                   else entity.aliases || excluded.quote end
                     returning id",
                    p.company,
                    p.name,
                    p.relation.as_str(),
                    p.title,
                    p.name_as_filed,
                    p.document,
                )
                .fetch_one(&self.pool)
                .await
            }
        }
    }

    /// Stores the peer group, in the given order.
    pub async fn save_peers(
        &self,
        company: CompanyId,
        document: DocumentId,
        peers: &[NewPeer<'_>],
    ) -> sqlx::Result<u64> {
        let mut tx = self.pool.begin().await?;
        let mut added = 0;
        for p in peers {
            let inserted = sqlx::query_scalar!(
                r#"insert into entity (company_id, name, relation, description, quote, document_id, cik, origin)
                 values ($1, $2, 'peer', $3, $2, $4, $5, 'filing')
                 on conflict (company_id, relation, name) do update set
                     description = excluded.description, document_id = excluded.document_id, cik = excluded.cik
                 returning (xmax = 0) as "inserted!""#,
                company,
                p.name,
                p.registrant,
                document,
                p.cik,
            )
            .fetch_one(&mut *tx)
            .await?;
            added += u64::from(inserted);
        }
        tx.commit().await?;
        Ok(added)
    }

    /// Every related entity, for the default ranking. Ties keep insertion order.
    pub async fn known(&self, company: CompanyId) -> sqlx::Result<Vec<Known>> {
        let rows = sqlx::query!(
            r#"select relation, name, sitelinks, description, search_name, document_id is not null as "from_filing!"
             from entity where company_id = $1 order by id"#,
            company,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .filter_map(|r| {
                let relation = Relation::parse(&r.relation)?;
                Some(Known {
                    relation,
                    name: r.name,
                    sitelinks: r.sitelinks as u32,
                    title: r.description.filter(|_| relation == Relation::Executive),
                    from_filing: r.from_filing,
                    search_name: r.search_name,
                })
            })
            .collect())
    }
}

pub struct Person<'a> {
    pub company: CompanyId,
    /// An existing entity for the same person, if any.
    pub matched: Option<i64>,
    pub relation: Relation,
    pub name: &'a str,
    pub name_as_filed: &'a str,
    pub title: Option<&'a str>,
    pub document: DocumentId,
}

pub struct NewPeer<'a> {
    /// As written in the proxy statement.
    pub name: &'a str,
    /// The matched registrant's name in the SEC ticker list.
    pub registrant: &'a str,
    pub cik: i64,
}

#[cfg(test)]
mod tests {
    use domain::entity::Relation;
    use sqlx::PgPool;

    use super::*;

    fn doc(text: &str) -> NewDocument<'_> {
        NewDocument {
            company: None,
            url: "https://www.sec.gov/Archives/edgar/data/1/2/x.htm",
            kind: "annual_report",
            title: None,
            published_at: None,
            filing_accession: None,
            filing_form: Some("10-K"),
            text,
        }
    }

    #[sqlx::test]
    async fn documents_are_stored_once_with_a_hash(pool: PgPool) {
        let store = Store::from_pool(pool.clone());
        let a = store.save_document(&doc("first")).await.unwrap();
        let b = store.save_document(&doc("changed")).await.unwrap();
        assert_eq!(a, b);
        let (text, hash) =
            sqlx::query_as::<_, (String, String)>("select text, content_hash from document")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(text, "first");
        assert_eq!(hash.len(), 64);
    }

    #[sqlx::test]
    async fn filing_entities_override_wikidata_but_keep_origin(pool: PgPool) {
        let store = Store::from_pool(pool.clone());
        let company =
            sqlx::query_scalar::<_, i64>("insert into company (name) values ('X') returning id")
                .fetch_one(&pool)
                .await
                .unwrap();
        sqlx::query("insert into entity (company_id, name, relation, description, quote, origin) values ($1, 'Azure', 'product', 'cloud platform', 'Azure!', 'wikidata')")
            .bind(company)
            .execute(&pool)
            .await
            .unwrap();
        let d = store.save_document(&doc("t")).await.unwrap();
        let e = |name: &str| FilingEntity {
            relation: Relation::Product,
            name: name.into(),
            detail: Some("Intelligent Cloud".into()),
            quote: format!("{name} is ours"),
        };
        assert_eq!(
            store
                .add_filing_entities(company, d, &[e("Azure"), e("Copilot")])
                .await
                .unwrap(),
            1
        );
        let rows = sqlx::query_as::<_, (String, String, Option<String>, Option<String>)>(
            "select name, origin, quote, description from entity order by name",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            rows[0],
            (
                "Azure".into(),
                "wikidata".into(),
                Some("Azure is ours".into()),
                Some("Intelligent Cloud".into())
            )
        );
        assert_eq!(rows[1].1, "filing");
    }

    #[sqlx::test]
    async fn people_join_known_entities_and_mark_them_filed(pool: PgPool) {
        let store = Store::from_pool(pool.clone());
        let company =
            sqlx::query_scalar::<_, i64>("insert into company (name) values ('X') returning id")
                .fetch_one(&pool)
                .await
                .unwrap();
        let cook = sqlx::query_scalar::<_, i64>(
            "insert into entity (company_id, name, relation, description, sitelinks, origin)
             values ($1, 'Tim Cook', 'executive', 'American business executive', 80, 'wikidata') returning id",
        )
        .bind(company)
        .fetch_one(&pool)
        .await
        .unwrap();
        let d = store.save_document(&doc("<xml/>")).await.unwrap();
        let person = |matched, name, title| Person {
            company,
            matched,
            relation: Relation::Executive,
            name,
            name_as_filed: "AS FILED",
            title,
            document: d,
        };
        assert_eq!(
            store
                .save_person(&person(
                    Some(cook),
                    "Timothy D. Cook",
                    Some("Executive Chair")
                ))
                .await
                .unwrap(),
            cook
        );
        let ternus = store
            .save_person(&person(None, "John Ternus", Some("CEO")))
            .await
            .unwrap();
        assert_eq!(
            store
                .save_person(&person(None, "John Ternus", None))
                .await
                .unwrap(),
            ternus
        );
        store
            .save_peers(
                company,
                d,
                &[NewPeer {
                    name: "Alphabet",
                    registrant: "Alphabet Inc.",
                    cik: 1652044,
                }],
            )
            .await
            .unwrap();

        let known = store.known(company).await.unwrap();
        let get = |n: &str| known.iter().find(|k| k.name == n).unwrap();
        assert_eq!(get("Tim Cook").title.as_deref(), Some("Executive Chair"));
        assert!(get("Tim Cook").from_filing);
        assert_eq!(get("John Ternus").title.as_deref(), Some("CEO"));
        assert_eq!(get("Alphabet").relation, Relation::Peer);
        assert_eq!(get("Alphabet").title, None);
    }
}
