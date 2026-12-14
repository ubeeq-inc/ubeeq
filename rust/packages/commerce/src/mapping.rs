//! Pin an external product identifier only after a creator-authorized,
//! independently observed payment. The host fences role and credential changes.
use super::*;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Rejection {
    Denied,
    Missing,
    Connection,
    Notification,
    Unproven,
    Conflict,
}
impl Rejection {
    pub fn response(self) -> (u16, &'static str) {
        match self {
            Self::Denied => (403, "creator_authorization_denied"),
            Self::Missing => (404, "mapping_evidence_not_found"),
            Self::Connection => (409, "payment_connection_mismatch"),
            Self::Notification => (409, "real_notification_evidence_required"),
            Self::Unproven => (409, "external_mapping_not_proven"),
            Self::Conflict => (409, "external_mapping_conflict"),
        }
    }
}
/// Host-supplied trusted management context, never a customer credential.
pub struct Actor<'a> {
    pub subject: &'a str,
    pub owner: &'a str,
    pub deployment: &'a str,
}
pub struct Validation {
    actor: String,
    offer: V,
    payment: V,
    event: V,
}
impl Validation {
    pub fn connection(&self) -> &str {
        self.payment["connectionId"].as_str().unwrap()
    }
    pub fn capture(&self) -> &str {
        self.payment["providerPaymentId"].as_str().unwrap()
    }
    pub fn merchant(&self) -> &str {
        self.payment["merchantId"].as_str().unwrap()
    }
    pub fn matches(&self, app: &V) -> bool {
        same(app, &self.offer)
            && app["id"] == self.connection()
            && app["state"] != "disconnected"
            && (app["merchantId"].is_null() || app["merchantId"] == self.merchant())
    }
    pub fn prepare(
        tx: &impl Transaction,
        actor: Actor<'_>,
        offer_id: &str,
        payment_id: &str,
        authorize: impl FnOnce(&Actor<'_>) -> bool,
    ) -> Result<std::result::Result<Self, Rejection>> {
        use Rejection::*;
        if actor.deployment != tx.deployment()
            || actor.subject.is_empty()
            || actor.owner.is_empty()
            || !authorize(&actor)
        {
            return Ok(Err(Denied));
        }
        let (Some(offer), Some(payment)) =
            (tx.get("offer", offer_id)?, tx.get("payment", payment_id)?)
        else {
            return Ok(Err(Missing));
        };
        if offer["deploymentId"] != actor.deployment
            || offer["ownerId"] != actor.owner
            || offer["id"] != offer_id
            || payment["id"] != payment_id
            || !same(&payment, &offer)
            || string(&offer["external"]["mappingId"]).is_err()
        {
            return Ok(Err(Missing));
        }
        if offer["connectionId"] != payment["connectionId"]
            || string(&payment["connectionId"]).is_err()
        {
            return Ok(Err(Connection));
        }
        let Some(id) = payment["notificationEventId"].as_str() else {
            return Ok(Err(Notification));
        };
        let Some(event) = tx.get("event", id)? else {
            return Ok(Err(Notification));
        };
        if event["verification"] != "verified"
            || event["id"] != id
            || !same(&event, &payment)
            || event["connectionId"] != payment["connectionId"]
            || key(json!([
                event["connectionId"],
                event["environment"],
                string(&event["eventId"])?
            ])) != id
        {
            return Ok(Err(Notification));
        }
        if !payment["checkoutId"].is_null()
            || !offer["billing"].is_null()
            || (!payment["offerVersionId"].is_null() && payment["offerVersionId"] != offer_id)
            || matches!(payment["state"].as_str(), Some("reversed" | "refunded"))
            || payment["refundedMinor"] != 0
            || key(json!([
                "payment",
                actor.deployment,
                actor.owner,
                payment["environment"],
                string(&payment["merchantId"])?,
                string(&payment["providerPaymentId"])?
            ])) != payment_id
        {
            return Ok(Err(Unproven));
        }
        Ok(Ok(Self {
            actor: actor.subject.to_owned(),
            offer,
            payment,
            event,
        }))
    }
    /// Recheck the original authorization and snapshots in the publishing transaction.
    /// A rejection writes nothing. Abort the transaction on storage errors.
    pub fn commit(
        &self,
        tx: &impl Transaction,
        proof: &V,
        now: OffsetDateTime,
        authorize: impl FnOnce(&Actor<'_>) -> bool,
    ) -> Result<Option<Rejection>> {
        use Rejection::*;
        let owner = string(&self.offer["ownerId"])?;
        let version = string(&self.offer["id"])?;
        let payment = string(&self.payment["id"])?;
        let actor = Actor {
            subject: &self.actor,
            owner,
            deployment: string(&self.offer["deploymentId"])?,
        };
        let fresh = match Self::prepare(tx, actor, version, payment, authorize)? {
            Ok(v) => v,
            Err(e) => return Ok(Some(e)),
        };
        if fresh.offer != self.offer || fresh.payment != self.payment || fresh.event != self.event {
            return Err(Error::StaleRevision);
        }
        let sku = string(&self.offer["external"]["mappingId"])?;
        let merchant = self.merchant();
        if proof["captureId"] != self.capture()
            || proof["merchantId"] != merchant
            || proof["orderId"] != self.payment["providerOrderId"]
            || string(&proof["orderId"]).is_err()
            || proof["mappingId"] != sku
            || proof["status"] != "completed"
            || proof["unsupported"] != false
            || proof["currency"] != self.offer["currency"]
            || proof["paidMinor"] != self.offer["amountMinor"]
            || proof["paidMinor"] != self.payment["paidMinor"]
            || proof["currency"] != self.payment["currency"]
            || !proof["buyerEmail"]
                .as_str()
                .is_some_and(|v| validate_email(v).is_ok())
        {
            return Ok(Some(Unproven));
        }
        let id = key(json!([
            "external-mapping",
            tx.deployment(),
            owner,
            self.offer["environment"],
            merchant,
            sku
        ]));
        let prior = tx.get("externalMapping", &id)?;
        if self.offer["published"] != true
            || (!self.offer["merchantId"].is_null() && self.offer["merchantId"] != merchant)
            || prior.as_ref().is_some_and(|m| {
                !same(m, &self.offer)
                    || m["merchantId"] != merchant
                    || m["mappingId"] != sku
                    || m["offerVersionId"] != version
            })
            || tx.list("offer")?.iter().any(|o| {
                o["id"] != version
                    && same(o, &self.offer)
                    && o["merchantId"] == merchant
                    && o["external"]["mappingId"] == sku
                    && !o["external"]["validatedAt"].is_null()
            })
        {
            return Ok(Some(Conflict));
        }
        if prior.is_some()
            && self.offer["external"]["evidenceId"] == payment
            && self.offer["merchantId"] == merchant
            && self.offer["external"]["validatedAt"].is_string()
        {
            return Ok(None);
        }
        let at = stamp(now)?;
        if prior.is_none() {
            tx.insert("externalMapping",&extend(base(&self.offer,&id,&at),json!({"merchantId":merchant,"mappingId":sku,"offerVersionId":version,"evidenceId":payment})),Some(&id))?;
        }
        let mut offer = self.offer.clone();
        offer["merchantId"] = json!(merchant);
        offer["external"]["validatedAt"] = json!(at);
        offer["external"]["evidenceId"] = json!(payment);
        tx.update("offer", &offer)?;
        tx.insert("audit",&extend(base(&offer,&Uuid::new_v4().to_string(),&at),json!({"actorId":self.actor,"action":"external_mapping.validate","resourceId":version})),None)?;
        delivery::queue(
            tx,
            &offer,
            "reconcile",
            payment,
            &Uuid::new_v4().to_string(),
            &at,
        )?;
        Ok(None)
    }
}
