use super::*;
use time::OffsetDateTime;
use ubeeq_commerce::member::{
    Authority, Config,
    session::{SessionAuthority, credentials::*},
};

struct Repo {
    data: Value,
    conflict: bool,
}
impl Repository for Repo {
    type Tx<'a> = Records<'a>;
    fn transaction<T>(&mut self, f: impl FnOnce(&Records<'_>) -> Result<T>) -> Result<T> {
        let tx = Records {
            deployment: "tenant",
            state: self.data.clone().into(),
        };
        let result = f(&tx)?;
        let next = tx.state.into_inner();
        if self.conflict && mutation(&next)["phase"] == "applied" {
            self.conflict = false;
            return Err(Error::StaleRevision);
        }
        self.data = next;
        Ok(result)
    }
}
fn mutation(data: &Value) -> &Value {
    &data["records"]["memberAccount"]["member"]["customerAccountLifecycle"]["password"]
}
fn clock() -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp(1735689600).unwrap()
}
fn fixture(setup: bool) -> (Repo, Provider) {
    let id = checksum(r#"["customer","subject"]"#);
    let row = |name: &str| json!({"deploymentId":"tenant","ownerId":id,"environment":"live","id":name,"accountUserId":"actor","customerId":id,"tokenHash":checksum("secret"),"createdAt":"2025-01-01T00:00:00Z","expiresAt":"2025-01-02T00:00:00Z"});
    let mut customer = row(&id);
    customer["subjectId"] = json!("subject");
    let data = json!({"records":{"customer":{(id.clone()):customer},"session":{"keep":row("keep"),"other":row("other")},
    "memberAccount":{"member":{"id":"member","deploymentId":"tenant","ownerId":"instance-customers","environment":"live","userId":"actor","provider":"cognito","email":"reader@example.test","commerceSubjectId":"subject","passwordSetupRequired":setup}}},"uniques":{}});
    (
        Repo {
            data,
            conflict: false,
        },
        Provider {
            setup,
            attempts: 0,
            mode: "ok",
            deny: false,
        },
    )
}
struct Provider {
    setup: bool,
    attempts: usize,
    mode: &'static str,
    deny: bool,
}
impl Authority for Provider {
    fn account(&mut self, user: &str) -> Result<Option<Value>> {
        Ok(Some(json!({"subjectId":user,"status":"active"})))
    }
    fn subject(&mut self, user: &str) -> Result<Option<Value>> {
        Ok(Some(
            json!({"id":user,"accountScope":"customer_account","emailVerified":true,"email":"reader@example.test"}),
        ))
    }
    fn profile(&mut self, user: &str) -> Result<Option<Value>> {
        Ok(Some(json!({"userId":user,"username":"reader"})))
    }
    fn create_profile_if_absent(&mut self, _: &Value) -> Result<Value> {
        panic!()
    }
}
impl SessionAuthority for Provider {
    fn ordinary_customer(&mut self, _: &str) -> Result<bool> {
        Ok(!self.deny)
    }
    fn current_identity(&mut self, user: &str) -> Result<Option<Value>> {
        Ok(Some(
            json!({"userId":user,"provider":"cognito","account":self.account(user)?,"accountScope":"customer_account","emailVerified":true,"email":"reader@example.test","passwordSetupRequired":self.setup,"standardSignInRequired":false}),
        ))
    }
    fn with_password_authority<T>(
        &mut self,
        _: &str,
        f: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        f(self)
    }
}
impl ManagedPasswordAuthority for Provider {
    fn apply_managed_password(
        &mut self,
        u: PasswordUpdate<'_>,
        accept: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<ProviderOutcome> {
        if self.mode == "lost-role" {
            self.deny = true
        }
        accept(self)?;
        self.attempts += 1;
        match self.mode {
            "unknown" => return Ok(ProviderOutcome::Unknown),
            "reject" => return Ok(ProviderOutcome::Rejected(Error::PasswordRequirements)),
            "deny-after" => self.deny = true,
            _ => {}
        }
        self.setup = false;
        Ok(ProviderOutcome::Applied(
            json!({"schemaVersion":1,"operationId":u.operation,"userId":u.user,"appliedAt":"2025-01-01T00:00:00Z","provider":"cognito","kind":if u.previous.is_some(){"change"}else{"initial"}}),
        ))
    }
}
fn update(repo: &mut Repo, authority: &mut Provider, previous: Option<&str>) -> Result<Value> {
    Passwords {
        repo,
        authority,
        config: &Config {
            provider: "cognito",
            ..Default::default()
        },
        rates: RateKeys::default(),
    }
    .update_managed("keep.secret", previous, "Synthetic new password", clock)
}
#[test]
fn initial_and_change_preserve_receipts_and_revoke_other_sessions() {
    let (mut db, mut user) = fixture(true);
    db.conflict = true;
    assert_eq!(
        update(&mut db, &mut user, None).unwrap()["passwordSetupRequired"],
        false
    );
    assert_eq!(user.attempts, 1);
    assert!(!db.conflict);
    assert!(db.data["records"]["session"]["other"].is_object());
    assert_eq!(
        update(&mut db, &mut user, Some("previous")).unwrap(),
        json!({"changed":true})
    );
    assert_eq!(user.attempts, 2);
    assert_eq!(mutation(&db.data)["phase"], "complete");
    assert_eq!(mutation(&db.data)["effect"]["kind"], "change");
    assert!(db.data["records"]["session"]["other"].is_null());
    assert!(db.data["records"]["session"]["keep"].is_object());
    let text = db.data.to_string();
    assert!(
        !text.contains("Synthetic new password")
            && !text.contains("previous")
            && !text.contains("keep.secret")
    );
}
#[test]
fn uncertainty_is_never_replayed_and_rejections_allow_a_new_attempt() {
    let (mut db, mut user) = fixture(true);
    user.mode = "reject";
    assert_eq!(
        update(&mut db, &mut user, None),
        Err(Error::PasswordRequirements)
    );
    assert_eq!(mutation(&db.data)["phase"], "not_applied");
    user.mode = "unknown";
    for _ in 0..2 {
        assert_eq!(
            update(&mut db, &mut user, None),
            Err(Error::PasswordRecoveryRequired)
        );
    }
    assert_eq!(mutation(&db.data)["phase"], "unknown");
    assert_eq!(user.attempts, 2);
}
#[test]
fn policy_changes_before_and_after_acceptance() {
    let (mut db, mut user) = fixture(true);
    user.mode = "lost-role";
    assert_eq!(
        update(&mut db, &mut user, None),
        Err(Error::StandardSignInRequired)
    );
    assert_eq!(user.attempts, 0);
    user.deny = false;
    user.mode = "deny-after";
    assert_eq!(
        update(&mut db, &mut user, None),
        Err(Error::StandardSignInRequired)
    );
    assert_eq!(mutation(&db.data)["phase"], "applied");
    user.deny = false;
    assert_eq!(
        session::account_for_session(
            &mut db,
            &mut user,
            &Config {
                provider: "cognito",
                ..Default::default()
            },
            "keep.secret",
            clock
        )
        .unwrap()["passwordSetupRequired"],
        false
    );
    assert_eq!(mutation(&db.data)["phase"], "complete");
    assert_eq!(user.attempts, 1);
}

use ubeeq_commerce::member::session::email::{Registration, redeem};
impl Registration for Provider {
    fn provision_verified_email(&mut self, _: &str) -> Result<Value> {
        self.attempts += 1;
        self.current_identity("actor")?
            .ok_or(Error::AccountUnavailable)
    }
    fn may_register(&mut self, _: &str) -> Result<()> {
        if self.deny {
            Err(Error::StandardSignInRequired)
        } else {
            Ok(())
        }
    }
    fn initialize_profile(&mut self, profile: &Value) -> Result<()> {
        assert_eq!(profile["visibility"], "private");
        assert_eq!(profile["userId"], "actor");
        if self.mode == "interrupt" {
            return Err(Error::Storage);
        }
        Ok(())
    }
}
fn email_fixture() -> (Repo, Provider) {
    let (mut repo, provider) = fixture(true);
    repo.data = json!({"uniques":{},"records":{"login":{"login":{
        "id":"login","deploymentId":"tenant","ownerId":"customer-auth","environment":"live",
        "email":"reader@example.test","subjectId":"buyer","tokenHash":checksum("proof"),
        "expiresAt":"2025-01-02T00:00:00Z","createdAt":"2025-01-01T00:00:00Z",
        "returnPath":"/commerce/purchases?gift=g-1"
    }}}});
    (repo, provider)
}
fn login(repo: &mut Repo, provider: &mut Provider) -> Result<Value> {
    redeem(
        repo,
        provider,
        &Config {
            provider: "cognito",
            ..Default::default()
        },
        "login",
        "proof",
        clock,
        |_| "x".repeat(43),
    )
}
#[test]
fn verifies_before_provision_and_consumes_once() {
    let (mut repo, mut provider) = email_fixture();
    let result = login(&mut repo, &mut provider).unwrap();
    assert_eq!(result["account"]["userId"], "actor");
    assert_eq!(result["returnPath"], "/commerce/purchases?gift=g-1");
    let records = &repo.data["records"];
    let session = records["session"]
        .as_object()
        .unwrap()
        .values()
        .next()
        .unwrap();
    assert_eq!(session["assurance"], "email");
    assert_eq!(session["accountUserId"], "actor");
    assert_eq!(session["tokenHash"], checksum(&"x".repeat(43)));
    assert_eq!(
        login(&mut repo, &mut provider),
        Err(Error::InvalidCredentials)
    );
    assert_eq!(provider.attempts, 1);
    assert_eq!(
        repo.data["records"]["session"].as_object().unwrap().len(),
        1
    );
}
#[test]
fn refuses_invalid_evidence_before_external_work() {
    for (field, value) in [
        ("tokenHash", "bad"),
        ("environment", "sandbox"),
        ("ownerId", "other"),
        ("expiresAt", "2020-01-01T00:00:00Z"),
        ("returnPath", "//evil.invalid"),
        ("returnPath", "/commerce?owner=x&owner=y"),
        ("returnPath", "/commerce/purchases?purchase=a&gift=b"),
        ("returnPath", "/studio"),
    ] {
        let (mut repo, mut provider) = email_fixture();
        repo.data["records"]["login"]["login"][field] = json!(value);
        let original = repo.data.clone();
        assert!(login(&mut repo, &mut provider).is_err(), "{field}");
        assert_eq!(provider.attempts, 0);
        assert_eq!(repo.data, original);
    }
}
#[test]
fn pending_registration_resumes_without_repeating_provider_create() {
    let (mut repo, mut provider) = email_fixture();
    provider.mode = "interrupt";
    assert_eq!(login(&mut repo, &mut provider), Err(Error::Storage));
    let id = checksum("ubeeq-customer:reader@example.test");
    let birth =
        &repo.data["records"]["memberAccount"][&id]["customerAccountLifecycle"]["profileBirth"];
    assert_eq!(birth["phase"], "pending");
    let intent = birth["id"].clone();
    assert!(repo.data["records"]["login"]["login"]["consumedAt"].is_null());
    provider.mode = "ok";
    login(&mut repo, &mut provider).unwrap();
    let birth =
        &repo.data["records"]["memberAccount"][&id]["customerAccountLifecycle"]["profileBirth"];
    assert_eq!(birth["id"], intent);
    assert_eq!(birth["phase"], "committed");
    assert_eq!(provider.attempts, 1);
}

#[test]
fn expiry_during_registration_prevents_session_issue() {
    let (mut repo, mut provider) = email_fixture();
    let reads = std::cell::Cell::new(0);
    let result = redeem(
        &mut repo,
        &mut provider,
        &Config {
            provider: "cognito",
            ..Default::default()
        },
        "login",
        "proof",
        || {
            reads.set(reads.get() + 1);
            if reads.get() > 4 {
                clock() + time::Duration::days(1)
            } else {
                clock()
            }
        },
        |_| panic!("expired proof reached signer"),
    );
    assert_eq!(result, Err(Error::InvalidCredentials));
    assert_eq!(provider.attempts, 1);
    assert!(repo.data["records"]["session"].is_null());
    assert!(repo.data["records"]["login"]["login"]["consumedAt"].is_null());
}
