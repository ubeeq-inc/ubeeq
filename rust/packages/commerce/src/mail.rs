//! Proof delivery. The host supplies a trusted deployment signer and a relay
//! that deduplicates by idempotencyKey, including after an uncertain response.
use super::*;
use member::Repository;
use subtle::ConstantTimeEq;
use time::{Duration, format_description::well_known::Rfc3339};

/// The transport may only confirm delivery after a positive acknowledgement.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Accepted,
    Rejected,
    Unknown,
}

struct Template {
    record: &'static str,
    purpose: &'static str,
    route: &'static str,
    subject: &'static str,
}

fn template(kind: &V) -> Option<Template> {
    let (record, purpose, route, subject) = match kind.as_str()? {
        "login_email" => ("login", "login", "sign-in", "Sign in to your purchases"),
        "claim_email" => ("claim", "claim", "claim", "Claim your purchase"),
        "verify_email" => (
            "emailProof",
            "email",
            "verify-email",
            "Verify your recovery email",
        ),
        _ => return None,
    };
    Some(Template {
        record,
        purpose,
        route,
        subject,
    })
}

fn instant(value: &V) -> Result<OffsetDateTime> {
    OffsetDateTime::parse(string(value)?, &Rfc3339).map_err(|_| Error::InvalidRecord)
}

fn prepare(
    tx: &impl Transaction,
    job: &V,
    base: &str,
    at: OffsetDateTime,
    sign: impl FnOnce(&[u8]) -> String,
) -> Result<Option<V>> {
    if tx.get("job", string(&job["id"])?)?.as_ref() != Some(job)
        || instant(&job["leaseUntil"])? <= at
    {
        return Err(Error::StaleRevision);
    }
    let id = string(&job["referenceId"])?;
    if job["kind"] == "gift_email" {
        let Some(gift) = tx.get("gift", id)? else {
            return Ok(None);
        };
        if !same(&gift, job) || gift["id"] != id || gift["deploymentId"] != tx.deployment() {
            return Err(Error::ForeignScope);
        }
        if gift["state"] == "revoked" {
            return Ok(None);
        }
        if !matches!(gift["state"].as_str(), Some("pending" | "claimed")) {
            return Err(Error::InvalidRecord);
        }
        let address = string(&gift["recipientEmail"])?;
        validate_email(address)?;
        let duration = match gift.get("months") {
            None => "ongoing access.".to_owned(),
            Some(n) => format!(
                "{} months of subscription access.",
                n.as_u64()
                    .filter(|v| (1..=120).contains(v))
                    .ok_or(Error::InvalidRecord)?
            ),
        };
        let text = format!(
            "A creator has gifted you collection access. Sign in with this email address at {base}/commerce/purchases to claim {duration}"
        );
        return Ok(Some(
            json!({"to":address,"subject":"You received a collection gift","text":text,"idempotencyKey":job["id"]}),
        ));
    }
    let template = template(&job["kind"]).ok_or(Error::InvalidRecord)?;
    let Some(proof) = tx.get(template.record, id)? else {
        return Ok(None);
    };
    if !proof["consumedAt"].is_null() || instant(&proof["expiresAt"])? <= at {
        return Ok(None);
    }
    if proof["id"] != id
        || proof["deploymentId"] != tx.deployment()
        || proof["environment"] != job["environment"]
    {
        return Err(Error::ForeignScope);
    }
    let bound = match template.record {
        "login" => {
            same(&proof, job) && job["ownerId"] == "customer-auth" && job["environment"] == "live"
        }
        "emailProof" => {
            // Verification proofs are owned by the subject, jobs by its customer ID.
            let customer = key(json!(["customer", string(&proof["ownerId"])?]));
            job["environment"] == "live"
                && proof["customerId"] == customer
                && job["ownerId"] == customer
        }
        "claim" => same(&proof, job),
        _ => false,
    };
    if !bound {
        return Err(Error::ForeignScope);
    }
    let address = string(&proof["email"])?;
    validate_email(address)?;
    let secret = sign(
        json!([tx.deployment(), template.purpose, id])
            .to_string()
            .as_bytes(),
    );
    if secret.len() != 43
        || !secret
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        || !bool::from(
            digest(secret.as_bytes())
                .as_bytes()
                .ct_eq(string(&proof["tokenHash"])?.as_bytes()),
        )
    {
        return Err(Error::InvalidCredentials);
    }
    let mut url = url::Url::parse(&format!("{base}/commerce/{}", template.route))
        .map_err(|_| Error::InvalidRecord)?;
    url.query_pairs_mut()
        .append_pair("id", id)
        .append_pair("token", &secret);
    Ok(Some(
        json!({"to":address,"subject":template.subject,"text":url.as_str(),"idempotencyKey":job["id"]}),
    ))
}

fn finish(tx: &impl Transaction, job: &V, outcome: Outcome, now: OffsetDateTime) -> Result<()> {
    let Some(mut current) = tx.get("job", string(&job["id"])?)? else {
        return Err(Error::StaleRevision);
    };
    if &current != job {
        return Err(Error::StaleRevision);
    }
    let fields = current.as_object_mut().ok_or(Error::InvalidRecord)?;
    fields.remove("leaseUntil");
    if outcome == Outcome::Accepted {
        fields.remove("lastError");
        current["state"] = json!("done");
    } else {
        let attempts = job["attempts"].as_u64().ok_or(Error::InvalidRecord)?;
        let delay = Duration::seconds((1_i64 << attempts.min(10)).min(900));
        current["dueAt"] = json!(stamp(now.checked_add(delay).ok_or(Error::InvalidRecord)?)?);
        current["state"] = json!("failed");
        current["lastError"] = json!(if outcome == Outcome::Unknown {
            "mail_delivery_unknown"
        } else {
            "mail_delivery_unavailable"
        });
    }
    tx.update("job", &current)
}

/// Process only proof mail, without claiming other worker kinds. Returns a job
/// identifier, never the message. External delivery runs outside transactions.
/// The relay must enforce durable idempotency across attempts and worker crashes.
pub fn run_next(
    repo: &mut impl Repository,
    worker: &str,
    public_base: &str,
    clock: impl Fn() -> OffsetDateTime,
    sign: impl FnOnce(&[u8]) -> String,
    send: impl FnOnce(V) -> Outcome,
) -> Result<Option<String>> {
    let base = url::Url::parse(public_base).map_err(|_| Error::InvalidRecord)?;
    if worker.trim().is_empty()
        || !base.username().is_empty()
        || base.password().is_some()
        || base.query().is_some()
        || base.fragment().is_some()
        || !(base.scheme() == "https"
            || (base.scheme() == "http"
                && matches!(base.host_str(), Some("localhost" | "127.0.0.1"))))
    {
        return Err(Error::InvalidRecord);
    }
    let Some(job) = repo.transaction(|tx| {
        crate::delivery::claim(tx, worker, clock(), |job| {
            job["kind"] == "gift_email" || template(&job["kind"]).is_some()
        })
    })?
    else {
        return Ok(None);
    };
    let message = repo
        .transaction(|tx| prepare(tx, &job, base.as_str().trim_end_matches('/'), clock(), sign));
    let outcome = match message {
        Ok(Some(message)) => send(message),
        Ok(None) => Outcome::Accepted,
        Err(error) => {
            repo.transaction(|tx| finish(tx, &job, Outcome::Rejected, clock()))?;
            return Err(error);
        }
    };
    repo.transaction(|tx| finish(tx, &job, outcome, clock()))?;
    Ok(Some(string(&job["id"])?.to_owned()))
}
