//! Durable entries accompanying physical originals. The host commits this
//! record together with the journal, then delivers it outside that transaction.
use super::*;

const USAGE: &str = "runtime-usage-settlement";
const CLOSURE: &str = "runtime-storage-closure";

/// Deterministic, payload-only inputs to a single conditional host write.
/// The repository supplies its own revision and creation/update timestamps.
pub struct PhysicalWrite {
    journal: Value,
    intent: Settlement,
}
impl PhysicalWrite {
    pub fn journal(&self) -> &Value {
        &self.journal
    }
    pub fn intent(&self) -> &Settlement {
        &self.intent
    }
}

pub struct Settlement {
    pending: Value,
    terminal: &'static str,
}
impl Settlement {
    pub fn pending(&self) -> &Value {
        &self.pending
    }
    pub fn id(&self) -> &str {
        self.pending["id"]
            .as_str()
            .expect("generated settlement ID")
    }
    pub fn input(&self) -> &Value {
        &self.pending["value"]["input"]
    }

    /// Before delivering, verify the exact input and owning home. A conflicting
    /// record, even with a terminal state or matching key, is not an acknowledgment.
    pub fn acknowledged(&self, actual: &Value) -> Result<bool> {
        if natural(&actual["revision"])? == 0
            || self
                .pending
                .as_object()
                .expect("generated intent")
                .iter()
                .any(|(k, v)| k != "value" && actual.get(k) != Some(v))
            || actual["value"]["fingerprint"] != self.pending["value"]["fingerprint"]
            || actual["value"]["input"] != *self.input()
        {
            return Err(Error::Conflict);
        }
        match text(&actual["value"]["state"])? {
            "pending" => Ok(false),
            s if s == self.terminal => Ok(true),
            _ => Err(Error::Conflict),
        }
    }
    /// Only after a confirmed idempotent delivery. Preserve other evidence.
    pub fn acknowledged_value(&self, actual: &Value) -> Result<Value> {
        self.acknowledged(actual)?;
        let mut value = actual["value"].clone();
        value["state"] = json!(self.terminal);
        Ok(value)
    }
}

impl Session<'_> {
    fn intent_id(&self, closure: bool) -> String {
        let scope = self.scope();
        let key = self.accounting_key();
        if closure {
            format!(
                "storage-close-{}",
                evidence(&json!([CLOSURE, scope.instance, scope.creator, key]))
            )
        } else {
            evidence(&json!([scope.instance, USAGE, scope.creator, key]))
        }
    }
    /// Check the identity before accepting any existing settlement intent.
    pub fn durable_intent(&self) -> Result<Settlement> {
        let scope = self.scope();
        let input = self.settlement()?.ok_or(Error::Conflict)?;
        let closure = self.phase() == Phase::Sealed;
        let id = self.intent_id(closure);
        let (namespace, terminal, key, fingerprint) = if closure {
            (
                CLOSURE,
                "closed",
                "closureIntentId",
                json!([
                    scope.creator,
                    "upload.original",
                    self.accounting_key(),
                    input["reservedBytes"],
                    input["proofId"],
                    input["observedAt"]
                ]),
            )
        } else {
            (
                USAGE,
                "settled",
                "usageIntentId",
                json!([
                    scope.creator,
                    "upload.original",
                    self.accounting_key(),
                    0,
                    input["storageBytesDelta"],
                    0,
                    input["observedAt"]
                ]),
            )
        };
        if self.value()[key] != id {
            return Err(Error::Conflict);
        }
        let assigned = text(&self.record()["dataHomeAssignedAt"])?;
        instant(assigned)?;
        let routing = natural(&self.record()["routingRevision"])?;
        if routing == 0 {
            return Err(Error::InvalidRecord);
        }
        let pending = json!({"id":id,"instanceId":scope.instance,"namespace":namespace,
            "scopeId":scope.creator,"key":self.accounting_key(),"homeCellId":scope.cell,
            "dataHomeRegion":scope.region,"dataHomeAssignedAt":assigned,"routingRevision":routing,
            "value":{"input":input,"fingerprint":fingerprint.to_string(),"state":"pending"}});
        Ok(Settlement { pending, terminal })
    }
    fn physical(&self, value: Value) -> Result<PhysicalWrite> {
        let mut next = self.record().clone();
        next["value"] = value.clone();
        let intent = Session::read(self.scope(), &next)?.durable_intent()?;
        Ok(PhysicalWrite {
            journal: value,
            intent,
        })
    }

    /// Preserve positive physical evidence even when logical activation is
    /// denied. This method never grants the right to mark a source ready.
    pub fn retain(&self, receipt: &Value) -> Result<PhysicalWrite> {
        self.verify_receipt(receipt)?;
        let mut next = self.value().clone();
        match self.phase() {
            Phase::Completed | Phase::Retained if next["completedObject"] == *receipt => {}
            Phase::Issued | Phase::Closing => {
                next["completedObject"] = receipt.clone();
                next["phase"] = json!("retained");
                next["usageIntentId"] = json!(self.intent_id(false));
            }
            _ => return Err(Error::Conflict),
        }
        self.physical(next)
    }
    pub fn close_with(&self, proof: &Value) -> Result<PhysicalWrite> {
        self.verify_seal(proof)?;
        let mut next = self.value().clone();
        match self.phase() {
            Phase::Sealed if next["seal"] == *proof => {}
            Phase::Closing => {
                next["phase"] = json!("sealed");
                next["seal"] = proof.clone();
                next["closureIntentId"] = json!(self.intent_id(true));
            }
            _ => return Err(Error::Conflict),
        }
        self.physical(next)
    }
}
