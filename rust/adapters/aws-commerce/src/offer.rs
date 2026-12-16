//! Read-only evidence for a host commit in a separate DynamoDB item.
use super::{A, ConditionCheck, Error, Head, Records, Result, Store};
use ubeeq_commerce::management::{Manager, review::OfferReview};

impl Store {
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
