use super::*;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Prepared,
    Issued,
    Closing,
    Sealed,
    Retained,
    Completed,
}

/// A validated, borrowed snapshot. It carries no edit or delivery grant.
/// Never log the row. It may contain a still-live upload capability.
pub struct Session<'a> {
    scope: Scope<'a>,
    row: &'a Value,
    phase: Phase,
}

impl<'a> Session<'a> {
    pub fn read(scope: Scope<'a>, row: &'a Value) -> Result<Self> {
        let v = &row["value"];
        let file = text(&v["fileId"])?;
        if row["instanceId"] != scope.instance
            || row["homeCellId"] != scope.cell
            || row["dataHomeRegion"] != scope.region
            || row["scopeId"] != scope.creator
            || v["creatorId"] != scope.creator
            || row["key"] != file
            || row["id"] != scope.journal_id(file)?
            || row["namespace"] != NS
        {
            return Err(Error::Scope);
        }
        let phase = match text(&v["phase"])? {
            "prepared" => Phase::Prepared,
            "issued" => Phase::Issued,
            "closing" => Phase::Closing,
            "sealed" => Phase::Sealed,
            "retained" => Phase::Retained,
            "completed" => Phase::Completed,
            _ => return Err(Error::InvalidRecord),
        };
        let object = &v["object"];
        if v["schemaVersion"] != 1
            || natural(&row["revision"])? == 0
            || instant(text(&v["createdAt"])?)? >= instant(text(&v["expiresAt"])?)?
            || !matches!(text(&v["reservation"])?, "pending" | "reserved")
            || object["bucket"] != scope.bucket
            || object["key"] != scope.object_key(file)?
            || object["scope"] != "private"
            || natural(&object["byteLength"])? == 0
            || !valid_digest(&object["checksum"])
            || object.get("versionId").is_some()
            || object.get("writtenAt").is_some()
            || v["requestHash"]
                != evidence(&json!([file, scope.creator, text(&v["actorId"])?, object]))
        {
            return Err(Error::InvalidRecord);
        }
        text(&object["contentType"])?;
        let session = Self { scope, row, phase };
        if let Some(provider) = v.get("provider") {
            text(&provider["uploadId"])?;
            if v["reservation"] != "reserved"
                || provider["expiresAt"] != v["expiresAt"]
                || provider["object"] != *object
                || provider.get("parts").is_some_and(|parts| {
                    parts
                        .as_array()
                        .is_none_or(|a| a.iter().any(|p| p["expiresAt"] != v["expiresAt"]))
                })
            {
                return Err(Error::InvalidRecord);
            }
        } else if matches!(phase, Phase::Issued | Phase::Retained | Phase::Completed) {
            return Err(Error::InvalidRecord);
        }
        // A torn transition cannot authorize a second closure, upload or write.
        let completed = matches!(phase, Phase::Retained | Phase::Completed);
        let sealed = phase == Phase::Sealed;
        if v.get("completedObject").is_some() != completed
            || v.get("usageIntentId").is_some() != completed
            || v.get("closureIntentId").is_some() != sealed
            || v.get("seal").is_some() != sealed
            || (phase == Phase::Prepared && v.get("provider").is_some())
            || (matches!(phase, Phase::Prepared | Phase::Issued) && v.get("closingAt").is_some())
        {
            return Err(Error::InvalidRecord);
        }
        if let Some(receipt) = v.get("completedObject") {
            session.verify_receipt(receipt)?;
        }
        match phase {
            Phase::Retained | Phase::Completed => {
                text(&v["usageIntentId"])?;
            }
            Phase::Closing => {
                instant(text(&v["closingAt"])?)?;
            }
            Phase::Sealed => {
                text(&v["closureIntentId"])?;
                session.verify_seal(&v["seal"])?;
            }
            _ => {}
        }
        if let Some(prior) = v.get("removal") {
            let target = Removal::from_session(&session)?;
            target.verify_checkpoint(prior)?;
        }
        Ok(session)
    }

    pub fn scope(&self) -> Scope<'a> {
        self.scope
    }
    pub fn phase(&self) -> Phase {
        self.phase
    }
    pub fn record(&self) -> &'a Value {
        self.row
    }
    pub fn value(&self) -> &'a Value {
        &self.row["value"]
    }
    pub fn file_id(&self) -> &'a str {
        self.row["key"].as_str().expect("validated file key")
    }
    pub fn accounting_key(&self) -> String {
        format!(
            "source-original:{}",
            self.row["id"].as_str().expect("validated journal address")
        )
    }

    pub fn verify_file(&self, file: &Value) -> Result<()> {
        let obj = &self.value()["object"];
        if file["fileId"] != self.file_id()
            || file["creatorId"] != self.scope.creator
            || file["storageKey"] != obj["key"]
            || file["mimeType"] != obj["contentType"]
            || file["sizeBytes"] != obj["byteLength"]
            || file
                .get("checksumSha256")
                .is_some_and(|v| *v != obj["checksum"])
        {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    pub fn verify_receipt(&self, receipt: &Value) -> Result<()> {
        let mut facts = receipt.clone();
        if self.value().get("provider").is_none() || text(&facts["versionId"])? == "null" {
            return Err(Error::InvalidRecord);
        }
        instant(text(&facts["writtenAt"])?)?;
        let obj = facts.as_object_mut().ok_or(Error::InvalidRecord)?;
        obj.remove("writtenAt");
        obj.remove("versionId");
        if facts != self.value()["object"] {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    pub fn verify_seal(&self, seal: &Value) -> Result<()> {
        let when = text(&seal["closedAt"])?;
        instant(when)?;
        if seal["state"] != "sealed" || text(&seal["proofId"])?.encode_utf16().count() > 200 {
            return Err(Error::InvalidRecord);
        }
        if let Some(fence) = seal.get("retainedFence")
            && (fence["bucket"] != self.scope.bucket
                || fence["key"] != self.value()["object"]["key"]
                || text(&fence["versionId"])? == "null"
                || fence["byteLength"] != 0
                || fence["scope"] != "private"
                || fence["writtenAt"] != when)
        {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    pub fn settlement(&self) -> Result<Option<Value>> {
        let value = self.value();
        let object = &value["object"];
        let mut input = json!({"creatorId":self.scope.creator,"operation":"upload.original","idempotencyKey":self.accounting_key()});
        match self.phase {
            Phase::Sealed => {
                input["reservedBytes"] = object["byteLength"].clone();
                input["proofId"] = value["seal"]["proofId"].clone();
                input["observedAt"] = value["seal"]["closedAt"].clone();
            }
            Phase::Completed | Phase::Retained => {
                input["storageBytesDelta"] = object["byteLength"].clone();
                input["observedAt"] = value["completedObject"]["writtenAt"].clone();
            }
            _ => return Ok(None),
        }
        Ok(Some(input))
    }
}
