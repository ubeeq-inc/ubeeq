use super::*;
impl<C: CreditPolicy, P: Policy, N: Fn() -> String> Quota<C, P, N> {
    /// Read-only reconciliation after the operator has quiesced old writers and
    /// outboxes. This never initializes empty capacity or declares a host ready.
    pub async fn migration_capacity_evidence(
        &self,
        creator: &str,
        scope: &Value,
        period: &Value,
    ) -> Result<Value> {
        let before = self.inspect_capacity(creator, scope, period).await?;
        if before["delivery"].is_null() {
            return Err(Error::invalid("CREATOR_MIGRATION_CAPACITY_REQUIRED"));
        }
        let (events, lots) =
            tokio::try_join!(self.usage_events(scope), self.credits.ledger().lots(scope))?;
        let mut settled = 0;
        let rows = self
            .query_with_cursor_error(
                &self.usage_table,
                &self.pk(creator, scope),
                Some("RESERVATION#"),
                "CREATOR_MIGRATION_CURSOR_RECONCILIATION_REQUIRED",
            )
            .await?;
        for row in rows {
            if !identifier(&row["key"]) {
                return Err(Error::invalid(
                    "CREATOR_MIGRATION_RESERVATION_RECONCILIATION_REQUIRED",
                ));
            }
            let r = self
                .receipt(creator, scope, row["key"].as_str().unwrap())
                .await?;
            if r.as_ref().is_none_or(|r| {
                r["PK"] != row["PK"] || r["SK"] != row["SK"] || r["state"] == "RESERVED"
            }) {
                return Err(Error::invalid("CREATOR_MIGRATION_RESERVATIONS_NOT_DRAINED"));
            }
            settled += 1;
        }
        let rows = self
            .query_with_cursor_error(
                &self.credits_table,
                &scope_key(scope)?,
                Some("RESERVATION#"),
                "CREATOR_MIGRATION_CURSOR_RECONCILIATION_REQUIRED",
            )
            .await?;
        for row in rows {
            if !identifier(&row["reservationId"])
                || row["SK"] != format!("RESERVATION#{}", row["reservationId"].as_str().unwrap())
            {
                return Err(Error::invalid(
                    "CREATOR_MIGRATION_RESERVATION_RECONCILIATION_REQUIRED",
                ));
            }
            let f = self
                .credits
                .get(scope, row["reservationId"].as_str().unwrap())
                .await?;
            if f.as_ref().is_none_or(|f| f["state"] == "RESERVED") {
                return Err(Error::invalid("CREATOR_MIGRATION_RESERVATIONS_NOT_DRAINED"));
            }
        }
        if count(&before["storage"], "reservedBytes")? > 0
            || count(&before["delivery"], "reservedBytes")? > 0
            || lots
                .iter()
                .any(|l| l["reservedQuantity"].as_f64().unwrap() > 0.)
        {
            return Err(Error::invalid("CREATOR_MIGRATION_RESERVATIONS_NOT_DRAINED"));
        }
        let bytes = events
            .into_iter()
            .filter(|e| {
                matches!(
                    e["category"].as_str(),
                    Some(
                        "STORAGE_BYTES_OBSERVED"
                            | "STORAGE_BYTES_ADJUSTMENT"
                            | "DELIVERY_BYTES_OBSERVED"
                    )
                )
            })
            .collect::<Vec<_>>();
        for e in &bytes {
            if e["observedAt"].as_str() > self.now()?.as_str()
                || (e["category"] != "STORAGE_BYTES_ADJUSTMENT"
                    && e["quantity"].as_f64().unwrap() < 0.)
            {
                return Err(Error::invalid(
                    "CREATOR_MIGRATION_USAGE_RECONCILIATION_REQUIRED",
                ));
            }
        }
        let storage = bytes
            .iter()
            .filter(|e| e["category"] != "DELIVERY_BYTES_OBSERVED")
            .fold(0., |n, e| n + e["quantity"].as_f64().unwrap());
        let delivery = bytes
            .iter()
            .filter(|e| {
                e["category"] == "DELIVERY_BYTES_OBSERVED" && contains(period, &e["observedAt"])
            })
            .fold(0., |n, e| n + e["quantity"].as_f64().unwrap());
        if !storage.is_finite()
            || storage.fract() != 0.
            || storage.abs() > MAX as f64
            || !delivery.is_finite()
            || delivery.fract() != 0.
            || delivery.abs() > MAX as f64
            || before["storage"]["usedBytes"].as_f64() != Some(storage)
            || before["delivery"]["usedBytes"].as_f64() != Some(delivery)
        {
            return Err(Error::invalid(
                "CREATOR_MIGRATION_USAGE_RECONCILIATION_REQUIRED",
            ));
        }
        let after = self.inspect_capacity(creator, scope, period).await?;
        if !same(&before, &after) {
            return Err(Error::invalid("CREATOR_MIGRATION_CAPACITY_CHANGED"));
        }
        Ok(set(
            after,
            json!({"observedUsage":{"storageUsedBytes":storage as i128,"deliveryUsedBytes":delivery as i128,"byteEvents":bytes.len(),"settledReservations":settled,"ledgerFingerprint":hash(&json!(bytes))}}),
        ))
    }
}
