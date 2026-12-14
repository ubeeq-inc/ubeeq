//! The Commerce part of an account session. Host authorization is separate.
use super::*;

#[derive(PartialEq, Eq)]
pub struct AccountBinding {
    pub user_id: String,
    pub subject_id: String,
    pub email: String,
    pub password_assurance: bool,
    pub password_setup_required: bool,
}

/// Read a scoped, unexpired account session and its matching customer and member.
/// This establishes no current provider, role, profile or Creator authority.
/// Recheck those before accepting the binding and re-read after external I/O.
pub fn account_binding(
    tx: &impl Transaction,
    config: &Config<'_>,
    credential: &str,
    now: OffsetDateTime,
) -> Result<Option<AccountBinding>> {
    let Some((session, customer, member)) = snapshot(tx, config, credential, now)? else {
        return Ok(None);
    };
    if member["provider"] != config.provider {
        return Ok(None);
    }
    if member["customerAccountLifecycle"]["password"]["phase"]
        .as_str()
        .is_some_and(|phase| !matches!(phase, "complete" | "not_applied"))
    {
        return Err(Error::PasswordRecoveryRequired);
    }
    Ok(Some(AccountBinding {
        user_id: string(&member["userId"])?.to_owned(),
        subject_id: string(&customer["subjectId"])?.to_owned(),
        email: string(&member["email"])?.to_owned(),
        password_assurance: session["assurance"] == "password",
        password_setup_required: member["passwordSetupRequired"]
            .as_bool()
            .ok_or(Error::AccountUnavailable)?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Rows(V);
    impl Transaction for Rows {
        fn deployment(&self) -> &str {
            "tenant"
        }
        fn get(&self, kind: &str, id: &str) -> Result<Option<V>> {
            Ok(self.0[kind].get(id).cloned())
        }
        fn list(&self, kind: &str) -> Result<Vec<V>> {
            Ok(self.0[kind].as_array().unwrap().clone())
        }
        fn insert(&self, _: &str, _: &V, _: Option<&str>) -> Result<()> {
            panic!()
        }
        fn update(&self, _: &str, _: &V) -> Result<()> {
            panic!()
        }
    }
    fn rows() -> Rows {
        let id = key(json!(["customer", "subject"]));
        let mut scope = json!({"deploymentId":"tenant","environment":"live","ownerId":id,"accountUserId":"user"});
        let mut session = scope.clone();
        session.as_object_mut().unwrap().extend(
            json!({
                "id":"s","customerId":id,"createdAt":"2025-01-01T00:00:00Z",
                "expiresAt":"2025-01-02T00:00:00Z","tokenHash":digest(b"token")
            })
            .as_object()
            .unwrap()
            .clone(),
        );
        scope["id"] = json!(id);
        scope["subjectId"] = json!("subject");
        Rows(
            json!({"session":{"s":session},"customer":{(id):scope},"memberAccount":[{
                "deploymentId":"tenant","environment":"live","ownerId":"instance-customers",
                "userId":"user","id":"member","commerceSubjectId":"subject",
                "email":"user@example.test","provider":"local","passwordSetupRequired":true
            }]}),
        )
    }
    fn read(tx: &Rows) -> Result<Option<AccountBinding>> {
        account_binding(
            tx,
            &Config::default(),
            "s.token",
            OffsetDateTime::from_unix_timestamp(1735689600).unwrap(),
        )
    }
    #[test]
    fn scoped_projection_and_assurance() {
        let mut tx = rows();
        let binding = read(&tx).unwrap().unwrap();
        assert_eq!(binding.user_id, "user");
        assert_eq!(binding.subject_id, "subject");
        assert_eq!(binding.email, "user@example.test");
        assert!(binding.password_setup_required && !binding.password_assurance);
        tx.0["session"]["s"]["assurance"] = json!("password");
        assert!(read(&tx).unwrap().unwrap().password_assurance);
    }
    #[test]
    fn rejects_invalid_or_unsettled_evidence() {
        for (path, value) in [
            ("/session/s/tokenHash", "wrong"),
            ("/session/s/expiresAt", "2025-01-01T00:00:00Z"),
            ("/session/s/deploymentId", "different"),
            ("/memberAccount/0/ownerId", "other"),
            ("/memberAccount/0/provider", "cognito"),
            ("/memberAccount/0/commerceSubjectId", "other"),
        ] {
            let mut tx = rows();
            *tx.0.pointer_mut(path).unwrap() = json!(value);
            assert!(!matches!(read(&tx), Ok(Some(_))), "{path}");
        }
        let mut tx = rows();
        tx.0["memberAccount"][0]["customerAccountLifecycle"] = json!({
            "schemaVersion":1,"userId":"user","password":{"id":"op","userId":"user","kind":"change","phase":"unknown"}
        });
        assert!(matches!(read(&tx), Err(Error::PasswordRecoveryRequired)));
    }
}
