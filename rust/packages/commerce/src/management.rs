//! Creator management. Hosts must fence authorization changes at commit.
use super::*;
use mapping::Actor;

pub struct Manager<'a>(Actor<'a>);
impl<'a> Manager<'a> {
    pub fn authorize(actor: Actor<'a>, check: impl FnOnce(&Actor<'_>) -> bool) -> Result<Self> {
        if actor.owner.is_empty()
            || actor.subject.is_empty()
            || actor.deployment.is_empty()
            || !check(&actor)
        {
            return Err(Error::ForeignScope);
        }
        Ok(Self(actor))
    }
    fn owns(&self, row: &V) -> bool {
        row["deploymentId"] == self.0.deployment && row["ownerId"] == self.0.owner
    }
    pub fn history(&self, tx: &impl Transaction) -> Result<V> {
        if self.0.deployment != tx.deployment() {
            return Err(Error::ForeignScope);
        }
        let mut out = json!({});
        for (table, name) in [
            ("payment", "payments"),
            ("purchase", "purchases"),
            ("job", "jobs"),
            ("audit", "audits"),
            ("offer", "offers"),
            ("asset", "assets"),
            ("gift", "gifts"),
            ("checkout", "checkouts"),
            ("guild", "guilds"),
            ("discordRole", "discord"),
        ] {
            let mut rows = tx.list(table)?;
            rows.retain(|r| self.owns(r));
            if table == "job" {
                for row in &mut rows {
                    row.as_object_mut()
                        .ok_or(Error::InvalidRecord)?
                        .remove("leaseId");
                }
            }
            out[name] = V::Array(rows);
        }
        Ok(out)
    }
    /// Include only public connection status and audits for the selected creator.
    pub fn with_connections(
        &self,
        tx: &impl Transaction,
        connections: &V,
        audits: &V,
    ) -> Result<V> {
        let mut out = self.history(tx)?;
        let mut statuses = vec![];
        let mut ids = std::collections::HashSet::new();
        for (id, c) in connections.as_object().ok_or(Error::InvalidRecord)? {
            if !self.owns(c) {
                continue;
            }
            if c["id"] != *id {
                return Err(Error::InvalidRecord);
            }
            ids.insert(id.as_str());
            let mut status = json!({});
            for key in [
                "id",
                "deploymentId",
                "ownerId",
                "environment",
                "label",
                "webhookId",
                "webhookUrl",
                "state",
                "acceptsCheckouts",
                "lastError",
                "lastVerifiedPaymentAt",
                "merchantId",
                "drainingUntil",
            ] {
                if let Some(v) = c.get(key) {
                    status[key] = v.clone();
                }
            }
            let client = string(&c["clientId"])?;
            let suffix = client
                .chars()
                .skip(client.chars().count().saturating_sub(4))
                .collect::<String>();
            status["maskedClientId"] = json!(format!("••••{suffix}"));
            status["credentialCleanupPending"] =
                json!(!array(&c["retiredCredentialReferences"])?.is_empty());
            statuses.push(status);
        }
        let mut events = vec![];
        for a in array(audits)? {
            if a["connectionId"]
                .as_str()
                .is_some_and(|id| ids.contains(id))
            {
                let mut row = a.clone();
                row.as_object_mut().unwrap().remove("connectionId");
                events.push(row);
            }
        }
        out["connections"] = V::Array(statuses);
        out["connectionAudits"] = V::Array(events);
        Ok(out)
    }
    pub fn visibility(
        &self,
        tx: &impl Transaction,
        id: &str,
        published: bool,
        collection: Option<&str>,
        now: OffsetDateTime,
    ) -> Result<Option<Rejection>> {
        if self.0.deployment != tx.deployment() {
            return Err(Error::ForeignScope);
        }
        let Some(mut offer) = tx.get("offer", id)? else {
            return Ok(Some(Rejection::Missing));
        };
        if !self.owns(&offer)
            || offer["id"] != id
            || collection.is_some_and(|c| {
                !offer["benefits"].as_array().is_some_and(|bs| {
                    bs.iter()
                        .any(|b| b["type"] == "gallery" && b["resourceId"] == c)
                })
            })
        {
            return Ok(Some(Rejection::Missing));
        }
        let series = string(&offer["offerId"])?;
        let version = offer["version"].as_u64().ok_or(Error::InvalidRecord)?;
        fn financial(o: &V) -> Result<&str> {
            string(if o["financialOfferVersionId"].is_null() {
                &o["id"]
            } else {
                &o["financialOfferVersionId"]
            })
        }
        let mut siblings = vec![];
        for mut row in tx.list("offer")? {
            if !same(&row, &offer) || row["offerId"] != series || row["id"] == id {
                continue;
            }
            if published && row["version"].as_u64().ok_or(Error::InvalidRecord)? > version {
                return Ok(Some(Rejection::Superseded));
            }
            if !published && financial(&row)? == financial(&offer)? {
                row["published"] = json!(false);
                siblings.push(row);
            }
        }
        let at = stamp(now)?;
        offer["published"] = json!(published);
        tx.update("offer", &offer)?;
        for row in siblings {
            tx.update("offer", &row)?;
        }
        tx.insert(
            "audit",
            &extend(
                base(&offer, &Uuid::new_v4().to_string(), &at),
                json!({"actorId":self.0.subject,"action":"offer.visibility","resourceId":id}),
            ),
            None,
        )?;
        Ok(None)
    }
}
#[derive(Debug, PartialEq, Eq)]
pub enum Rejection {
    Missing,
    Superseded,
}
impl Rejection {
    pub fn response(self) -> (u16, &'static str) {
        match self {
            Self::Missing => (404, "offer_not_found"),
            Self::Superseded => (409, "offer_version_superseded"),
        }
    }
}

pub mod publication;

pub mod assets;

pub mod support;
