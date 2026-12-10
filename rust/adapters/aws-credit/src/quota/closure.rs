use super::*;
impl<C: CreditPolicy, P: Policy, N: Fn() -> String> Quota<C, P, N> {
    /// The caller must supply its genuine owned physical no-write evidence. This
    /// operation only closes a storage-only hold; consumed credits or delivery
    /// events are never erased/refunded by a logical failure.
    pub async fn close_storage_reservation(&self, input: &Value) -> Result<()> {
        if !identifier(&input["idempotencyKey"])
            || !identifier(&input["operation"])
            || !identifier(&input["proofId"])
            || !instant(&input["observedAt"])
        {
            return Err(Error::invalid(
                "An owned physical closure proof is required",
            ));
        }
        required(&input["reservedBytes"], false)?;
        let a = json!({"credits":0,"storage":input["reservedBytes"],"delivery":0});
        let creator = input["creatorId"].as_str().unwrap_or("");
        let key = input["idempotencyKey"].as_str().unwrap();
        let request = request_hash(creator, key, &input["operation"], &a);
        let prove = |v: &Value| -> Result<()> {
            if v["entityType"] != "MANAGED_STORAGE_RESERVATION_CLOSED"
                || v["requestHash"] != request
                || v["closure"]["proofId"] != input["proofId"]
                || v["closure"]["observedAt"] != input["observedAt"]
            {
                return Err(Error::invalid(
                    "Storage reservation closure idempotency conflict",
                ));
            }
            Ok(())
        };
        let archived = self.control(creator).await?;
        if let Some(c) = &archived
            && c["state"] == "FINALIZED"
            && let Some(scope) = c.get("financialScope")
        {
            let original = self
                .receipt(creator, scope, key)
                .await?
                .filter(|r| r["state"] == "CLOSED" && r["operation"] == input["operation"])
                .ok_or_else(|| {
                    Error::invalid(
                        "A finalized Creator accepts only its exact existing physical closure",
                    )
                })?;
            return prove(&original);
        }
        for attempt in 0..5 {
            let p = self.policy(creator, None).await?;
            let scope = &p["scope"];
            let saved = self.receipt(creator, scope, key).await?;
            if let Some(r) = &saved {
                if r["state"] == "CLOSED" {
                    return prove(r);
                }
                if r["requestHash"] != request || r["state"] != "RESERVED" {
                    return Err(Error::invalid(
                        "Storage closure requires the matching unsettled storage-only reservation",
                    ));
                }
            }
            let at = self.now()?;
            if input["observedAt"].as_str() > at.as_str()
                || saved
                    .as_ref()
                    .is_some_and(|r| r["observedAt"].as_str() > at.as_str())
            {
                return Err(Error::invalid(
                    "Physical closure requires time reconciliation",
                ));
            }
            let mut closed = json!({"PK":self.pk(creator,scope),"SK":format!("RESERVATION#{}",hash(&json!(key))),"entityType":"MANAGED_STORAGE_RESERVATION_CLOSED","schemaVersion":1,"creatorId":creator,"scope":scope,"operation":input["operation"],"key":key,"requestHash":request,"amounts":a,"version":if saved.is_some(){2}else{1},"state":"CLOSED","closure":{"proofId":input["proofId"],"observedAt":input["observedAt"],"closedAt":at}});
            if let Some(r) = &saved {
                closed["previousReservation"] =
                    json!({"observedAt":r["observedAt"],"period":r["period"]});
            }
            let c = self.control(creator).await?;
            if c.as_ref().is_some_and(|c| c["state"] == "FINALIZED") {
                return Err(Error::invalid(
                    "A finalized Creator accepts only its exact existing physical closure",
                ));
            }
            let mut writes = vec![
                self.control_write(creator, c.as_ref())?,
                self.put(closed, saved.as_ref()),
            ];
            if let Some(r) = &saved {
                let counter = self
                    .counter(creator, scope, "storage", &r["period"])
                    .await?
                    .filter(|c| c["reservedBytes"].as_f64() >= r["amounts"]["storage"].as_f64())
                    .ok_or_else(|| {
                        Error::invalid("Storage reservation evidence requires reconciliation")
                    })?;
                writes.push(self.put(set(counter.clone(),json!({"reservedBytes":sum(count(&counter,"reservedBytes")?-count(&r["amounts"],"storage")?)?,"version":sum(count(&counter,"version")?+1)?})),Some(&counter)));
            }
            match self.execute(writes).await {
                Ok(()) => return Ok(()),
                Err(e) => {
                    if let Some(current) = self.receipt(creator, scope, key).await?
                        && current["state"] == "CLOSED"
                    {
                        return prove(&current);
                    }
                    if !retry(&e) || attempt == 4 {
                        return Err(e);
                    }
                }
            }
        }
        Ok(())
    }
    /// The original invocation journal must prove it was never issued. Absence
    /// becomes its own CLOSED key; an existing receipt retains the complete
    /// original and releases only that genuine reservation.
    pub async fn close_unissued_reservation(&self, input: &Value) -> Result<()> {
        if !identifier(&input["creatorId"])
            || !identifier(&input["operation"])
            || !identifier(&input["idempotencyKey"])
            || !identifier(&input["proofId"])
            || !instant(&input["observedAt"])
        {
            return Err(Error::invalid(
                "The actual original no-invocation closure proof is required",
            ));
        }
        let a = json!({"credits":required(&input["processingCreditsDelta"],false)?,"storage":required(&input["storageBytesDelta"],false)?,"delivery":required(&input["deliveryBytesDelta"],false)?});
        let creator = input["creatorId"].as_str().unwrap();
        let key = input["idempotencyKey"].as_str().unwrap();
        let request = request_hash(creator, key, &input["operation"], &a);
        let prove = |r: &Value| -> Result<()> {
            if r["entityType"] != "MANAGED_UNISSUED_RESERVATION_CLOSED"
                || r["state"] != "CLOSED"
                || r["requestHash"] != request
                || r["closure"]["proofId"] != input["proofId"]
                || r["closure"]["observedAt"] != input["observedAt"]
            {
                return Err(Error::invalid(
                    "Unissued reservation closure idempotency conflict",
                ));
            }
            Ok(())
        };
        let archived = self.control(creator).await?;
        if let Some(c) = &archived
            && c["state"] == "FINALIZED"
            && let Some(scope) = c.get("financialScope")
        {
            let r = self.receipt(creator, scope, key).await?.ok_or_else(|| {
                Error::invalid(
                    "A finalized Creator accepts only its exact existing unissued closure",
                )
            })?;
            return prove(&r);
        }
        for attempt in 0..5 {
            let p = self.policy(creator, None).await?;
            let scope = &p["scope"];
            let saved = self.receipt(creator, scope, key).await?;
            if let Some(r) = &saved {
                if r["state"] == "CLOSED" {
                    return prove(r);
                }
                if r["state"] != "RESERVED"
                    || r["operation"] != input["operation"]
                    || r["requestHash"] != request
                {
                    return Err(Error::invalid(
                        "The exact original unsettled reservation is required for no-invocation closure",
                    ));
                }
            }
            let at = self.now()?;
            if input["observedAt"].as_str() > at.as_str()
                || saved
                    .as_ref()
                    .is_some_and(|r| r["observedAt"].as_str() > at.as_str())
            {
                return Err(Error::invalid(
                    "The actual unissued reservation closure requires time reconciliation",
                ));
            }
            let c = self.control(creator).await?;
            if c.as_ref().is_some_and(|c| c["state"] == "FINALIZED") {
                return Err(Error::invalid(
                    "A finalized Creator accepts only its exact existing unissued closure",
                ));
            }
            if pinned(c.as_ref())
                && c.as_ref()
                    .and_then(|c| c.get("financialScope"))
                    .is_some_and(|s| !same(s, scope))
            {
                return Err(Error::invalid(
                    "The original pinned financial scope changed",
                ));
            }
            let mut closed = json!({"PK":self.pk(creator,scope),"SK":format!("RESERVATION#{}",hash(&json!(key))),"entityType":"MANAGED_UNISSUED_RESERVATION_CLOSED","schemaVersion":1,"creatorId":creator,"scope":scope,"operation":input["operation"],"key":key,"requestHash":request,"amounts":a,"version":if saved.is_some(){2}else{1},"state":"CLOSED","closure":{"proofId":input["proofId"],"observedAt":input["observedAt"],"closedAt":at}});
            if let Some(r) = &saved {
                closed["previousReservation"] =
                    json!({"observedAt":r["observedAt"],"period":r["period"]});
                closed["originalReservation"] = r.clone();
            }
            let mut writes = vec![
                self.put(closed, saved.as_ref()),
                self.control_write(creator, c.as_ref())?,
            ];
            writes.extend(self.ownership_guards(&p)?);
            if let Some(r) = &saved {
                let (storage, delivery) = self.counters(creator, scope, &r["period"], None).await?;
                for kind in ["storage", "delivery"] {
                    let counter = if kind == "storage" {
                        &storage
                    } else {
                        &delivery
                    };
                    if count(counter, "reservedBytes")? < count(&r["amounts"], kind)? {
                        return Err(Error::invalid(
                            "The original reserved capacity requires reconciliation",
                        ));
                    }
                    writes.push(self.put(set(counter.clone(),json!({"reservedBytes":sum(count(counter,"reservedBytes")?-count(&r["amounts"],kind)?)?,"version":sum(count(counter,"version")?+1)?})),Some(counter)));
                }
            }
            let result = if let Some(r) = &saved
                && count(&r["amounts"], "credits")? > 0
            {
                self.credits.settle(scope,r["creditReservationId"].as_str().unwrap(),&json!({"outcome":"RELEASE","quantityUsed":0,"observedAt":at,"additionalWrites":writes})).await.map(|_|())
            } else {
                self.execute(writes).await
            };
            match result {
                Ok(()) => {
                    let current = self.receipt(creator, scope, key).await?.ok_or_else(|| {
                        Error::invalid("The actual unissued financial closure is unavailable")
                    })?;
                    return prove(&current);
                }
                Err(e) => {
                    if let Some(current) = self.receipt(creator, scope, key).await?
                        && current["state"] == "CLOSED"
                    {
                        return prove(&current);
                    }
                    if !retry(&e) || attempt == 4 {
                        return Err(e);
                    }
                }
            }
        }
        Ok(())
    }
}
