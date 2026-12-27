//! Change a member's inherited values only while the Creator has left
//! them untouched. This module never schedules work or updates a publication.
use super::{Error, Result, Scope, Value, json, key};
use Error::InvalidRecord;

/// Processing order in change reports. Titles are specific to each Work.
pub const FIELDS: [&str; 11] = [
    "description",
    "tags",
    "isMature",
    "matureLevel",
    "matureClassification",
    "isAiGenerated",
    "noAi",
    "displayResolution",
    "allowFreeDownload",
    "addWatermark",
    "allowComments",
];

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Skip {
    Unconfigured,
    Unavailable,
    Linked,
    OtherSource,
    NotSupplied,
    Unchanged,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    Skip(Skip),
    Change {
        work: Value,
        fields: Vec<&'static str>,
    },
}

/// A host must check the actor, cell and complete read set in the transaction
/// that writes a proposal. Membership alone is never authorization.
pub struct Member<'a> {
    collection: &'a Value,
    work: &'a Value,
}

impl Scope<'_> {
    /// The compatibility membership format can omit the owning scope. Any
    /// explicit scope on that row must agree with both full records.
    pub fn member<'a>(
        &self,
        collection: &'a Value,
        membership: &Value,
        work: &'a Value,
    ) -> Result<Member<'a>> {
        let id = key(collection, "collectionId")?;
        self.get(id, Some(collection))?;
        if collection["status"] == "deleted" {
            return Err(Error::Missing);
        }
        if !self.owns(work)
            || membership.get("tenantId").is_some_and(|t| t != self.tenant)
            || membership
                .get("creatorId")
                .is_some_and(|c| c != self.creator)
        {
            return Err(Error::Denied);
        }
        if membership["collectionId"] != id || membership["workId"] != key(work, "workId")? {
            return Err(Error::InvalidWorks);
        }
        Ok(Member { collection, work })
    }
}

