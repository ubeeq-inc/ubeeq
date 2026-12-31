use super::*;
use ubeeq_commerce::management::{
    Manager,
    connections::{Command, Decision, Receipt},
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
        if deployment.is_empty() || deployment != self.deployment {
            return Err(Error::ForeignScope);
        }
        let state = self.state.borrow();
        let mut keep = std::collections::BTreeSet::new();
        let mut retain = |reference: &V| {
            let value = reference
                .as_str()
                .filter(|value| !value.trim().is_empty())
                .ok_or(Error::InvalidRecord)?;
            keep.insert(value.to_owned());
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
        Ok(move |reference: &str| keep.contains(reference))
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
    use ubeeq_commerce::{management::connections::Completion, mapping::Actor};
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
