use super::*;
use ubeeq_credit_reservations::identity_hash;
fn hex(v: &Value) -> bool {
    v.as_str().is_some_and(|s| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}
impl<P: Policy> AwsLedger<P> {
    pub(super) async fn read_reservation(&self, scope: &Value, id: &str) -> Result<Option<Value>> {
        if !identifier(id) {
            return Err(Error::invalid("Invalid reservation identity"));
        }
        let Some(item) = self.get(scope, &format!("RESERVATION#{id}")).await? else {
            return Ok(None);
        };
        let r = without(&item, &["PK", "SK", "entityType", "schemaVersion"])?;
        let quantity = safe(&r["quantity"]).filter(|q| *q > 0);
        let mut request = scope_of(scope)?;
        for k in ["reservationId", "quantity", "referenceId"] {
            request[k] = r[k].clone();
        }
        if item["entityType"] != "BILLING_PROCESSING_RESERVATION"
            || item["schemaVersion"] != 1
            || r["reservationId"] != id
            || self.scope(&r)? != self.scope(scope)?
            || r["referenceId"].as_str().is_none_or(|s| !identifier(s))
            || quantity.is_none()
            || r["requestHash"] != hash(&request)
            || r["allocations"]
                .as_array()
                .is_none_or(|a| a.is_empty() || a.len() > 25)
            || !matches!(
                r["state"].as_str(),
                Some("RESERVED" | "COMMITTED" | "RELEASED")
            )
        {
            return Err(Error::invalid("Invalid durable reservation"));
        }
        if r.get("reserveEffectsHash").is_some_and(|v| !hex(v)) {
            return Err(Error::invalid("Invalid reservation effects"));
        }
        if r.get("reserveAttemptHash").is_some_and(|v| !hex(v)) {
            return Err(Error::invalid("Invalid reservation attempt identity"));
        }
        let allocations = r["allocations"].as_array().unwrap();
        let mut ids = HashSet::new();
        let mut total = 0u64;
        for a in allocations {
            if a["lotId"].as_str().is_none_or(|s| !identifier(s))
                || !ids.insert(a["lotId"].clone())
                || safe(&a["quantity"]).is_none_or(|q| q == 0)
                || !hex(&a["grantIdentity"])
            {
                return Err(Error::invalid("Invalid reservation allocation"));
            }
            total += safe(&a["quantity"]).unwrap();
        }
        if total > 9_007_199_254_740_991
            || Some(total) != quantity
            || r["reservationHash"] != identity_hash(&r)
        {
            return Err(Error::invalid("Reservation allocation identity conflicts"));
        }
        if if r["state"] == "RESERVED" {
            [
                "settledAt",
                "effectsHash",
                "committedQuantity",
                "usageEvents",
            ]
            .iter()
            .any(|k| r.get(k).is_some())
        } else {
            !hex(&r["effectsHash"])
                || r["settledAt"].as_str().is_none_or(str::is_empty)
                || r["settledAt"].as_str() < r["createdAt"].as_str()
        } {
            return Err(Error::invalid("Invalid reservation settlement"));
        }
        if r.get("committedQuantity").is_some_and(|q| {
            r["state"] != "COMMITTED" || safe(q).is_none_or(|q| q == 0 || q >= total)
        }) {
            return Err(Error::invalid("Invalid partial reservation settlement"));
        }
        let mut remaining = if r["state"] == "COMMITTED" {
            r.get("committedQuantity").and_then(safe).unwrap_or(total)
        } else {
            0
        };
        for a in allocations {
            self.lot(scope, string(a, "lotId")?, string(a, "grantIdentity")?)
                .await?;
            self.prove_event(&r, a, "RESERVE").await?;
            if r["state"] != "RESERVED" {
                let quantity = safe(&a["quantity"]).unwrap();
                let used = remaining.min(quantity);
                remaining -= used;
                for (phase, quantity) in [("COMMIT", used), ("RELEASE", quantity - used)] {
                    if quantity > 0 {
                        let mut a = a.clone();
                        a["quantity"] = json!(quantity);
                        self.prove_event(&r, &a, phase).await?;
                    }
                }
            }
        }
        if let Some(events) = r.get("usageEvents") {
            let events = events
                .as_array()
                .filter(|a| a.len() <= 10)
                .ok_or_else(|| Error::invalid("Invalid reservation byte usage evidence"))?;
            for event in events {
                if !matches!(
                    event["category"].as_str(),
                    Some(
                        "STORAGE_BYTES_OBSERVED"
                            | "STORAGE_BYTES_ADJUSTMENT"
                            | "DELIVERY_BYTES_OBSERVED"
                    )
                ) || !self.verify_usage(scope, event).await?
                {
                    return Err(Error::invalid(
                        "Reservation byte usage evidence is unavailable",
                    ));
                }
            }
        }
        // Event time validation intentionally comes from the complete host
        // policy, including legacy receipts, rather than a replacement schema.
        Ok(Some(r))
    }
}
