//! Turning a lead that links to Google News into the publisher's lead.

use domain::canonical::canonical;
use domain::lead::site_of;
use url::Url;

use super::Store;
use super::screen::LeadId;

impl Store {
    /// The lead gets the publisher's URL and its sightings keep the Google link in `via`.
    /// When the article is already a lead, everything known about this one moves there.
    pub async fn resolve_lead(&self, lead: LeadId, url: &Url) -> sqlx::Result<LeadId> {
        let key = canonical(url);
        let mut tx = self.pool.begin().await?;
        sqlx::query!(
            "update lead_sighting set via = url, url = $2 where lead_id = $1",
            lead,
            url.as_str(),
        )
        .execute(&mut *tx)
        .await?;
        let existing = sqlx::query_scalar!(
            "select id from lead where url = $1 and id <> $2 for update",
            key.as_str(),
            lead,
        )
        .fetch_optional(&mut *tx)
        .await?;
        let Some(target) = existing else {
            sqlx::query!(
                "update lead set url = $2, site = $3 where id = $1",
                lead,
                key.as_str(),
                site_of(&key),
            )
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            return Ok(lead);
        };
        sqlx::query!(
            "with a as (update lead_sighting set lead_id = $2 where lead_id = $1),
                  b as (update lead_screen set lead_id = $2 where lead_id = $1),
                  c as (update lead_story set lead_id = $2 where lead_id = $1),
                  d as (update fetch_attempt set lead_id = $2 where lead_id = $1),
                  e as (update document set lead_id = $2 where lead_id = $1)
             update source set discovered_via_lead = $2 where discovered_via_lead = $1",
            lead,
            target,
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query!("delete from lead where id = $1", lead)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(target)
    }
}
