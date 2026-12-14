//! Recover a password operation without initiating a provider mutation.
use super::*;

pub(super) fn settled(mutation: &V) -> bool {
    mutation["phase"] == "complete"
        || (mutation["phase"] == "not_applied" && mutation.get("effect").is_none())
}

pub(super) fn evidence(
    authority: &mut impl SessionAuthority,
    member: &V,
    mutation: &V,
) -> Result<V> {
    let user = string(&member["userId"])?;
    let operation = string(&mutation["id"])?;
    let stored = mutation.get("effect");
    let effect = match authority.password_receipt(user, operation)? {
        Receipt::Found(actual) if stored.is_none_or(|saved| saved == &actual) => actual,
        Receipt::Unsupported if member["provider"] == "cognito" => {
            stored.cloned().ok_or(Error::PasswordRecoveryRequired)?
        }
        _ => return Err(Error::PasswordRecoveryRequired),
    };
    if effect["schemaVersion"] != 1
        || effect["operationId"] != operation
        || effect["userId"] != user
        || effect["provider"] != member["provider"]
        || effect["kind"] != mutation["kind"]
        || OffsetDateTime::parse(string(&effect["appliedAt"])?, &Rfc3339).is_err()
        || effect.as_object().is_none_or(|map| {
            map.keys().any(|key| {
                !matches!(
                    key.as_str(),
                    "schemaVersion"
                        | "operationId"
                        | "userId"
                        | "provider"
                        | "kind"
                        | "appliedAt"
                        | "providerRequestId"
                )
            })
        })
        || effect
            .get("providerRequestId")
            .is_some_and(|v| !v.is_string())
    {
        return Err(Error::PasswordRecoveryRequired);
    }
    Ok(effect)
}

fn compare(tx: &impl Transaction, config: &Config<'_>, expected: &V) -> Result<()> {
    if find(tx, config, string(&expected["userId"])?)?.as_ref() != Some(expected) {
        return Err(Error::IdentityConflict);
    }
    Ok(())
}

pub(super) fn recover<R: Repository>(
    repo: &mut R,
    authority: &mut impl SessionAuthority,
    config: &Config<'_>,
    member: &V,
    setup: bool,
    clock: &impl Fn() -> OffsetDateTime,
) -> Result<V>
where
    for<'a> R::Tx<'a>: Revocation,
{
    let user = string(&member["userId"])?;
    let mutation = &member["customerAccountLifecycle"]["password"];
    let pending = !mutation.is_null() && !settled(mutation);
    let mut applied = member.clone();
    // Only this protocol prepares under the same exclusive SDK writer
    // that commits the password and receipt. A subsequent writer can tell
    // whether that transaction rolled back, even after a process crash.
    if member["provider"] == "local"
        && mutation["phase"] == "prepared"
        && mutation["localWriter"] == "atomic_receipt_v1"
        && mutation.get("effect").is_none()
        && matches!(
            authority.password_receipt(user, string(&mutation["id"])?)?,
            Receipt::Missing
        )
    {
        let rollback = authority.with_password_authority(user, |authority| {
            let op = string(&mutation["id"])?;
            match authority.password_receipt(user, op)? {
                Receipt::Found(_) => return Ok(None),
                Receipt::Unsupported => return Err(Error::PasswordRecoveryRequired),
                Receipt::Missing => {}
            }
            let current_setup = identity_state(authority, config, member)?.1;
            if member["passwordSetupRequired"] != current_setup
                || current_setup != (mutation["kind"] == "initial")
            {
                return Err(Error::PasswordRecoveryRequired);
            }
            check_profile(authority, user)?;
            repo.transaction(|tx| {
                compare(tx, config, member)?;
                let mut next = member.clone();
                next["customerAccountLifecycle"]["password"]["phase"] = json!("not_applied");
                next["updatedAt"] = json!(stamp(clock())?);
                tx.update("memberAccount", &next)?;
                Ok(Some(next))
            })
        })?;
        if let Some(next) = rollback {
            return Ok(next);
        }
    }
    if pending {
        let receipt = evidence(authority, member, mutation)?;
        let state = &mut applied["customerAccountLifecycle"]["password"];
        state["effect"] = receipt;
        state["phase"] = json!("applied");
        // Keep acknowledged evidence even if the profile or the later
        // transaction is unavailable. Retry without rewriting a saved receipt.
        if applied != *member {
            repo.transaction(|tx| {
                compare(tx, config, member)?;
                applied["updatedAt"] = json!(stamp(clock())?);
                tx.update("memberAccount", &applied)
            })?;
        }
    }
    if setup {
        return Err(Error::PasswordRecoveryRequired);
    }
    authority.with_password_authority(user, |authority| {
        if identity_state(authority, config, &applied)?.1 {
            return Err(Error::PasswordRecoveryRequired);
        }
        // The provider lookup above preceded the accepting writer. Bind
        // completion to the same evidence under that writer as well.
        if pending {
            let saved = &applied["customerAccountLifecycle"]["password"];
            evidence(authority, &applied, saved)?;
        }
        check_profile(authority, user)?;
        repo.transaction(|tx| {
            compare(tx, config, &applied)?;
            let mut next = applied.clone();
            next["passwordSetupRequired"] = json!(false);
            next["updatedAt"] = json!(stamp(clock())?);
            if pending {
                if mutation["kind"] == "change" {
                    let keep = string(&mutation["sessionId"])?;
                    for row in tx.list("session")? {
                        if row["accountUserId"] != user || row["environment"] != "live" {
                            continue;
                        }
                        if row["deploymentId"] != tx.deployment() {
                            return Err(Error::ForeignScope);
                        }
                        let id = string(&row["id"])?;
                        if id != keep {
                            tx.remove_session(id)?;
                        }
                    }
                }
                next["customerAccountLifecycle"]["password"]["phase"] = json!("complete");
            }
            tx.update("memberAccount", &next)?;
            Ok(next)
        })
    })
}
