//! Creator support commands. The host authenticates and fences the manager,
//! refreshes gift content and checks eligibility before issuing a gift.
use super::*;
use member::session::{credentials::count_attempt, recovery::issue_claim};
use publication::Response;
use time::{Duration, format_description::well_known::Rfc3339};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Retry {
    Recheck,
    Discord,
    Resend,
}

fn gallery(offer: &V, collection: &str) -> bool {
    !collection.is_empty()
        && offer["benefits"].as_array().is_some_and(|bs| {
            bs.iter()
                .any(|b| b["type"] == "gallery" && b["resourceId"] == collection)
        })
}
impl Manager<'_> {
    fn scope_check(&self, tx: &impl Transaction) -> Result<()> {
        if self.0.deployment != tx.deployment() {
            return Err(Error::ForeignScope);
        }
        Ok(())
    }
    fn support_audit(
        &self,
        tx: &impl Transaction,
        row: &V,
        action: &str,
        reason: Option<&str>,
        now: &str,
    ) -> Result<()> {
        let mut event = extend(
            base(row, &Uuid::new_v4().to_string(), now),
            json!({"actorId":self.0.subject,"resourceId":row["id"],"action":action}),
        );
        if let Some(reason) = reason {
            event["reason"] = json!(String::from_utf16_lossy(
                &reason.encode_utf16().take(1000).collect::<Vec<_>>()
            ));
        }
        tx.insert("audit", &event, None)
    }
    pub fn gift_offer(
        &self,
        tx: &impl Transaction,
        collection: &str,
        id: &str,
    ) -> Result<Option<refresh::Offer>> {
        self.scope_check(tx)?;
        Ok(tx
            .get("offer", id)?
            .filter(|o| self.owns(o) && o["id"] == id && gallery(o, collection))
            .map(refresh::Offer))
    }
    pub fn gift_contents(&self, tx: &impl Transaction, offer: &refresh::Offer) -> Result<V> {
        self.scope_check(tx)?;
        if !self.owns(offer.row()) {
            return Err(Error::ForeignScope);
        }
        gift::contents(tx, offer.row())
    }
    pub fn create_gift(
        &self,
        tx: &impl Transaction,
        collection: &str,
        input: &V,
        checked: &V,
        at: OffsetDateTime,
    ) -> Result<Response> {
        let Some(original) = self.gift_offer(
            tx,
            collection,
            input["offerVersionId"].as_str().unwrap_or_default(),
        )?
        else {
            return Ok(Err((404, "offer_not_found")));
        };
        let offer = original.row();
        if self.gift_contents(tx, &original)? != *checked {
            return Err(Error::StaleRevision);
        }
        let Some(request) = input["requestId"].as_str().filter(|s| {
            (8..=200).contains(&s.len())
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        }) else {
            return Ok(Err((400, "invalid_idempotency_key")));
        };
        let email = input["recipientEmail"].as_str().unwrap_or_default();
        if validate_email(email).is_err() {
            return Ok(Err((400, "invalid_email")));
        }
        let mut command =
            json!({"offerVersionId":offer["id"],"recipientEmail":email.to_lowercase()});
        if offer["billing"].is_null() {
            if input.get("months").is_some() {
                return Ok(Err((400, "invalid_gift_duration")));
            }
        } else {
            if !matches!(input["months"].as_u64(), Some(1..=120)) {
                return Ok(Err((400, "invalid_gift_duration")));
            }
            command["months"] = input["months"].clone();
        }
        command["requestId"] = json!(request);
        let hash = key(command.clone());
        let id = key(json!(["gift", self.0.owner, offer["environment"], request]));
        if let Some(prior) = tx.get("gift", &id)? {
            if !same(offer, &prior) || prior["id"] != id {
                return Err(Error::ForeignScope);
            }
            return Ok(if prior["requestHash"] == hash {
                Ok(prior)
            } else {
                Err((409, "idempotency_conflict"))
            });
        }
        let now = stamp(at)?;
        let mut row = extend(
            base(offer, &id, &now),
            json!({"offerVersionId":offer["id"],"recipientEmail":command["recipientEmail"],"requestHash":hash,"state":"pending"}),
        );
        if let Some(n) = command.get("months") {
            row["months"] = n.clone();
        }
        tx.insert("gift", &row, None)?;
        let job = key(json!([
            "job",
            tx.deployment(),
            self.0.owner,
            offer["environment"],
            "gift_email",
            id
        ]));
        delivery::queue(tx, &row, "gift_email", &id, &job, &now)?;
        self.support_audit(tx, &row, "gift.create", None, &now)?;
        Ok(Ok(row))
    }
    pub fn revoke_gift(
        &self,
        tx: &impl Transaction,
        collection: &str,
        id: &str,
        at: OffsetDateTime,
    ) -> Result<Response> {
        self.scope_check(tx)?;
        let missing = (404, "gift_not_found");
        let Some(mut row) = tx
            .get("gift", id)?
            .filter(|r| self.owns(r) && r["id"] == id)
        else {
            return Ok(Err(missing));
        };
        let Some(offer) = self.gift_offer(tx, collection, string(&row["offerVersionId"])?)? else {
            return Ok(Err(missing));
        };
        if !same(offer.row(), &row) {
            return Err(Error::ForeignScope);
        }
        let now = stamp(at)?;
        row["state"] = json!("revoked");
        tx.update("gift", &row)?;
        for mut grant in tx
            .list("entitlement")?
            .into_iter()
            .filter(|g| g["giftId"] == id)
        {
            if !same(&row, &grant) || grant["customerId"] != row["customerId"] {
                return Err(Error::ForeignScope);
            }
            grant["state"] = json!("revoked");
            tx.update("entitlement", &grant)?;
        }
        if let Some(c) = row["customerId"].as_str() {
            delivery::queue_roles(tx, &row, c, &now)?;
        }
        self.support_audit(tx, &row, "gift.revoke", None, &now)?;
        Ok(Ok(json!({"revoked":true})))
    }
    pub fn retry(
        &self,
        tx: &impl Transaction,
        kind: Retry,
        id: &str,
        at: OffsetDateTime,
        sign: &dyn Fn(&[u8]) -> String,
    ) -> Result<Response> {
        self.scope_check(tx)?;
        let (record, missing) = match kind {
            Retry::Recheck => (
                tx.get("payment", id)?.or(tx.get("checkout", id)?),
                "record_not_found",
            ),
            Retry::Discord => (tx.get("purchase", id)?, "record_not_found"),
            Retry::Resend => (tx.get("purchase", id)?, "purchase_not_found"),
        };
        let Some(row) = record.filter(|r| self.owns(r) && r["id"] == id) else {
            return Ok(Err((404, missing)));
        };
        let (action, subject, max) = if kind == Retry::Resend {
            ("claim_resend", id, 3)
        } else {
            ("manual_retry", self.0.subject, 30)
        };
        if !count_attempt(tx, action, subject, max, Duration::hours(1), at)? {
            return Ok(Err((429, "rate_limited")));
        }
        let now = stamp(at)?;
        let audit = match kind {
            Retry::Resend => {
                if row["state"] == "active"
                    && row["customerId"].is_null()
                    && row["buyerEmail"].as_str().is_some_and(|s| !s.is_empty())
                {
                    issue_claim(tx, &row, at, sign)?;
                }
                "claim.resend"
            }
            Retry::Discord => {
                let Some(customer) = row["customerId"].as_str().filter(|s| !s.is_empty()) else {
                    return Ok(Err((400, "customer_not_claimed")));
                };
                delivery::queue_roles(tx, &row, customer, &now)?;
                "discord.retry"
            }
            Retry::Recheck => {
                delivery::queue(tx, &row, "reconcile", id, &Uuid::new_v4().to_string(), &now)?;
                "reconcile.retry"
            }
        };
        self.support_audit(tx, &row, audit, None, &now)?;
        Ok(Ok(json!({"queued":true})))
    }
}

