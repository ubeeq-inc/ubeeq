//! Choose one due delivery for a shared worker turn. This read is advisory.
//! Every handler must independently claim, authorize and fence the work.
use super::{Result, Transaction, V, delivery};
use time::OffsetDateTime;

pub mod maintenance;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Mail,
    Event,
    Reconcile,
    CreateOrder,
    Capture,
    Package,
    Discord,
}

fn kind(row: &V) -> Option<Kind> {
    Some(match row["kind"].as_str()? {
        "login_email" | "claim_email" | "verify_email" | "gift_email" | "creator_notice" => {
            Kind::Mail
        }
        "event" => Kind::Event,
        "reconcile" => Kind::Reconcile,
        "create_order" => Kind::CreateOrder,
        "capture" => Kind::Capture,
        "package" => Kind::Package,
        "discord" => Kind::Discord,
        _ => return None,
    })
}

/// Use the same due time and lease rules as claim. Preserve repository order
/// on ties. Unrecognized or disabled jobs are never claimed or acknowledged.
pub fn next(
    tx: &impl Transaction,
    now: OffsetDateTime,
    enabled: impl Fn(Kind) -> bool,
) -> Result<Option<Kind>> {
    let row = delivery::due(tx, now, |job| kind(job).is_some_and(&enabled))?;
    Ok(row.as_ref().and_then(kind))
}