impl Member<'_> {
    /// Check before loading publication history or account evidence. Repeated
    /// by apply so callers cannot accidentally replace another source.
    pub fn skip(&self) -> Option<Skip> {
        let work = self.work;
        let source = &work["collectionDefaultsSource"];
        if self.collection["workDefaults"].is_null() {
            Some(Skip::Unconfigured)
        } else if matches!(work["status"].as_str(), Some("deleted" | "archived")) {
            Some(Skip::Unavailable)
        } else if !work["sharedMetadataLink"].is_null() {
            Some(Skip::Linked)
        } else if !source.is_null() && source["collectionId"] != self.collection["collectionId"] {
            Some(Skip::OtherSource)
        } else {
            None
        }
    }

    /// A disabled intent or historical publication is still an explicit
    /// choice. Never target the account from which a Work was imported.
    /// The host supplies the complete set of local references for this Work
    /// and must check each remaining destination for current availability.
    pub fn missing_destinations<'a>(
        &'a self,
        intents: &[Value],
        publications: &[Value],
    ) -> Result<Vec<&'a Value>> {
        if self.skip().is_some() {
            return Ok(vec![]);
        }
        let work = self.work;
        let mut used = std::collections::HashSet::new();
        let origin = &work["origin"];
        if origin["type"] == "import" && !origin["platform"].is_null() {
            used.insert((key(origin, "platform")?, account(origin)?));
        }
        for row in intents.iter().chain(publications) {
            if row["workId"] != work["workId"]
                || row["tenantId"] != work["tenantId"]
                || row
                    .get("creatorId")
                    .is_some_and(|c| c != &work["creatorId"])
            {
                return Err(Error::Denied);
            }
            used.insert((key(row, "destination")?, account(row)?));
        }
        let mut missing = Vec::new();
        for target in self.collection["workDefaults"]["destinations"]
            .as_array()
            .ok_or(InvalidRecord)?
        {
            if used.insert((key(target, "destination")?, account(target)?)) {
                missing.push(target);
            }
        }
        Ok(missing)
    }

    fn updated(&self, now: &str) -> Result<Value> {
        let revision = self.work["revision"]
            .as_u64()
            .filter(|v| *v < 9_007_199_254_740_991)
            .ok_or(InvalidRecord)?;
        if now.is_empty() {
            return Err(InvalidRecord);
        }
        let mut next = self.work.clone();
        next["updatedAt"] = json!(now);
        next["revision"] = json!(revision + 1);
        Ok(next)
    }

    /// Release only the source binding. Leave previously supplied fields,
    /// publication choices and disclosure evidence untouched.
    pub fn release(&self, now: &str) -> Result<Decision> {
        if self.work["collectionDefaultsSource"]["collectionId"] != self.collection["collectionId"]
        {
            return Ok(Decision::Skip(Skip::NotSupplied));
        }
        let mut work = self.updated(now)?;
        work.as_object_mut()
            .ok_or(InvalidRecord)?
            .remove("collectionDefaultsSource");
        Ok(Decision::Change {
            work,
            fields: vec![],
        })
    }

    /// Supply an authorized projection of this Work's current metadata,
    /// including its overrides. The host validates saved defaults and sets
    /// adding_destinations only for new choices staged in the same commit.
    pub fn apply(
        &self,
        mut profile: Value,
        adding_destinations: bool,
        now: &str,
    ) -> Result<Decision> {
        if let Some(reason) = self.skip() {
            return Ok(Decision::Skip(reason));
        }
        let work = self.work;
        let defaults = &self.collection["workDefaults"];
        let values = defaults["values"].as_object().ok_or(InvalidRecord)?;
        if !profile["shared"].is_object()
            || !profile["overrides"].is_array()
            || !defaults["revision"].is_u64()
            || !work["tags"].is_array()
            || !work["contentRating"].is_string()
            || !work["aiDisclosure"].is_string()
            || !work["origin"]["type"].is_string()
        {
            return Err(InvalidRecord);
        }
        let old = &work["collectionDefaultsSource"];
        let mut source = json!({"collectionId":self.collection["collectionId"],
            "revision":defaults["revision"], "appliedAt":now, "values":{}});
        if !old.is_null() {
            if !old["values"].is_object() {
                return Err(InvalidRecord);
            }
            for k in ["values", "appliedContentRating", "appliedAiDisclosure"] {
                if let Some(v) = old.get(k) {
                    source[k] = v.clone();
                }
            }
        }
        let mut next = self.updated(now)?;
        let mut fields = vec![];
        for field in FIELDS {
            let Some(value) = values.get(field) else {
                continue;
            };
            let current = current(work, field);
            let replace = match old["values"].get(field) {
                Some(baseline) => {
                    current.as_ref() == Some(baseline)
                        && match field {
                            "isMature" => work["contentRating"] == old["appliedContentRating"],
                            "isAiGenerated" => work["aiDisclosure"] == old["appliedAiDisclosure"],
                            _ => true,
                        }
                }
                None => vacant(work, field),
            };
            if !replace {
                continue;
            }
            profile["shared"][field] = value.clone();
            source["values"][field] = value.clone();
            match field {
                "description" if !value.is_string() => return Err(InvalidRecord),
                "tags" if !value.is_array() => return Err(InvalidRecord),
                "description" | "tags" => next[field] = value.clone(),
                "isMature" => {
                    next["contentRating"] = json!(if value.as_bool().ok_or(InvalidRecord)? {
                        "mature"
                    } else {
                        "general"
                    });
                    source["appliedContentRating"] = next["contentRating"].clone();
                }
                "isAiGenerated" => {
                    let assertion = if value.as_bool().ok_or(InvalidRecord)? {
                        "ai-generated"
                    } else {
                        "none"
                    };
                    next["aiDisclosure"] = json!(assertion);
                    source["appliedAiDisclosure"] = json!(assertion);
                    let mut sources = match &work["aiProvenance"]["sources"] {
                        Value::Null => vec![],
                        Value::Array(a) => a.clone(),
                        _ => return Err(InvalidRecord),
                    };
                    sources.push(json!({"kind":"creator","assertion":assertion,
                        "assertedAt":now,"basis":"collection-defaults"}));
                    next["aiProvenance"] =
                        json!({"assertion":assertion, "sources":sources,"updatedAt":now});
                }
                _ => {}
            }
            if current.as_ref() != Some(value) {
                fields.push(field);
            }
        }
        if fields.is_empty() && !adding_destinations {
            return Ok(Decision::Skip(Skip::Unchanged));
        }
        next["fieldMetadata"] = profile;
        next["collectionDefaultsSource"] = source;
        Ok(Decision::Change { work: next, fields })
    }
}

fn account(row: &Value) -> Result<Option<&str>> {
    row.get("integrationAccountId")
        .map(|_| key(row, "integrationAccountId"))
        .transpose()
}

/// Return the previous value shown by a field change preview.
pub fn current(work: &Value, field: &str) -> Option<Value> {
    match field {
        "description" | "tags" => work.get(field).cloned(),
        "isMature" => Some(json!(work["contentRating"] != "general")),
        "isAiGenerated" => Some(json!(work["aiDisclosure"] == "ai-generated")),
        _ => work["fieldMetadata"]["shared"].get(field).cloned(),
    }
}

fn vacant(work: &Value, field: &str) -> bool {
    let absent = work["fieldMetadata"]["shared"].get(field).is_none();
    match field {
        "description" => {
            (work["description"].is_null() || work["description"] == "")
                && (work["body"].is_null() || work["body"].as_array().is_some_and(Vec::is_empty))
        }
        "tags" => work["tags"].as_array().is_some_and(Vec::is_empty),
        "isMature" => {
            work["origin"]["type"] == "local" && work["contentRating"] == "general" && absent
        }
        "isAiGenerated" => {
            work["origin"]["type"] == "local" && work["aiDisclosure"] == "none" && absent
        }
        _ => absent,
    }
}
