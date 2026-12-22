//! A forum post is one publication even when delivered in multiple messages.
//! Require every batch, and reject ambiguous or superseded deliveries.
use super::*;
use crate::evaluate;

pub(super) fn binding(destination: &Value) -> Result<Value> {
    let preferred = |key: &str| match destination.get(key).filter(|v| !v.is_null()) {
        Some(value) => identity(value.as_str().ok_or(InvalidInput)?),
        None => field(destination, "communityInstallationId"),
    };
    Ok(
        json!({"provider":"discord","accountId":preferred("remoteGuildId")?,
        "connectionId":preferred("discordBotConnectionId")?,"targetId":field(destination,"remoteChannelId")?,
        "postType":"forum"}),
    )
}
fn messages(row: &Value) -> Option<&[Value]> {
    let batches = row["discordPublication"]["batches"].as_array()?;
    (row["status"] == "sent"
        && row["remoteUrl"].as_str().is_some_and(|s| !s.is_empty())
        && !batches.is_empty()
        && batches
            .iter()
            .all(|b| b["status"] == "sent" && field(b, "messageId").is_ok()))
    .then_some(batches.as_slice())
}

impl Copy<'_> {
    /// Resolve only destinations currently bound to the source collection.
    /// The host must check the workspace installation before supplying one.
    pub fn forum_destination(&self, destination: &Value) -> Result<bool> {
        if self.expected["kind"] != "collection_forum" {
            return Err(InvalidInput);
        }
        Ok(destination["creatorIdentityId"] == self.scope.creator
            && destination
                .get("tenantId")
                .is_none_or(|v| v == self.scope.tenant)
            && destination.get("provider").is_none_or(|v| v == "discord")
            && destination["channelType"] == 15
            && destination["status"] == "active"
            && destination_key(&binding(destination)?)?
                == destination_key(&self.expected["target"])?)
    }

    fn matches(&self, destination: &Value, row: &Value) -> Result<bool> {
        let snapshot = &row["discordPublication"];
        let forum = &snapshot["forum"];
        if row["communityDestinationId"] != destination["communityDestinationId"]
            || !row["forumReplacement"].is_null() && row["forumReplacement"] != false
            || row["remoteLifecycle"]["state"] == "removed"
            || snapshot["sourceCollectionId"] != self.scope.collection
            || forum["channelId"] != destination["remoteChannelId"]
            || forum["channelType"] != 15
        {
            return Ok(false);
        }
        for (key, expected) in [
            ("tenantId", self.scope.tenant),
            ("creatorId", self.scope.creator),
            ("creatorIdentityId", self.scope.creator),
        ] {
            if row.get(key).is_some_and(|s| s != expected) {
                return Err(InvalidInput);
            }
        }
        let retained = |name: &str, default: &str| {
            snapshot
                .get(name)
                .filter(|v| !v.is_null())
                .unwrap_or(&snapshot[default])
        };
        if revision(retained(
            "retainedSourceCollectionRevision",
            "sourceCollectionRevision",
        ))? != self.expected["collectionRevision"]
        {
            return Ok(false);
        }
        if snapshot["summaryOnly"] == true {
            return Ok(true);
        }
        let works = retained("retainedSourceWorks", "works")
            .as_array()
            .ok_or(InvalidInput)?;
        for item in works {
            if item["workId"] == self.expected["workId"]
                && revision(&item["revision"])? == self.expected["contentRevision"]
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// A summary is useful only with current evidence of another publication
    /// of this Work. Do not let two summaries confirm each other.
    pub fn forum(
        &self,
        destination: &Value,
        deliveries: &[Value],
        requirements: &[Value],
        observed: &[Value],
    ) -> Result<Value> {
        if !self.forum_destination(destination)? {
            return Ok(self.unconfirmed(Unconfirmed::Unsupported));
        }
        field(destination, "communityDestinationId")?;
        let mut hit = None;
        let mut state = Unconfirmed::Pending;
        for row in deliveries {
            if !self.matches(destination, row)? {
                continue;
            }
            if row["status"] == "failed" {
                state = Unconfirmed::Failed
            }
            if let Some(batch) = messages(row)
                && hit.replace((row, batch)).is_some()
            {
                return Ok(self.unconfirmed(Unconfirmed::Unknown));
            }
        }
        let Some((delivery, batches)) = hit else {
            return Ok(self.unconfirmed(state));
        };
        if delivery["discordPublication"]["summaryOnly"] == true {
            let requirements: Vec<_> = requirements
                .iter()
                .filter(|r| {
                    r["workId"] == self.expected["workId"] && r["kind"] != "collection_forum"
                })
                .cloned()
                .collect();
            let status = evaluate(
                self.scope.release,
                &requirements,
                observed,
                &json!({"mode":"all_required"}),
                &[],
                instant(self.now).ok_or(InvalidInput)?,
            )?;
            if status.confirmed_result_ids.is_empty() {
                return Ok(self.unconfirmed(Unconfirmed::Pending));
            }
        }
        let at = if delivery["sentAt"].is_null() {
            field(delivery, "updatedAt")?
        } else {
            field(delivery, "sentAt")?
        };
        let id = field(delivery, "communityDeliveryId")?;
        let ids: Vec<_> = batches.iter().map(|v| &v["messageId"]).collect();
        let mut row = self.base("confirmed");
        row["evidence"] = json!({"kind":"collection_forum","reference":format!("discord:{id}"),"publishedAt":at,
           "publicationLive":true,"placementConfirmed":true,"audienceAvailable":true,"requiredMessagesConfirmed":true,"remoteIds":ids});
        optional_url(&mut row["evidence"], delivery["remoteUrl"].as_str());
        Ok(row)
    }
}
