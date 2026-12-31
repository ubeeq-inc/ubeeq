//! PayPal connection commands for a single authorized creator.
//! The host must hold the deployment/creator/environment lock across
//! provider calls and fence every commit with current authorization.
use super::*;
use time::{Duration, format_description::well_known::Rfc3339};
pub(super) fn status(c: &V) -> Result<V> {
    let mut status = json!({});
    for key in [
        "id",
        "deploymentId",
        "ownerId",
        "environment",
        "label",
        "webhookId",
        "webhookUrl",
        "state",
        "acceptsCheckouts",
        "lastError",
        "lastVerifiedPaymentAt",
        "merchantId",
        "drainingUntil",
    ] {
        if let Some(v) = c.get(key) {
            status[key] = v.clone();
        }
    }
    let client = string(&c["clientId"])?;
    let suffix = client
        .chars()
        .skip(client.chars().count().saturating_sub(4))
        .collect::<String>();
    status["maskedClientId"] = json!(format!("••••{suffix}"));
    status["credentialCleanupPending"] =
        json!(!array(&c["retiredCredentialReferences"])?.is_empty());
    Ok(status)
}

pub type Decision<T> = std::result::Result<T, &'static str>;
const MISSING: &str = "connection_not_found";
const INVALID: &str = "invalid_connection_command";
const CONFLICT: &str = "connection_revision_conflict";
/// Internal receipt. Only public_status may be returned by HTTP handlers.
pub struct Receipt(V);
impl Receipt {
    pub fn public_status(&self) -> Result<V> {
        status(&self.0)
    }
    pub fn client(&self) -> Result<&str> {
        string(&self.0["clientId"])
    }
    pub fn callback(&self) -> Result<&str> {
        string(&self.0["webhookUrl"])
    }
    pub fn credential(&self) -> Option<&str> {
        self.0["credentialReference"]
            .as_str()
            .or_else(|| self.0["pendingCredentialReference"].as_str())
    }
    pub fn disconnect_pending(&self) -> bool {
        self.0["lastError"] == "disconnect_cleanup_pending"
    }
    /// Recheck order and subscription state after observing the credential.
    /// Hosts must separately verify the current receipt and its owner.
    pub fn disconnect_ready(&self, tx: &impl Transaction) -> Result<bool> {
        if self.0["deploymentId"] != tx.deployment() {
            return Err(Error::ForeignScope);
        }
        Ok(self.disconnect_pending() && !outstanding(tx, &self.0)?)
    }
    pub fn retired(&self) -> Result<Vec<String>> {
        array(&self.0["retiredCredentialReferences"])?
            .iter()
            .map(|r| {
                let value = string(r)?;
                if ["credentialReference", "pendingCredentialReference"]
                    .iter()
                    .any(|k| self.0[*k] == value)
                {
                    return Err(Error::InvalidRecord);
                }
                Ok(value.to_owned())
            })
            .collect()
    }
}
pub enum Command<'a> {
    /// Recheck eligibility under the lease before attempting scheduled cleanup.
    Maintain {
        id: &'a str,
    },
    Rename {
        id: &'a str,
        label: &'a str,
    },
    Connect {
        input: &'a V,
        callback_base: &'a str,
        reference: &'a str,
    },
    Disconnect {
        id: Option<&'a str>,
    },
    Complete {
        prior: &'a Receipt,
        outcome: Completion<'a>,
    },
}
pub enum Completion<'a> {
    Configured {
        webhook: &'a str,
        events: &'a [String],
        ready: bool,
    },
    Disconnected,
    Failed(&'static str),
    Retired(&'a str),
}
fn valid(s: &str, max: usize) -> bool {
    !s.is_empty()
        && s.len() <= max
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
fn label(s: &str) -> bool {
    !s.trim().is_empty() && s.trim().encode_utf16().count() <= 120
}
fn clear(c: &mut V, key: &str) {
    c.as_object_mut().unwrap().remove(key);
}
fn retire(c: &mut V, field: &str) -> Result<()> {
    if let Some(old) = c[field].as_str().map(str::to_owned) {
        let refs = c["retiredCredentialReferences"]
            .as_array_mut()
            .ok_or(Error::InvalidRecord)?;
        if !refs.iter().any(|v| v == &old) {
            refs.push(json!(old));
        }
    }
    clear(c, field);
    Ok(())
}
fn save(
    state: &mut V,
    row: &mut V,
    actor: &str,
    action: &str,
    code: Option<&str>,
    at: &str,
) -> Result<()> {
    let rev = row["revision"]
        .as_u64()
        .and_then(|v| v.checked_add(1))
        .ok_or(Error::InvalidRecord)?;
    let id = string(&row["id"])?.to_owned();
    row["revision"] = json!(rev);
    row["updatedAt"] = json!(at);
    let mut audit = json!({"actorId":actor,"action":action,"at":at,"connectionId":id});
    if let Some(code) = code {
        audit["code"] = json!(code);
    }
    state["connections"][&id] = row.clone();
    state["audits"]
        .as_array_mut()
        .ok_or(Error::InvalidRecord)?
        .push(audit);
    Ok(())
}
fn outstanding(tx: &impl Transaction, row: &V) -> Result<bool> {
    Ok(tx.list("checkout")?.iter().any(|o| {
        o["connectionId"] == row["id"]
            && (!matches!(o["state"].as_str(), Some("completed" | "failed"))
                || (!o["billing"].is_null()
                    && !matches!(
                        o["subscriptionState"].as_str(),
                        Some("CANCELLED" | "EXPIRED")
                    )))
    }))
}
pub fn migration_due(row: &V, now: OffsetDateTime) -> Result<bool> {
    if row["state"] == "disconnected" || row["drainingUntil"].is_null() {
        return Ok(false);
    }
    Ok(
        OffsetDateTime::parse(string(&row["drainingUntil"])?, &Rfc3339)
            .map_err(|_| Error::InvalidRecord)?
            <= now,
    )
}
impl Manager<'_> {
    pub fn connections(
        &self,
        tx: &impl Transaction,
        rows: &V,
        env: &str,
        selected: Option<&str>,
    ) -> Result<Decision<V>> {
        if tx.deployment() != self.0.deployment {
            return Err(Error::ForeignScope);
        }
        if !matches!(env, "sandbox" | "live") {
            return Ok(Err("invalid_environment"));
        }
        let selected = selected.filter(|s| !s.is_empty());
        let mut list = vec![];
        let mut choices = vec![];
        for (id, row) in rows.as_object().ok_or(Error::InvalidRecord)? {
            if !self.owns(row) {
                if selected == Some(id.as_str()) {
                    return Ok(Err(MISSING));
                }
                continue;
            }
            if row["id"] != *id {
                return Err(Error::InvalidRecord);
            }
            let view = status(row)?;
            if selected == Some(id.as_str()) && row["environment"] != env {
                return Ok(Err(MISSING));
            }
            if row["environment"] == env
                && selected.map_or(row["drainingUntil"].is_null(), |s| s == id)
            {
                choices.push(view.clone());
            }
            list.push(view);
        }
        let mut out = json!({"connections":list});
        if choices.len() == 1 {
            let mut chosen = choices.remove(0);
            if let Some(at) = tx
                .list("event")?
                .iter()
                .filter(|e| {
                    self.owns(e) && e["environment"] == env && e["connectionId"] == chosen["id"]
                })
                .filter_map(|e| e["createdAt"].as_str())
                .max()
            {
                chosen["lastVerifiedEventAt"] = json!(at);
            }
            out["connection"] = chosen;
        }
        Ok(Ok(out))
    }

    /// Check the complete persisted connection against the host's receipt.
    /// This establishes current authority over this connection only. The host
    /// must also check the requested operation and exclude credential aliases.
    pub fn connection_matches(
        &self,
        tx: &impl Transaction,
        connections: &V,
        env: &str,
        receipt: &Receipt,
    ) -> Result<bool> {
        let row = &receipt.0;
        if self.0.deployment != tx.deployment()
            || !self.owns(row)
            || !matches!(env, "live" | "sandbox")
            || row["environment"] != env
        {
            return Err(Error::ForeignScope);
        }
        let id = string(&row["id"])?;
        // The next change must still be acknowledgeable under this revision.
        if !row["revision"]
            .as_u64()
            .is_some_and(|v| v > 0 && v < u64::MAX)
        {
            return Err(Error::InvalidRecord);
        }
        let rows = connections.as_object().ok_or(Error::InvalidRecord)?;
        Ok(rows.get(id) == Some(row))
    }

    /// Apply to a private snapshot. Commit only successful decisions.
    pub fn change_connection(
        &self,
        tx: &impl Transaction,
        state: &mut V,
        env: &str,
        command: Command<'_>,
        at: OffsetDateTime,
    ) -> Result<Decision<Receipt>> {
        if self.0.deployment != tx.deployment() {
            return Err(Error::ForeignScope);
        }
        if !matches!(env, "live" | "sandbox") {
            return Ok(Err("invalid_environment"));
        }
        let now = stamp(at)?;
        let rows = state["connections"]
            .as_object()
            .ok_or(Error::InvalidRecord)?;
        let owned = |row: &V| self.owns(row) && row["environment"] == env;
        if rows.iter().any(|(id, row)| owned(row) && row["id"] != *id) {
            return Err(Error::InvalidRecord);
        }
        let active = rows
            .values()
            .filter(|r| owned(r) && r["drainingUntil"].is_null())
            .collect::<Vec<_>>();
        let select = |id: Option<&str>| match id {
            Some(id) => rows.get(id).filter(|r| owned(r) && r["id"] == id),
            None if active.len() == 1 => Some(active[0]),
            _ => None,
        };
        let mut archive = None;
        let actor = self.0.subject;
        let (mut row, action, code) = match command {
            Command::Rename { id, label: name } => {
                if !label(name) {
                    return Ok(Err("invalid_connection_label"));
                }
                let Some(mut row) = select(Some(id))
                    .filter(|r| r["drainingUntil"].is_null())
                    .cloned()
                else {
                    return Ok(Err(MISSING));
                };
                row["label"] = json!(name.trim());
                (row, "paypal.connection_renamed", None)
            }
            Command::Maintain { id } => {
                let Some(row) = select(Some(id)) else {
                    return Ok(Err(MISSING));
                };
                if !migration_due(row, at)? {
                    return Ok(Ok(Receipt(row.clone())));
                }
                if !outstanding(tx, row)? {
                    return self.change_connection(
                        tx,
                        state,
                        env,
                        Command::Disconnect { id: Some(id) },
                        at,
                    );
                }
                if row["lastError"] == "migration_orders_require_reconciliation" {
                    return Ok(Ok(Receipt(row.clone())));
                }
                let mut blocked = row.clone();
                blocked["state"] = json!("action_required");
                blocked["acceptsCheckouts"] = json!(false);
                blocked["lastError"] = json!("migration_orders_require_reconciliation");
                (blocked, "paypal.migration_reconciliation_required", None)
            }
            Command::Disconnect { id } => {
                let Some(mut row) = select(id).cloned() else {
                    return Ok(Err(MISSING));
                };
                if outstanding(tx, &row)? {
                    return Ok(Err("unconfirmed_orders_require_reconciliation"));
                }
                row["acceptsCheckouts"] = json!(false);
                row["state"] = json!("action_required");
                row["lastError"] = json!("disconnect_cleanup_pending");
                (row, "paypal.disconnect_started", None)
            }
            Command::Connect {
                input,
                callback_base,
                reference,
            } => {
                let id = input["connectionId"].as_str();
                let new = input["createNew"] == true;
                if input.get("connectionId").is_some() && !id.is_some_and(|s| valid(s, 200))
                    || input.get("createNew").is_some_and(|v| !v.is_boolean())
                    || id.is_some() && new
                {
                    return Ok(Err(INVALID));
                }
                if input
                    .get("label")
                    .is_some_and(|v| !v.as_str().is_some_and(label))
                {
                    return Ok(Err("invalid_connection_label"));
                }
                let mut prior = if new {
                    None
                } else {
                    select(id).filter(|r| r["drainingUntil"].is_null())
                };
                if id.is_some() && prior.is_none() {
                    return Ok(Err(MISSING));
                }
                if !new && prior.is_none() && !active.is_empty() {
                    return Ok(Err("connection_selection_required"));
                }
                let client = input["clientId"]
                    .as_str()
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .or_else(|| prior.and_then(|r| r["clientId"].as_str()));
                let Some(client) = client.filter(|s| valid(s, 512)) else {
                    return Ok(Err("invalid_credentials"));
                };
                if active
                    .iter()
                    .any(|r| r["clientId"] == client && prior.is_none_or(|p| p["id"] != r["id"]))
                {
                    return Ok(Err("connection_already_exists"));
                }
                if let Some(previous) = prior.filter(|r| r["clientId"] != client) {
                    let Some(deadline) = input["migrationUntil"].as_str() else {
                        return Ok(Err("app_replacement_requires_migration"));
                    };
                    let Ok(until) = OffsetDateTime::parse(deadline, &Rfc3339) else {
                        return Ok(Err("invalid_migration_deadline"));
                    };
                    if until <= at || until > at + Duration::days(90) {
                        return Ok(Err("invalid_migration_deadline"));
                    }
                    let mut old = previous.clone();
                    old["drainingUntil"] = json!(stamp(until.to_offset(time::UtcOffset::UTC))?);
                    old["acceptsCheckouts"] = json!(false);
                    archive = Some(old);
                    prior = None;
                }
                let Ok(base) = url::Url::parse(callback_base) else {
                    return Ok(Err("invalid_callback_base"));
                };
                if base.scheme() != "https"
                    || !base.username().is_empty()
                    || base.password().is_some()
                    || base.query().is_some()
                    || base.fragment().is_some()
                {
                    return Ok(Err("invalid_callback_base"));
                }
                let mut row=prior.cloned().unwrap_or_else(||json!({"deploymentId":tx.deployment(),"ownerId":self.0.owner,"environment":env,"id":Uuid::new_v4().to_string(),"revision":0,"clientId":client,"retiredCredentialReferences":[],"subscribedEvents":[],"createdAt":now}));
                let callback = format!(
                    "{}/api/webhooks/paypal/{}",
                    base.as_str().trim_end_matches('/'),
                    string(&row["id"])?
                );
                if row["webhookUrl"]
                    .as_str()
                    .is_some_and(|s| !s.is_empty() && s != callback)
                    && row["state"] != "disconnected"
                    && (!row["webhookId"].is_null()
                        || row["registrationOutcomeUnknown"] == true
                        || !matches!(
                            row["lastError"].as_str(),
                            Some("provider_rejected" | "invalid_credentials")
                        ))
                {
                    return Ok(Err("callback_change_requires_review"));
                }
                if let Some(name) = input["label"].as_str() {
                    row["label"] = json!(name.trim());
                }
                if !reference
                    .strip_prefix(tx.deployment())
                    .is_some_and(|s| s.starts_with('/') && s.len() > 1)
                {
                    return Err(Error::ForeignScope);
                }
                row["webhookUrl"] = json!(callback);
                retire(&mut row, "pendingCredentialReference")?;
                row["pendingCredentialReference"] = json!(reference);
                if row["lastError"] == "provider_outcome_unknown" {
                    row["registrationOutcomeUnknown"] = json!(true);
                }
                row["state"] = json!("validating");
                row["acceptsCheckouts"] = json!(false);
                clear(&mut row, "lastError");
                (row, "paypal.connect_started", None)
            }
            Command::Complete { prior, outcome } => {
                let mut row = prior.0.clone();
                if select(Some(string(&row["id"])?)) != Some(&row) {
                    return Ok(Err(CONFLICT));
                }
                let connecting = row["state"] == "validating";
                let disconnecting = row["lastError"] == "disconnect_cleanup_pending";
                match outcome {
                    Completion::Configured {
                        webhook,
                        events,
                        ready,
                    } if connecting => {
                        if !valid(webhook, 200) || events.is_empty() {
                            return Err(Error::InvalidRecord);
                        }
                        let reference = string(&row["pendingCredentialReference"])?.to_owned();
                        retire(&mut row, "credentialReference")?;
                        row["credentialReference"] = json!(reference);
                        clear(&mut row, "pendingCredentialReference");
                        row["webhookId"] = json!(webhook);
                        row["subscribedEvents"] = json!(events);
                        row["registrationOutcomeUnknown"] = json!(false);
                        row["state"] = json!(if row["lastVerifiedPaymentAt"].is_null() {
                            "configured"
                        } else {
                            "verified"
                        });
                        row["acceptsCheckouts"] = json!(ready);
                        (row, "paypal.configured", None)
                    }
                    Completion::Disconnected if disconnecting => {
                        if outstanding(tx, &row)? {
                            return Ok(Err("unconfirmed_orders_require_reconciliation"));
                        }
                        retire(&mut row, "credentialReference")?;
                        retire(&mut row, "pendingCredentialReference")?;
                        clear(&mut row, "webhookId");
                        clear(&mut row, "lastError");
                        row["subscribedEvents"] = json!([]);
                        row["state"] = json!("disconnected");
                        (row, "paypal.disconnected", None)
                    }
                    Completion::Failed(code) if connecting || disconnecting => {
                        if code.len() > 80
                            || !code.bytes().all(|c| c.is_ascii_lowercase() || c == b'_')
                        {
                            return Err(Error::InvalidRecord);
                        }
                        row["lastError"] = json!(code);
                        row["state"] = json!("action_required");
                        row["acceptsCheckouts"] = json!(false);
                        if connecting && code == "provider_outcome_unknown" {
                            row["registrationOutcomeUnknown"] = json!(true);
                        }
                        (
                            row,
                            if connecting {
                                "paypal.connect_failed"
                            } else {
                                "paypal.disconnect_failed"
                            },
                            Some(code),
                        )
                    }
                    Completion::Retired(reference)
                        if prior.retired()?.iter().any(|r| r == reference) =>
                    {
                        row["retiredCredentialReferences"]
                            .as_array_mut()
                            .ok_or(Error::InvalidRecord)?
                            .retain(|r| r != reference);
                        (row, "paypal.credential_retired", None)
                    }
                    _ => return Ok(Err(CONFLICT)),
                }
            }
        };
        if let Some(mut old) = archive {
            save(
                state,
                &mut old,
                actor,
                "paypal.app_migration_started",
                None,
                &now,
            )?;
        }
        save(state, &mut row, actor, action, code, &now)?;
        Ok(Ok(Receipt(row)))
    }
}
