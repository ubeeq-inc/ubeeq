//! Exercise the encrypted scheduler using synthetic, generation-fenced objects.
use super::*;
use serde_json::json;
use std::sync::{Arc, Mutex};
use ubeeq_aws_commerce::{
    StorageGuard,
    merchant::{Binding, Observed, Registration, Report, Vault},
};
use ubeeq_commerce::{Error, Result, Transaction, management::connections::Decision};

fn now() -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp_nanos(1_706_704_496_789_000_000).unwrap()
}

#[derive(Clone)]
struct Local {
    store: Arc<Store>,
    deployment: String,
    mode: String,
    pass: usize,
    calls: Arc<Mutex<Vec<String>>>,
}
impl Local {
    fn called(&self, call: &str) {
        self.calls.lock().unwrap().push(call.to_owned());
    }
    async fn change_during_read(&self, reference: &str) -> Result<()> {
        let kind = match self.mode.as_str() {
            "late-alias" => "discordSetup",
            "late-subscription" => "checkout",
            _ => return Ok(()),
        };
        self.store.transaction(|tx| {
            tx.insert(kind, &json!({
                "id":"concurrent", "deploymentId":self.deployment, "ownerId":"writer", "environment":"sandbox",
                "credentialReference":reference, "connectionId":"app", "state":"completed",
                "billing":"monthly", "subscriptionState":"ACTIVE"
            }), None)
        }).await
    }
}

impl Vault for Local {
    type Ticket = String;
    fn deployment(&self) -> &str {
        &self.deployment
    }

    async fn observe(&self, reference: &str) -> Result<Option<Observed<String>>> {
        let name = reference
            .strip_prefix(&format!("{}/", self.deployment))
            .unwrap();
        self.called(&format!("read:{name}"));
        if name == "old" && self.pass == 0 {
            self.change_during_read(reference).await?;
        }
        if name == "current" && self.pass == 0 && self.mode == "late-subscription" {
            self.change_during_read(reference).await?;
        }
        if self.mode == "lost-delete" && self.pass == 1 && name == "old" {
            return Ok(None);
        }
        let replaced = self.mode == "replacement" && self.pass > 0 && name == "old";
        let binding = Binding::from_ciphertext(
            "vault",
            reference,
            if replaced { b"replacement" } else { b"sealed" },
        )?;
        let id = if self.mode == "wrong-ticket" && name == "old" {
            "wrong"
        } else {
            reference
        };
        Ok(Some(Observed::new(id, binding, name.to_owned())))
    }

    async fn disconnect(
        &self,
        guard: &StorageGuard,
        reg: Registration<'_>,
        ticket: &String,
    ) -> Decision<()> {
        guard.verify_async().await.unwrap();
        assert_eq!(reg.environment, "sandbox");
        assert_eq!(reg.client_id, "client");
        assert_eq!(
            reg.callback,
            "https://api.example.test/api/webhooks/paypal/app"
        );
        assert_eq!(ticket, "current");
        self.called("reconcile");
        if self.mode == "lost-hook" && self.pass == 0 {
            Err("sensitive_provider_detail")
        } else {
            Ok(())
        }
    }

    async fn revoke(&self, ticket: String) -> Result<()> {
        self.called(&format!("delete:{ticket}"));
        if ticket == "old" && self.pass == 0 {
            match self.mode.as_str() {
                "replacement" => return Err(Error::StaleRevision),
                "lost-delete" => return Err(Error::Storage),
                _ => (),
            }
        }
        Ok(())
    }
}

pub(super) async fn check(store: Store, case: Value) {
    let mode = case["mode"].as_str().unwrap();
    let store = Arc::new(store);
    let mut fixture = Local {
        store: store.clone(),
        mode: mode.to_owned(),
        deployment: case["deployment"].as_str().unwrap().to_owned(),
        pass: 0,
        calls: Default::default(),
    };
    let foreign = Local {
        deployment: "other".to_owned(),
        ..fixture.clone()
    };
    assert_eq!(
        store.maintain_paypal(foreign, now).await,
        Err(Error::ForeignScope)
    );
    if mode == "scheduled" {
        let locked = fixture.clone();
        tokio::task::spawn_blocking(move || {
            let rt = tokio::runtime::Handle::current();
            let (_, locks) = locked.store.storage_repository(rt.clone());
            let guard = locks.acquire_connection("writer", "sandbox").unwrap();
            let result = rt
                .block_on(locked.store.maintain_paypal(locked.clone(), now))
                .unwrap();
            assert_eq!(
                result,
                Report {
                    selected: true,
                    retryable: 1,
                    ..Report::default()
                }
            );
            guard.verify_current().unwrap();
            assert!(locked.calls.lock().unwrap().is_empty());
        })
        .await
        .unwrap();
    }
    for pass in 0..2 {
        fixture.pass = pass;
        let report = store.maintain_paypal(fixture.clone(), now).await.unwrap();
        let counts = json!([
            report.selected,
            report.disconnected,
            report.retired,
            report.conflicts,
            report.retryable,
            report.deferred
        ]);
        assert_eq!(counts, case["reports"][pass], "{mode} {pass}");
    }
    assert_eq!(
        json!(*fixture.calls.lock().unwrap()),
        case["expectedCalls"],
        "{mode}"
    );
}