impl Manager<'_> {
    pub fn manual_grant(
        &self,
        tx: &impl Transaction,
        input: &V,
        at: OffsetDateTime,
    ) -> Result<Response> {
        self.scope_check(tx)?;
        if !matches!(input["environment"].as_str(), Some("live" | "sandbox")) {
            return Ok(Err((400, "invalid_scope")));
        }
        let scope = json!({"deploymentId":tx.deployment(),"ownerId":self.0.owner,"environment":input["environment"]});
        let invalid = (400, "grant_reason_or_duration_invalid");
        let Some(reason) = input["reason"]
            .as_str()
            .filter(|s| !s.trim().is_empty() && s.encode_utf16().count() <= 1000)
        else {
            return Ok(Err(invalid));
        };
        let end = match input.get("endsAt") {
            None | Some(V::Null) => None,
            Some(v) => {
                let Some(end) = v
                    .as_str()
                    .and_then(|s| OffsetDateTime::parse(s, &Rfc3339).ok())
                    .filter(|t| *t > at)
                else {
                    return Ok(Err(invalid));
                };
                Some(stamp(end)?)
            }
        };
        let customer = input["customerId"].as_str().unwrap_or_default();
        if customer.is_empty()
            || !tx
                .get("customer", customer)?
                .is_some_and(|c| c["deploymentId"] == tx.deployment() && c["id"] == customer)
        {
            return Ok(Err((404, "customer_not_found")));
        }
        let b = &input["benefit"];
        let resource = b["resourceId"].as_str().unwrap_or_default();
        let missing = (400, "invalid_grant_resource");
        let assets = match b["type"].as_str() {
            Some("download") => {
                if resource.is_empty()
                    || !tx.get("asset", resource)?.is_some_and(|a| {
                        same(&a, &scope)
                            && a["publicPreview"] == false
                            && a["uploadPending"] != true
                    })
                {
                    return Ok(Err(missing));
                }
                json!([resource])
            }
            Some("gallery" | "package") => {
                let mut selected = None;
                for o in tx.list("offer")? {
                    if same(&o, &scope)
                        && !resource.is_empty()
                        && array(&o["benefits"])?
                            .iter()
                            .any(|v| v["type"] == b["type"] && v["resourceId"] == resource)
                        && selected.as_ref().is_none_or(|prior: &V| {
                            prior["version"].as_u64() < o["version"].as_u64()
                        })
                    {
                        selected = Some(o)
                    }
                }
                let Some(o) = selected else {
                    return Ok(Err(missing));
                };
                if b["type"] == "gallery" {
                    json!(array(&o["files"])?)
                } else {
                    json!([key(json!(["package", o["id"]]))])
                }
            }
            Some("discord_role") => {
                if !tx.list("guild")?.iter().any(|g| {
                    same(g, &scope)
                        && g["guildId"] == b["guildId"]
                        && g["roleIds"]
                            .as_array()
                            .is_some_and(|roles| roles.contains(&b["roleId"]))
                }) {
                    return Ok(Err(missing));
                }
                json!([])
            }
            _ => return Ok(Err((400, "invalid_benefit"))),
        };
        let now = stamp(at)?;
        let mut grant = extend(
            base(&scope, &Uuid::new_v4().to_string(), &now),
            json!({"customerId":customer,"source":"manual","benefit":b,"assetIds":assets,"reason":reason,"startsAt":now,"state":"active"}),
        );
        if let Some(end) = end {
            grant["endsAt"] = json!(end);
        }
        tx.insert("entitlement", &grant, None)?;
        delivery::queue_roles(tx, &grant, customer, &now)?;
        self.support_audit(tx, &grant, "entitlement.manual_grant", Some(reason), &now)?;
        Ok(Ok(json!({"grant":grant})))
    }
    pub fn revoke_grant(
        &self,
        tx: &impl Transaction,
        id: &str,
        reason: &str,
        at: OffsetDateTime,
    ) -> Result<Response> {
        self.scope_check(tx)?;
        if reason.trim().is_empty() {
            return Ok(Err((400, "reason_required")));
        }
        let Some(mut grant) = tx
            .get("entitlement", id)?
            .filter(|g| self.owns(g) && g["id"] == id)
        else {
            return Ok(Err((404, "entitlement_not_found")));
        };
        let now = stamp(at)?;
        grant["state"] = json!("revoked");
        tx.update("entitlement", &grant)?;
        self.support_audit(tx, &grant, "entitlement.revoke", Some(reason), &now)?;
        if let Some(c) = grant["customerId"].as_str() {
            delivery::queue_roles(tx, &grant, c, &now)?;
        }
        Ok(Ok(json!({"revoked":true})))
    }
}
