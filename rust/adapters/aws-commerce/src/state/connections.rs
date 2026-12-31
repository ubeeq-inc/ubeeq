use super::*;
use ubeeq_commerce::management::{
    Manager,
    connections::{Command, Completion, Decision, Receipt},
};
impl Records<'_> {
    /// Snapshot membership for the host's private credential scan.
    /// Do not expose the references. An absent reference alone never authorizes
    /// deletion. Restrict the scan to the deployment's immutable keys and
    /// recheck against a fresh transaction before any conditional removal.
    pub fn retained_credentials(&self, deployment: &str) -> Result<impl Fn(&str) -> bool + use<>> {
        self.retained_except_setup(deployment, None)
    }

    // Exclude only the exact setup already checked by the cleanup worker.
    // Active, retired and pending connection credentials always stay protected.
    pub(crate) fn retained_except_setup(
        &self,
        deployment: &str,
        except: Option<&str>,
    ) -> Result<impl Fn(&str) -> bool + use<>> {
        let uses = self.credential_uses(deployment, except)?;
        Ok(move |reference: &str| uses.contains_key(reference))
    }

    fn credential_uses(
        &self,
        deployment: &str,
        except: Option<&str>,
    ) -> Result<std::collections::BTreeMap<String, usize>> {
        if deployment.is_empty() || deployment != self.deployment {
            return Err(Error::ForeignScope);
        }
        let state = self.state.borrow();
        let mut keep = std::collections::BTreeMap::new();
        let mut retain = |reference: &V| {
            let value = reference
                .as_str()
                .filter(|value| !value.trim().is_empty())
                .ok_or(Error::InvalidRecord)?;
            *keep.entry(value.to_owned()).or_default() += 1;
            Ok(())
        };
        for (id, row) in state["connections"]
            .as_object()
            .ok_or(Error::InvalidRecord)?
        {
            self.validate(row, id)?;
            for field in ["credentialReference", "pendingCredentialReference"] {
                if let Some(value) = row.get(field) {
                    retain(value)?;
                }
            }
            for value in row["retiredCredentialReferences"]
                .as_array()
                .ok_or(Error::InvalidRecord)?
            {
                retain(value)?;
            }
        }
        let records = state["records"].as_object().ok_or(Error::InvalidRecord)?;
        if let Some(setups) = records.get("discordSetup") {
            for (id, row) in setups.as_object().ok_or(Error::InvalidRecord)? {
                self.validate(row, id)?;
                if except != Some(id.as_str()) {
                    retain(&row["credentialReference"])?;
                }
            }
        }
        Ok(keep)
    }

    /// Under the connection lease, check again immediately before removing
    /// the observed object. A single use is safe only when it is the exact
    /// pending retirement in the receipt. Count aliases even on the same row.
    pub fn can_retire_paypal_credential(
        &self,
        manager: &Manager<'_>,
        env: &str,
        prior: &Receipt,
        reference: &str,
    ) -> Result<bool> {
        Ok(
            self.exclusive_payment_credential(manager, env, prior, reference)?
                && prior.retired()?.iter().any(|r| r == reference),
        )
    }

    /// Before using the receipt's selected credential to remove a webhook,
    /// verify that no other connection or role setup owns the same object.
    pub fn can_disconnect_paypal_credential(
        &self,
        manager: &Manager<'_>,
        env: &str,
        prior: &Receipt,
    ) -> Result<bool> {
        let Some(reference) = prior.credential() else {
            return Ok(false);
        };
        Ok(
            self.exclusive_payment_credential(manager, env, prior, reference)?
                && prior.disconnect_ready(self)?,
        )
    }

    fn exclusive_payment_credential(
        &self,
        manager: &Manager<'_>,
        env: &str,
        prior: &Receipt,
        reference: &str,
    ) -> Result<bool> {
        if !reference
            .strip_prefix(self.deployment)
            .is_some_and(|s| s.starts_with('/') && s.len() > 1)
        {
            return Err(Error::ForeignScope);
        }
        if !self.state.borrow()["audits"].is_array() {
            return Err(Error::InvalidRecord);
        }
        if !manager.connection_matches(self, &self.state.borrow()["connections"], env, prior)? {
            return Ok(false);
        }
        Ok(self.credential_uses(self.deployment, None)?.get(reference) == Some(&1))
    }

    /// Background work is derived exclusively from persisted ownership.
    pub fn paypal_maintenance(
        &self,
        now: time::OffsetDateTime,
    ) -> Result<Vec<(String, String, String)>> {
        let state = self.state.borrow();
        let mut result = vec![];
        for (id, row) in state["connections"]
            .as_object()
            .ok_or(Error::InvalidRecord)?
        {
            if row["retiredCredentialReferences"]
                .as_array()
                .is_some_and(|v| !v.is_empty())
                || ubeeq_commerce::management::connections::migration_due(row, now)?
            {
                self.validate(row, id)?;
                let owner = row["ownerId"].as_str().ok_or(Error::InvalidRecord)?;
                let env = row["environment"].as_str().ok_or(Error::InvalidRecord)?;
                result.push((owner.to_owned(), env.to_owned(), id.to_owned()));
            }
        }
        Ok(result)
    }
    pub fn paypal_connections(
        &self,
        manager: &Manager<'_>,
        env: &str,
        selected: Option<&str>,
    ) -> Result<Decision<V>> {
        manager.connections(self, &self.state.borrow()["connections"], env, selected)
    }
    pub fn change_paypal(
        &self,
        manager: &Manager<'_>,
        env: &str,
        command: Command<'_>,
        now: time::OffsetDateTime,
    ) -> Result<Decision<Receipt>> {
        // A new payment connection must never take over another writer's
        // credential, including one awaiting removal. Recheck retirement at
        // acknowledgement time, even after a successful conditional delete.
        match &command {
            Command::Connect { reference, .. }
                if self.retained_credentials(self.deployment)?(reference) =>
            {
                return Ok(Err("connection_revision_conflict"));
            }
            Command::Complete {
                prior,
                outcome: Completion::Disconnected,
            } if prior.credential().is_some()
                && !self.can_disconnect_paypal_credential(manager, env, prior)? =>
            {
                return Ok(Err("connection_revision_conflict"));
            }
            Command::Complete {
                prior,
                outcome: Completion::Retired(reference),
            } if !self.can_retire_paypal_credential(manager, env, prior, reference)? => {
                return Ok(Err("connection_revision_conflict"));
            }
            _ => {}
        }
        // Keep the order snapshot readable while the command checks for unsettled purchases.
        let mut changes = {
            let state = self.state.borrow();
            json!({"connections":state["connections"],"audits":[]})
        };
        let result = manager.change_connection(self, &mut changes, env, command, now)?;
        if result.is_ok() {
            let mut state = self.state.borrow_mut();
            state["audits"]
                .as_array_mut()
                .ok_or(Error::InvalidRecord)?
                .append(
                    changes["audits"]
                        .as_array_mut()
                        .ok_or(Error::InvalidRecord)?,
                );
            state["connections"] = changes["connections"].take();
        }
        Ok(result)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use time::OffsetDateTime;
    use ubeeq_commerce::mapping::Actor;
    fn db() -> Records<'static> {
        Records {
            deployment: "tenant",
            state: RefCell::new(json!({"connections":{},"audits":[],"records":{}})),
        }
    }
    #[test]
    fn credential_scan_includes_every_owner_environment_and_pending_cleanup() {
        let tx = db();
        {
            let mut data = tx.state.borrow_mut();
            data["connections"]["app"] = json!({"id":"app","deploymentId":"tenant","ownerId":"owner","environment":"live","credentialReference":"current","pendingCredentialReference":"next","retiredCredentialReferences":["old","older"]});
            data["connections"]["disabled"] = json!({"id":"disabled","deploymentId":"tenant","ownerId":"other","environment":"sandbox","state":"disconnected","retiredCredentialReferences":["retired"]});
            data["records"]["discordSetup"]["setup"] = json!({"id":"setup","deploymentId":"tenant","ownerId":"owner","environment":"sandbox","credentialReference":"setup-reference","expiresAt":"2020-01-01T00:00:00Z"});
        }
        let snapshot = tx.retained_credentials("tenant").unwrap();
        for reference in [
            "current",
            "next",
            "old",
            "older",
            "retired",
            "setup-reference",
        ] {
            assert!(snapshot(reference));
        }
        assert!(!snapshot("late"));
        tx.state.borrow_mut()["connections"]["app"]["pendingCredentialReference"] = json!("late");
        assert!(tx.retained_credentials("tenant").unwrap()("late"));
        assert!(!snapshot("late"));
        assert!(matches!(
            tx.retained_credentials("other"),
            Err(Error::ForeignScope)
        ));
    }

    #[test]
    fn credential_scan_rejects_incomplete_or_untrusted_ownership() {
        let tx = db();
        let app = json!({"id":"id","deploymentId":"tenant","ownerId":"owner","environment":"live","retiredCredentialReferences":[]});
        for (field, value) in [
            ("deploymentId", json!("elsewhere")),
            ("id", json!("other")),
            ("ownerId", json!("")),
            ("retiredCredentialReferences", json!([1])),
            ("retiredCredentialReferences", V::Null),
            ("pendingCredentialReference", json!("  ")),
            ("credentialReference", json!({})),
        ] {
            let mut row = app.clone();
            row[field] = value;
            tx.state.borrow_mut()["connections"]["id"] = row;
            assert!(tx.retained_credentials("tenant").is_err(), "{field}");
        }
        tx.state.borrow_mut()["connections"] = json!({});
        for setups in [V::Null, json!([]), json!({"id":app})] {
            tx.state.borrow_mut()["records"]["discordSetup"] = setups;
            assert!(tx.retained_credentials("tenant").is_err());
        }
    }

    fn manager(owner: &'static str) -> Manager<'static> {
        Manager::authorize(
            Actor {
                deployment: "tenant",
                subject: "operator",
                owner,
            },
            |_| true,
        )
        .unwrap()
    }
    fn change(tx: &Records<'_>, cmd: Command<'_>) -> Decision<Receipt> {
        tx.change_paypal(
            &manager("writer"),
            "sandbox",
            cmd,
            OffsetDateTime::UNIX_EPOCH,
        )
        .unwrap()
    }
    fn start<'a>(input: &'a V, reference: &'a str) -> Command<'a> {
        Command::Connect {
            input,
            callback_base: "https://api.example.test/prefix/",
            reference,
        }
    }
    fn finish(tx: &Records<'_>, prior: &Receipt) -> Decision<Receipt> {
        change(
            tx,
            Command::Complete {
                prior,
                outcome: Completion::Configured {
                    webhook: "hook",
                    events: &["event".into()],
                    ready: true,
                },
            },
        )
    }
    fn rotated(tx: &Records<'_>) -> Receipt {
        let first = change(
            tx,
            start(
                &json!({"clientId":"client12345","label":"Store"}),
                "tenant/old",
            ),
        )
        .unwrap();
        finish(tx, &first).unwrap();
        let next = change(tx, start(&json!({}), "tenant/current")).unwrap();
        finish(tx, &next).unwrap()
    }
    fn retire<'a>(prior: &'a Receipt) -> Command<'a> {
        Command::Complete {
            prior,
            outcome: Completion::Retired("tenant/old"),
        }
    }
    #[test]
    fn disconnect_requires_a_current_command_with_an_exclusive_grant() {
        let tx = db();
        let manager = manager("writer");
        let configured = rotated(&tx);
        let pending = change(&tx, Command::Disconnect { id: None }).unwrap();
        let can = |receipt: &Receipt| {
            tx.can_disconnect_paypal_credential(&manager, "sandbox", receipt)
                .unwrap()
        };
        assert!(!can(&configured));
        assert!(can(&pending));
        let alias = json!({"deploymentId":"tenant","ownerId":"other","environment":"live","credentialReference":"tenant/current","id":"shared"});
        tx.state.borrow_mut()["records"]["discordSetup"]["shared"] = alias;
        assert!(!can(&pending));
        let complete = || {
            change(
                &tx,
                Command::Complete {
                    prior: &pending,
                    outcome: Completion::Disconnected,
                },
            )
        };
        assert_eq!(complete().err(), Some("connection_revision_conflict"));
        tx.state.borrow_mut()["records"]["discordSetup"] = json!({});
        let app = pending.public_status().unwrap()["id"].clone();
        tx.state.borrow_mut()["records"]["checkout"]["order"] = json!({"deploymentId":"tenant","ownerId":"writer","environment":"sandbox","id":"order","connectionId":app,"state":"completed","billing":{},"subscriptionState":"ACTIVE"});
        assert!(!can(&pending));
        assert_eq!(complete().err(), Some("connection_revision_conflict"));
        tx.state.borrow_mut()["records"]["checkout"]["order"]["subscriptionState"] =
            json!("CANCELLED");
        assert!(can(&pending));
        let updated = change(&tx, Command::Disconnect { id: None }).unwrap();
        assert!(!can(&pending));
        assert!(can(&updated));
    }

    #[test]
    fn retirement_requires_an_exact_current_receipt_and_authority() {
        let tx = db();
        let prior = rotated(&tx);
        let can = |owner, env, reference| {
            tx.can_retire_paypal_credential(&manager(owner), env, &prior, reference)
        };
        assert!(can("writer", "sandbox", "tenant/old").unwrap());
        assert!(!can("writer", "sandbox", "tenant/current").unwrap());
        assert!(!can("writer", "sandbox", "tenant/absent").unwrap());
        assert!(matches!(
            can("other", "sandbox", "tenant/old"),
            Err(Error::ForeignScope)
        ));
        assert!(matches!(
            can("writer", "live", "tenant/old"),
            Err(Error::ForeignScope)
        ));
        assert!(matches!(
            can("writer", "sandbox", "different/old"),
            Err(Error::ForeignScope)
        ));

        let status = prior.public_status().unwrap();
        let id = status["id"].as_str().unwrap();
        tx.state.borrow_mut()["connections"][id]["label"] = json!("Edited without a revision");
        assert!(!can("writer", "sandbox", "tenant/old").unwrap());
        let before = tx.state.borrow().clone();
        assert_eq!(
            change(&tx, retire(&prior)).err(),
            Some("connection_revision_conflict")
        );
        assert_eq!(*tx.state.borrow(), before);
    }
    #[test]
    fn shared_retirements_cannot_be_confirmed_or_reassigned() {
        for (field, value) in [
            ("credentialReference", json!("tenant/old")),
            ("pendingCredentialReference", json!("tenant/old")),
            ("retiredCredentialReferences", json!(["tenant/old"])),
            ("discordSetup", json!("tenant/old")),
        ] {
            let tx = db();
            let prior = rotated(&tx);
            let can = || {
                tx.can_retire_paypal_credential(&manager("writer"), "sandbox", &prior, "tenant/old")
            };
            assert!(can().unwrap());
            {
                let mut data = tx.state.borrow_mut();
                let mut other = json!({"id":"sibling","deploymentId":"tenant","ownerId":"another","environment":"live","retiredCredentialReferences":[]});
                if field == "discordSetup" {
                    other["credentialReference"] = value;
                    data["records"]["discordSetup"]["sibling"] = other;
                } else {
                    other[field] = value;
                    data["connections"]["sibling"] = other;
                }
            }
            assert!(!can().unwrap(), "{field}");
            let before = tx.state.borrow().clone();
            assert_eq!(
                change(&tx, retire(&prior)).err(),
                Some("connection_revision_conflict")
            );
            assert_eq!(
                change(&tx, start(&json!({}), "tenant/old")).err(),
                Some("connection_revision_conflict")
            );
            assert_eq!(*tx.state.borrow(), before);
        }
    }
    #[test]
    fn malformed_aliases_and_duplicate_retirements_stay_pending() {
        let tx = db();
        let prior = rotated(&tx);
        let status = prior.public_status().unwrap();
        let id = status["id"].as_str().unwrap();
        tx.state.borrow_mut()["connections"][id]["retiredCredentialReferences"] =
            json!(["tenant/old", "tenant/old"]);
        let duplicate = change(&tx, Command::Maintain { id }).unwrap();
        assert!(
            !tx.can_retire_paypal_credential(
                &manager("writer"),
                "sandbox",
                &duplicate,
                "tenant/old"
            )
            .unwrap()
        );
        assert_eq!(
            change(&tx, retire(&duplicate)).err(),
            Some("connection_revision_conflict")
        );
        tx.state.borrow_mut()["records"]["discordSetup"] = V::Null;
        assert!(matches!(
            tx.can_retire_paypal_credential(
                &manager("writer"),
                "sandbox",
                &duplicate,
                "tenant/old"
            ),
            Err(Error::InvalidRecord)
        ));
    }
    #[test]
    fn retirement_requires_a_writable_revision_and_audit_log() {
        for malformed in [V::Null, json!(0), json!(u64::MAX), json!("1")] {
            let tx = db();
            let status = rotated(&tx).public_status().unwrap();
            let id = status["id"].as_str().unwrap();
            tx.state.borrow_mut()["connections"][id]["revision"] = malformed;
            let prior = change(&tx, Command::Maintain { id }).unwrap();
            assert!(matches!(
                tx.can_retire_paypal_credential(
                    &manager("writer"),
                    "sandbox",
                    &prior,
                    "tenant/old"
                ),
                Err(Error::InvalidRecord)
            ));
        }
        let tx = db();
        let prior = rotated(&tx);
        tx.state.borrow_mut()["audits"] = V::Null;
        assert!(matches!(
            tx.can_retire_paypal_credential(&manager("writer"), "sandbox", &prior, "tenant/old"),
            Err(Error::InvalidRecord)
        ));
    }

    #[test]
    fn confirmed_retirement_cannot_be_replayed() {
        let tx = db();
        let prior = rotated(&tx);
        let clean = change(&tx, retire(&prior)).unwrap();
        assert!(clean.retired().unwrap().is_empty());
        assert!(
            !tx.can_retire_paypal_credential(&manager("writer"), "sandbox", &prior, "tenant/old")
                .unwrap()
        );
        assert_eq!(
            change(&tx, retire(&prior)).err(),
            Some("connection_revision_conflict")
        );
        let data = tx.state.borrow();
        let audits: Vec<_> = data["audits"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["action"] == "paypal.credential_retired")
            .collect();
        assert_eq!(audits.len(), 1);
        assert!(!audits[0].to_string().contains("tenant/old"));
    }
    #[test]
    fn rotation_retry_stale_result_and_retirement() {
        let tx = db();
        let first = change(
            &tx,
            start(
                &json!({"clientId":"secretClient1234","label":" First "}),
                "tenant/initial",
            ),
        )
        .unwrap();
        let stored = finish(&tx, &first).unwrap();
        let status = stored.public_status().unwrap();
        assert_eq!(status["maskedClientId"], "••••1234");
        assert_eq!(status["state"], "configured");
        assert_eq!(status["label"], "First");
        assert!(!status.to_string().contains("secretClient"));
        assert!(!status.to_string().contains("tenant/initial"));
        assert!(
            stored
                .callback()
                .unwrap()
                .starts_with("https://api.example.test/prefix/api/webhooks/paypal/")
        );
        let id = status["id"].as_str().unwrap();
        let pending = change(&tx, start(&json!({}), "tenant/second")).unwrap();
        assert_eq!(pending.credential(), Some("tenant/initial"));
        assert_eq!(pending.public_status().unwrap()["acceptsCheckouts"], false);
        let failed = change(
            &tx,
            Command::Complete {
                prior: &pending,
                outcome: Completion::Failed("provider_outcome_unknown"),
            },
        )
        .unwrap();
        assert_eq!(failed.credential(), Some("tenant/initial"));
        assert_eq!(
            finish(&tx, &pending).err(),
            Some("connection_revision_conflict")
        );
        let retry = change(&tx, start(&json!({}), "tenant/third")).unwrap();
        let current = finish(&tx, &retry).unwrap();
        assert_eq!(current.credential(), Some("tenant/third"));
        assert_eq!(
            current.retired().unwrap(),
            vec!["tenant/second", "tenant/initial"]
        );
        let cleaned = change(
            &tx,
            Command::Complete {
                prior: &current,
                outcome: Completion::Retired("tenant/initial"),
            },
        )
        .unwrap();
        assert_eq!(cleaned.retired().unwrap(), vec!["tenant/second"]);
        let rename = Command::Rename {
            id,
            label: " Renamed ",
        };
        let row = change(&tx, rename).unwrap();
        assert_eq!(row.public_status().unwrap()["label"], "Renamed");
        assert_eq!(
            tx.paypal_connections(&manager("other"), "sandbox", Some(id))
                .unwrap()
                .err(),
            Some("connection_not_found")
        );
        assert_eq!(
            tx.paypal_connections(&manager("writer"), "live", Some(id))
                .unwrap()
                .err(),
            Some("connection_not_found")
        );
        let state = tx.state.borrow();
        assert_eq!(state["connections"][id]["revision"], 8);
        assert_eq!(state["audits"].as_array().unwrap().len(), 8);
        assert_eq!(state["audits"][3]["code"], "provider_outcome_unknown");
    }
    #[test]
    fn migration_selection_and_unconfirmed_subscriptions() {
        let tx = db();
        let first = change(&tx, start(&json!({"clientId":"one"}), "tenant/a")).unwrap();
        let old = finish(&tx, &first).unwrap().public_status().unwrap();
        let id = old["id"].as_str().unwrap();
        for (input, code) in [
            (
                json!({"clientId":"one","createNew":true}),
                "connection_already_exists",
            ),
            (
                json!({"clientId":"two"}),
                "app_replacement_requires_migration",
            ),
            (
                json!({"clientId":"two","migrationUntil":"1971-01-02T00:00:00Z"}),
                "invalid_migration_deadline",
            ),
        ] {
            assert_eq!(change(&tx, start(&input, "tenant/b")).err(), Some(code));
        }
        let replacement = change(
            &tx,
            start(
                &json!({"clientId":"two","migrationUntil":"1970-01-02T00:00:00Z"}),
                "tenant/b",
            ),
        )
        .unwrap();
        assert_eq!(replacement.client().unwrap(), "two");
        assert_eq!(
            tx.state.borrow()["connections"][id]["acceptsCheckouts"],
            false
        );
        assert_eq!(
            change(&tx, Command::Rename { id, label: "bad" }).err(),
            Some("connection_not_found")
        );
        change(
            &tx,
            start(&json!({"clientId":"three","createNew":true}), "tenant/c"),
        )
        .unwrap();
        assert_eq!(
            change(&tx, start(&json!({}), "tenant/d")).err(),
            Some("connection_selection_required")
        );
        assert!(
            tx.paypal_connections(&manager("writer"), "sandbox", None)
                .unwrap()
                .unwrap()
                .get("connection")
                .is_none()
        );
        tx.state.borrow_mut()["records"]["checkout"]["order"] = json!({"id":"order","deploymentId":"tenant","ownerId":"writer","environment":"sandbox","connectionId":id,"state":"completed","billing":"month","subscriptionState":"ACTIVE"});
        assert_eq!(
            change(&tx, Command::Disconnect { id: Some(id) }).err(),
            Some("unconfirmed_orders_require_reconciliation")
        );
        let late = OffsetDateTime::UNIX_EPOCH + time::Duration::days(2);
        assert_eq!(
            tx.paypal_maintenance(late).unwrap(),
            [("writer".into(), "sandbox".into(), id.to_owned())]
        );
        let maintain = || {
            tx.change_paypal(
                &manager("writer"),
                "sandbox",
                Command::Maintain { id },
                late,
            )
            .unwrap()
            .unwrap()
        };
        let blocked = maintain();
        assert_eq!(
            blocked.public_status().unwrap()["lastError"],
            "migration_orders_require_reconciliation"
        );
        let audits = tx.state.borrow()["audits"].clone();
        assert!(!maintain().disconnect_pending());
        assert_eq!(tx.state.borrow()["audits"], audits);
        tx.state.borrow_mut()["records"]["checkout"]["order"]["subscriptionState"] =
            json!("CANCELLED");
        let pending = maintain();
        assert!(pending.disconnect_pending());
        let done = change(
            &tx,
            Command::Complete {
                prior: &pending,
                outcome: Completion::Disconnected,
            },
        )
        .unwrap();
        assert_eq!(done.public_status().unwrap()["state"], "disconnected");
        assert_eq!(done.retired().unwrap(), vec!["tenant/a"]);
        assert!(done.credential().is_none());
    }
}
