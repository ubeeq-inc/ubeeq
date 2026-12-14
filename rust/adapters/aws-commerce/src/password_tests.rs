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
