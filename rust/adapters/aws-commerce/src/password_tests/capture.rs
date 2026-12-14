use super::*;
use ubeeq_commerce::{
    Transaction,
    capture::{Host, Observation, run_next},
};

fn setup() -> (Repo, String) {
    let (mut repo, _) = fixture(false);
    let id =
        checksum(&json!(["job", "tenant", "writer", "sandbox", "capture", "order"]).to_string());
    let row = |key: &str| json!({"deploymentId":"tenant","environment":"sandbox","ownerId":"writer","id":key,"merchantId":"seller","connectionId":"app"});
    let mut order = row("order");
    order.as_object_mut().unwrap().extend(json!({"state":"pending","offerVersionId":"version","providerOrderId":"O-1","captureRequestId":"fixed","reference":"ref","amountMinor":1230,"currency":"USD","customerId":"member"}).as_object().unwrap().clone());
    let mut job = row(&id);
    job.as_object_mut().unwrap().extend(json!({"kind":"capture","state":"pending","referenceId":"order","attempts":0,"dueAt":"2025-01-01T00:00:00Z"}).as_object().unwrap().clone());
    repo.data["records"] = json!({"checkout":{"order":order},"offer":{"version":row("version")},"job":{(id.clone()):job}});
    (repo, id)
}

#[derive(Default)]
struct ProviderFixture {
    observations: usize,
    posts: usize,
    settlements: usize,
    existing: bool,
    unapproved: bool,
    fail_commit: bool,
    lose_reply: bool,
    hold: bool,
}
impl Host for ProviderFixture {
    type Approval<'a> = &'a str;
    fn eligible(&mut self, _: &Value, _: &Value) -> Result<()> {
        if self.hold {
            Err(Error::AccountInactive)
        } else {
            Ok(())
        }
    }
    fn observe<'a>(&mut self, order: &'a Value) -> Observation<&'a str> {
        self.observations += 1;
        if self.existing {
            return Observation::Evidence(vec![json!({"captureId":"C-1"})]);
        }
        if self.unapproved {
            return Observation::AwaitingApproval;
        }
        Observation::Approved(order["captureRequestId"].as_str().unwrap())
    }
    fn capture(&mut self, approval: &str, _: &Value) -> Result<Vec<Value>> {
        assert_eq!(approval, "fixed");
        self.posts += 1;
        if self.lose_reply {
            return Err(Error::Storage);
        }
        Ok(vec![json!({"captureId":"C-1"})])
    }
    fn settle(
        &mut self,
        tx: &impl Transaction,
        order: &Value,
        evidence: &[Value],
        _: OffsetDateTime,
    ) -> Result<()> {
        assert_eq!(evidence, [json!({"captureId":"C-1"})]);
        self.settlements += 1;
        let mut updated = order.clone();
        updated["state"] = json!("completed");
        tx.update("checkout", &updated)?;
        if self.fail_commit {
            return Err(Error::Storage);
        }
        Ok(())
    }
}

#[test]
fn lost_response_then_stale_approval_never_resends() {
    let (mut repo, id) = setup();
    let mut provider = ProviderFixture {
        lose_reply: true,
        ..Default::default()
    };
    run_next(&mut repo, "worker", clock, &mut provider).unwrap();
    assert_eq!(
        repo.data["records"]["job"][&id]["lastError"],
        "provider_outcome_unknown"
    );
    let later = || clock() + time::Duration::seconds(5);
    run_next(&mut repo, "new-worker", later, &mut provider).unwrap();
    assert_eq!(provider.posts, 1);
    assert_eq!(repo.data["records"]["audit"].as_object().unwrap().len(), 1);
    assert_eq!(repo.data["records"]["job"].as_object().unwrap().len(), 2);
    provider.existing = true;
    run_next(
        &mut repo,
        "next",
        || clock() + time::Duration::minutes(1),
        &mut provider,
    )
    .unwrap();
    assert_eq!(provider.posts, 1);
    assert_eq!(provider.settlements, 1);
    assert_eq!(repo.data["records"]["job"][&id]["state"], "done");
    assert_eq!(
        repo.data["records"]["checkout"]["order"]["state"],
        "completed"
    );
}
#[test]
fn failed_commit_rolls_back_order_then_settles_from_evidence() {
    let (mut repo, id) = setup();
    let mut provider = ProviderFixture {
        fail_commit: true,
        ..Default::default()
    };
    assert_eq!(
        run_next(&mut repo, "worker", clock, &mut provider),
        Err(Error::Storage)
    );
    assert_eq!(
        repo.data["records"]["checkout"]["order"]["state"],
        "pending"
    );
    assert_eq!(repo.data["records"]["job"][&id]["state"], "failed");
    provider.fail_commit = false;
    provider.existing = true;
    run_next(
        &mut repo,
        "worker",
        || clock() + time::Duration::minutes(1),
        &mut provider,
    )
    .unwrap();
    assert_eq!(provider.posts, 1);
    assert_eq!(repo.data["records"]["job"][&id]["state"], "done");
}
#[test]
fn holds_foreign_offers_and_unapproved_orders_do_not_capture() {
    let (mut repo, id) = setup();
    let mut provider = ProviderFixture {
        unapproved: true,
        ..Default::default()
    };
    run_next(&mut repo, "worker", clock, &mut provider).unwrap();
    assert_eq!(repo.data["records"]["job"][&id]["state"], "pending");
    assert_eq!(repo.data["records"]["job"].as_object().unwrap().len(), 1);
    provider.hold = true;
    assert_eq!(
        run_next(
            &mut repo,
            "worker",
            || clock() + time::Duration::seconds(3),
            &mut provider
        ),
        Err(Error::AccountInactive)
    );
    repo.data["records"]["offer"]["version"]["ownerId"] = json!("other");
    assert_eq!(
        run_next(
            &mut repo,
            "worker",
            || clock() + time::Duration::seconds(10),
            &mut provider
        ),
        Err(Error::ForeignScope)
    );
    assert_eq!(provider.observations, 1);
    assert_eq!(provider.posts, 0);
}

#[test]
fn expired_lease_cannot_send_or_finalize() {
    let (mut repo, id) = setup();
    let mut provider = ProviderFixture::default();
    let calls = std::cell::Cell::new(0);
    let expiring = || {
        let i = calls.get();
        calls.set(i + 1);
        if i < 2 {
            clock()
        } else {
            clock() + time::Duration::minutes(5)
        }
    };
    assert_eq!(
        run_next(&mut repo, "old", expiring, &mut provider),
        Err(Error::StaleRevision)
    );
    assert_eq!(provider.posts, 0);
    assert_eq!(repo.data["records"]["job"][&id]["state"], "running");
    run_next(
        &mut repo,
        "replacement",
        || clock() + time::Duration::minutes(6),
        &mut provider,
    )
    .unwrap();
    assert_eq!(provider.posts, 1);
    assert_eq!(repo.data["records"]["job"][&id]["state"], "done");
}
