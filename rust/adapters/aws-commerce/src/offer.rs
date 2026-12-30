//! Read-only evidence for a host commit in a separate DynamoDB item.
use super::{A, ConditionCheck, Error, Head, Records, Result, Store};
use serde_json::{Value, json};
use ubeeq_commerce::{
    Transaction,
    management::{Manager, review::OfferReview},
    mapping::Actor,
};

fn display_options(tx: &Records<'_>, owner: &str) -> Result<Vec<Value>> {
    if tx.state.borrow()["records"]
        .get("offer")
        .is_some_and(|rows| !rows.is_object())
    {
        return Err(Error::InvalidRecord);
    }
    tx.list("offer")?.into_iter().filter(|r| r["ownerId"]==owner && r["published"]==true)
        .map(|r|{
            if ["currency","title"].iter().any(|key| r[*key].as_str().is_none_or(|s|s.trim().is_empty()))
                || !matches!(r["amountMinor"].as_u64(),Some(0..=9_007_199_254_740_991))
                || !matches!(r["version"].as_u64(),Some(1..=9_007_199_254_740_991)){
                return Err(Error::InvalidRecord);
            }
            Ok(json!({"id": r["id"], "title": r["title"], "currency": r["currency"],
                "amountMinor":r["amountMinor"], "environment": r["environment"], "version":r["version"]}))
        }).collect()
}

impl Store {
    /// Read only the display fields for the authorized Creator's published
    /// versions. The caller must derive the actor and deployment from trusted
    /// host state and authorize this read, including the creator and cell.
    /// Include the condition with those access checks before returning the
    /// options. Neither an option nor its condition approves a purchase or
    /// publication. Use review_offer for a fresh eligibility check.
    pub async fn published_offer_options(
        &self,
        actor: Actor<'_>,
    ) -> Result<(Vec<Value>, ConditionCheck)> {
        if actor.deployment != self.deployment
            || actor.subject.trim().is_empty()
            || actor.owner.trim().is_empty()
        {
            return Err(Error::ForeignScope);
        }
        let (head, state) = self.load().await?;
        let tx = Records {
            deployment: &self.deployment,
            state: state.into(),
        };
        let options = display_options(&tx, actor.owner)?;
        // An empty, uninitialized store can change while the host reads
        // its other records. Bind absence to the same physical key.
        let condition = match head {
            Some(current) => self.review_condition(current)?,
            None => ConditionCheck::builder()
                .table_name(&self.table)
                .set_key(Some(self.key("HEAD")))
                .condition_expression("attribute_not_exists(#pk)")
                .expression_attribute_names("#pk", &self.pk)
                .build()
                .map_err(|_| Error::Storage)?,
        };
        Ok((options, condition))
    }

    /// Read the Creator's published version. Include the returned condition
    /// alongside the host's access checks and writes in one transaction.
    /// Discard the evidence on conflict and start over with fresh authority.
    /// A negative lookup never authorizes a write.
    pub async fn review_offer(
        &self,
        manager: &Manager<'_>,
        version: &str,
    ) -> Result<Option<(OfferReview, ConditionCheck)>> {
        let (head, state) = self.load().await?;
        let records = Records {
            deployment: &self.deployment,
            state: state.into(),
        };
        let Some(review) = manager.review_offer(&records, version)? else {
            return Ok(None);
        };
        let head = head.ok_or(Error::Storage)?;
        Ok(Some((review, self.review_condition(head)?)))
    }

    fn review_condition(&self, head: Head) -> Result<ConditionCheck> {
        ConditionCheck::builder()
            .table_name(&self.table)
            .set_key(Some(self.key("HEAD")))
            .condition_expression("#r = :r AND #p = :p AND #c = :c AND #n = :n")
            .expression_attribute_names("#r", "revision")
            .expression_attribute_names("#p", "prefix")
            .expression_attribute_names("#c", "checksum")
            .expression_attribute_names("#n", "parts")
            .expression_attribute_values(":r", A::N(head.revision.to_string()))
            .expression_attribute_values(":p", A::S(head.prefix))
            .expression_attribute_values(":c", A::S(head.checksum))
            .expression_attribute_values(":n", A::N(head.parts.to_string()))
            .build()
            .map_err(|_| Error::Storage)
    }
}

#[cfg(test)]
mod tests;
