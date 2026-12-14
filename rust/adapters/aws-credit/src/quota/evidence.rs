use super::*;

// DynamoDB maps have no defined iteration order. Keep the exact field set
// even when another dependency enables serde_json's preserve_order feature.
fn complete_amounts(amounts: &Value) -> bool {
    amounts.as_object().is_some_and(|fields| {
        fields.len() == 3
            && ["credits", "delivery", "storage"]
                .iter()
                .all(|k| fields.contains_key(*k))
    })
}

#[test]
fn amounts_require_exact_fields_in_any_order() {
    let reversed = json!({"storage":4,"delivery":2,"credits":1});
    assert_eq!(
        reversed.as_object().unwrap().keys().next().unwrap(),
        "storage"
    );
    assert!(complete_amounts(&reversed));
    assert!(complete_amounts(
        &json!({"credits":1,"delivery":2,"storage":4})
    ));
    assert!(!complete_amounts(&json!({"credits":1,"storage":4})));
    assert!(!complete_amounts(
        &json!({"credits":1,"storage":4,"other":0})
    ));
    assert!(!complete_amounts(
        &json!({"credits":1,"storage":4,"delivery":2,"other":0})
    ));
    assert!(!complete_amounts(&Value::Null));
}

pub(super) fn removal_identity(v: &Value) -> bool {
    if !v.is_object() || !v["home"].is_object() {
        return false;
    }
    [
        v.get("creatorId"),
        v.get("creatorCreatedAt"),
        v.get("creatorBirthFingerprint"),
        v.get("ownerUserId"),
        v.get("operationId"),
        v["home"].get("instanceId"),
        v["home"].get("cellId"),
        v["home"].get("region"),
    ]
    .iter()
    .all(|v| {
        v.and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty() && js_trim(s) == s)
    }) && instant(&v["creatorCreatedAt"])
        && hex(&v["creatorBirthFingerprint"])
}
impl<C: CreditPolicy, P: Policy, N: Fn() -> String> Quota<C, P, N> {
    pub(super) async fn control(&self, creator: &str) -> Result<Option<Value>> {
        if !id(creator) {
            return Err(Error::invalid("The actual financial Creator is required"));
        }
        self.region()?;
        let Some(v) = self.get(&self.control_pk(creator), "ADMISSION").await? else {
            return Ok(None);
        };
        let open = v["state"] == "OPEN";
        let valid = v.is_object()
            && v["PK"] == self.control_pk(creator)
            && v["SK"] == "ADMISSION"
            && v["entityType"] == "MANAGED_CREATOR_QUOTA_CONTROL"
            && v["schemaVersion"] == 1
            && v["instanceId"] == self.instance
            && v["creatorId"] == creator
            && v["dataHomeRegion"] == self.region
            && count(&v, "version").is_ok_and(|n| n >= 1)
            && count(&v, "generation").is_ok()
            && matches!(
                v["state"].as_str(),
                Some("OPEN" | "PINNED" | "FINALIZED" | "RELEASED")
            )
            && v["history"]
                .as_array()
                .is_some_and(|a| a.iter().all(Value::is_object))
            && instant(&v["createdAt"])
            && instant(&v["updatedAt"])
            && (open
                || (removal_identity(&v["identity"])
                    && v["identity"]["creatorId"] == creator
                    && v["identity"]["home"]["instanceId"] == self.instance
                    && v["identity"]["home"]["region"] == self.region
                    && hex(&v["tokenHash"])
                    && v["financialScope"].is_object()))
            && (v["state"] != "FINALIZED" || instant(&v["finalizedAt"]))
            && (v["state"] != "RELEASED" || instant(&v["releasedAt"]));
        if !valid {
            return Err(Error::invalid(
                "The actual regional quota admission/removal control requires reconciliation",
            ));
        }
        if let Some(s) = truthy_field(&v, "financialScope") {
            scope_key(s)?;
        }
        Ok(Some(v))
    }
    pub(super) async fn counter(
        &self,
        creator: &str,
        scope: &Value,
        kind: &str,
        period: &Value,
    ) -> Result<Option<Value>> {
        let pk = self.pk(creator, scope);
        let sk = if kind == "storage" {
            "STORAGE".into()
        } else {
            format!("DELIVERY#{}", period["key"].as_str().unwrap())
        };
        for refresh in 0..2 {
            let marker_sk = format!("BASELINE#{sk}");
            let (value, marker) = tokio::try_join!(self.get(&pk, &sk), self.get(&pk, &marker_sk))?;
            if value.is_none() && marker.is_none() {
                return Ok(None);
            }
            let (Some(v), Some(m)) = (value, marker) else {
                if refresh == 0 {
                    continue;
                }
                return Err(Error::invalid("CAPACITY_BASELINE_RECONCILIATION_REQUIRED"));
            };
            let expected = if kind == "storage" {
                Value::Null
            } else {
                period.clone()
            };
            if v["PK"] != pk
                || v["SK"] != sk
                || v["entityType"] != "MANAGED_USAGE_CAPACITY"
                || v["schemaVersion"] != 2
                || v["creatorId"] != creator
                || !same(&v["scope"], scope)
                || v["kind"] != kind
                || !same(&v["period"], &expected)
                || !hex(&v["baselineHash"])
                || count(&v, "version").is_err()
                || count(&v, "version")? < 1
                || m["PK"] != pk
                || m["SK"] != marker_sk
                || m["entityType"] != "MANAGED_USAGE_BASELINE"
                || m["schemaVersion"] != 2
                || m["version"] != 1
                || m["baselineHash"] != v["baselineHash"]
            {
                return Err(Error::invalid("Invalid managed capacity evidence"));
            }
            sum(count(&v, "usedBytes")? + count(&v, "reservedBytes")?)?;
            return Ok(Some(v));
        }
        unreachable!()
    }
    pub(super) async fn receipt(
        &self,
        creator: &str,
        scope: &Value,
        key: &str,
    ) -> Result<Option<Value>> {
        let pk = self.pk(creator, scope);
        let sk = format!("RESERVATION#{}", hash(&json!(key)));
        let mut refreshed = false;
        loop {
            let Some(v) = self.get(&pk, &sk).await? else {
                return Ok(None);
            };
            if matches!(
                v["entityType"].as_str(),
                Some("MANAGED_STORAGE_RESERVATION_CLOSED" | "MANAGED_UNISSUED_RESERVATION_CLOSED")
            ) {
                self.prove_closure(creator, scope, key, &v).await?;
                return Ok(Some(v));
            }
            if v["PK"] != pk
                || v["SK"] != sk
                || v["entityType"] != "MANAGED_USAGE_RESERVATION"
                || v["schemaVersion"] != 2
                || v["creatorId"] != creator
                || v["key"] != key
                || !identifier(&v["operation"])
                || !same(&v["scope"], scope)
                || !valid_period(&v["period"])
                || !contains(&v["period"], &v["observedAt"])
                || !instant(&v["observedAt"])
                || !v["amounts"].is_object()
                || !matches!(v["state"].as_str(), Some("RESERVED" | "SETTLED"))
                || v["version"] != if v["state"] == "RESERVED" { 1 } else { 2 }
                || v["creditReservationId"]
                    != format!("quota:{}", hash(&json!([self.instance, creator, key])))
            {
                return Err(Error::invalid("Invalid managed quota receipt"));
            }
            if !complete_amounts(&v["amounts"]) {
                return Err(Error::invalid("Invalid managed quota amounts"));
            }
            for n in v["amounts"].as_object().unwrap().values() {
                required(n, false)?;
            }
            if v["requestHash"] != request_hash(creator, key, &v["operation"], &v["amounts"]) {
                return Err(Error::invalid("Managed quota request evidence conflicts"));
            }
            let settlement = v.get("settlement");
            if if v["state"] == "RESERVED" {
                settlement.is_some()
            } else {
                settlement.is_none_or(|s| {
                    !s.is_object()
                        || !instant(&s["settledAt"])
                        || !instant(&s["observedAt"])
                        || s["settledAt"].as_str() < v["observedAt"].as_str()
                        || s["observedAt"].as_str() > s["settledAt"].as_str()
                        || s.get("observationProvided").is_some_and(|x| *x != true)
                        || s["hash"]
                            != settlement_hash(
                                &v["operation"],
                                &s["amounts"],
                                if s["observationProvided"] == true {
                                    Some(&s["observedAt"])
                                } else {
                                    None
                                },
                            )
                })
            } {
                return Err(Error::invalid("Invalid managed quota settlement evidence"));
            }
            if let Some(s) = settlement {
                for k in ["credits", "storage", "delivery"] {
                    required(&s["amounts"][k], k == "storage")?;
                }
                if !valid_period(&s["deliveryPeriod"])
                    || (count(&s["amounts"], "delivery")? > 0
                        && (s["observationProvided"] != true
                            || !contains(&s["deliveryPeriod"], &s["observedAt"])))
                {
                    return Err(Error::invalid("Invalid delivery observation evidence"));
                }
                if ["credits", "storage", "delivery"].iter().any(|k| {
                    required(&s["amounts"][*k], *k == "storage").unwrap()
                        > count(&v["amounts"], k).unwrap()
                }) || !same(
                    &s["events"],
                    &json!(events(&v, &s["amounts"], &s["observedAt"])?),
                ) {
                    return Err(Error::invalid("Managed quota settlement usage conflicts"));
                }
                for event in s["events"].as_array().unwrap() {
                    if !self.credits.ledger().verify_usage(scope, event).await? {
                        return Err(Error::invalid("Managed quota byte evidence is unavailable"));
                    }
                }
            }
            if count(&v["amounts"], "credits")? > 0 {
                let financial = self
                    .credits
                    .get(scope, v["creditReservationId"].as_str().unwrap())
                    .await?;
                let used = settlement
                    .map(|s| count(&s["amounts"], "credits"))
                    .transpose()?
                    .unwrap_or(0);
                let expected_state = if v["state"] == "RESERVED" {
                    "RESERVED"
                } else if used > 0 {
                    "COMMITTED"
                } else {
                    "RELEASED"
                };
                let conflict = financial.as_ref().is_none_or(|f| {
                    f["quantity"] != v["amounts"]["credits"]
                        || f["referenceId"] != v["creditReservationId"]
                        || f["createdAt"] != v["observedAt"]
                        || f["state"] != expected_state
                        || settlement.is_some_and(|s| {
                            f["settledAt"] != s["settledAt"]
                                || f.get("committedQuantity")
                                    .map(|n| integer(n, false))
                                    .transpose()
                                    .ok()
                                    .flatten()
                                    .unwrap_or_else(|| {
                                        if f["state"] == "COMMITTED" {
                                            count(f, "quantity").unwrap()
                                        } else {
                                            0
                                        }
                                    })
                                    != used
                                || !same(f.get("usageEvents").unwrap_or(&json!([])), &s["events"])
                        })
                });
                if conflict {
                    if !refreshed
                        && let Some(latest) = self.get(&pk, &sk).await?
                        && latest["version"].as_f64() > v["version"].as_f64()
                    {
                        refreshed = true;
                        continue;
                    }
                    return Err(Error::invalid("Managed quota credit evidence conflicts"));
                }
            }
            return Ok(Some(v));
        }
    }
    async fn prove_closure(
        &self,
        creator: &str,
        scope: &Value,
        key: &str,
        v: &Value,
    ) -> Result<()> {
        let previous = v.get("previousReservation");
        let a = &v["amounts"];
        let storage = v["entityType"] == "MANAGED_STORAGE_RESERVATION_CLOSED";
        if v["PK"] != self.pk(creator, scope)
            || v["SK"] != format!("RESERVATION#{}", hash(&json!(key)))
            || v["schemaVersion"] != 1
            || v["creatorId"] != creator
            || v["key"] != key
            || v["state"] != "CLOSED"
            || !identifier(&v["operation"])
            || !same(&v["scope"], scope)
            || !a.is_object()
            || (storage && (a["credits"] != 0 || a["delivery"] != 0))
            || !complete_amounts(a)
            || v["requestHash"] != request_hash(creator, key, &v["operation"], a)
            || !identifier(&v["closure"]["proofId"])
            || !instant(&v["closure"]["observedAt"])
            || !instant(&v["closure"]["closedAt"])
            || v["closure"]["observedAt"].as_str() > v["closure"]["closedAt"].as_str()
            || v["version"] != if previous.is_some() { 2 } else { 1 }
            || previous.is_some_and(|p| {
                !valid_period(&p["period"])
                    || !instant(&p["observedAt"])
                    || !contains(&p["period"], &p["observedAt"])
                    || p["observedAt"].as_str() > v["closure"]["closedAt"].as_str()
            })
        {
            return Err(Error::invalid("Invalid storage reservation closure"));
        }
        for n in a.as_object().unwrap().values() {
            required(n, false)?;
        }
        if !storage {
            let original = v.get("originalReservation");
            if original.is_some() != previous.is_some()
                || original.is_some_and(|o| {
                    o["entityType"] != "MANAGED_USAGE_RESERVATION"
                        || o["schemaVersion"] != 2
                        || o["state"] != "RESERVED"
                        || o["version"] != 1
                        || o["creatorId"] != creator
                        || o["key"] != key
                        || o["operation"] != v["operation"]
                        || o["PK"] != v["PK"]
                        || o["SK"] != v["SK"]
                        || !same(&o["scope"], scope)
                        || !same(&o["amounts"], a)
                        || o["requestHash"] != v["requestHash"]
                        || !valid_period(&o["period"])
                        || !instant(&o["observedAt"])
                        || !contains(&o["period"], &o["observedAt"])
                        || !same(
                            previous.unwrap(),
                            &json!({"observedAt":o["observedAt"],"period":o["period"]}),
                        )
                        || o["creditReservationId"]
                            != format!("quota:{}", hash(&json!([self.instance, creator, key])))
                })
            {
                return Err(Error::invalid(
                    "The full actual original unissued reservation receipt differs",
                ));
            }
            if let Some(o) = original
                && count(&o["amounts"], "credits")? > 0
            {
                let f = self
                    .credits
                    .get(scope, o["creditReservationId"].as_str().unwrap())
                    .await?;
                if f.as_ref().is_none_or(|f| {
                    f["state"] != "RELEASED"
                        || f["quantity"] != o["amounts"]["credits"]
                        || f["referenceId"] != o["creditReservationId"]
                        || f["createdAt"] != o["observedAt"]
                        || f["settledAt"] != v["closure"]["closedAt"]
                }) {
                    return Err(Error::invalid(
                        "The actual original unissued credit release differs",
                    ));
                }
            }
        }
        Ok(())
    }
}
