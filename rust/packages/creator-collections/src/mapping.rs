//! Validate one local collection destination against its scoped membership
//! and competing authorities. This does not reserve a gallery or publish.
use super::{Scope, Value};
use std::collections::HashSet;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum MappingError {
    Settings,
    Selection,
    Rules,
    GalleryOwned,
    InboundAuthority,
    FieldAuthority,
}

impl MappingError {
    pub fn code(self) -> &'static str {
        match self {
            Self::Settings | Self::Selection | Self::Rules => "invalid_mapping",
            Self::GalleryOwned => "gallery_owned",
            Self::InboundAuthority => "inbound_authority",
            Self::FieldAuthority => "field_authority",
        }
    }
    pub fn message(self) -> &'static str {
        match self {
            Self::Settings => "Choose valid destination settings.",
            Self::Selection => "Selected Works must be unique collection members.",
            Self::Rules => "Choose one authority per native field.",
            Self::GalleryOwned => {
                "This gallery already belongs to another mapping. Open its collection or import a detached copy."
            }
            Self::InboundAuthority => {
                "Detach the existing inbound mirror before choosing another collection source."
            }
            Self::FieldAuthority => {
                "A native field already has an authority. Review its current mapping first."
            }
        }
    }
}

fn settings(m: &Value) -> bool {
    [
        "id",
        "collectionId",
        "accountId",
        "remoteGalleryId",
        "audience",
        "representation",
    ]
    .into_iter()
    .all(|field| m[field].as_str().is_some_and(|s| !s.is_empty()))
        && matches!(
            m["authority"].as_str(),
            Some("platform" | "native" | "manual")
        )
        && matches!(m["execution"].as_str(), Some("manual" | "automatic"))
        && matches!(
            m["role"].as_str(),
            Some("full" | "preview" | "followers" | "custom")
        )
        && matches!(m["scope"].as_str(), Some("released" | "selected"))
        && matches!(m["reconciliation"].as_str(), Some("exact" | "custom"))
        && matches!(m["removalPolicy"].as_str(), Some("review" | "propagate"))
        && ["revision", "generation"].into_iter().all(|field| {
            m[field]
                .as_u64()
                .is_some_and(|n| (1..=9_007_199_254_740_991).contains(&n))
        })
        && m["enabled"].is_boolean()
}

impl Scope<'_> {
    /// Apply the original destination contract, including its conflict
    /// ordering. Supply the complete set of competing mappings, and current
    /// member IDs for the selected collection, from an authorized snapshot.
    /// Hosts must verify account control and conditionally reserve the
    /// gallery in the same transaction that stores the validated proposal.
    pub fn validate_mapping(
        &self,
        mapping: &Value,
        existing: &[&Value],
        members: &[&str],
    ) -> Result<(), MappingError> {
        use MappingError::*;
        // The portable contract uses an enclosing scope. Some stores also
        // carry explicit identifiers, which must agree with the envelope.
        let scoped = |m: &Value| {
            m.is_object()
                && m.get("tenantId").is_none_or(|id| id == self.tenant)
                && m.get("creatorId").is_none_or(|id| id == self.creator)
        };
        if !scoped(mapping) || !settings(mapping) || !existing.iter().all(|m| scoped(m)) {
            return Err(Settings);
        }
        let mut available: HashSet<_> = members.iter().copied().collect();
        for item in mapping["selections"].as_array().ok_or(Selection)? {
            if !available.remove(item["workId"].as_str().ok_or(Selection)?) {
                return Err(Selection);
            }
        }
        let mut fields = HashSet::new();
        for rule in mapping["fieldRules"].as_array().ok_or(Rules)? {
            let field = rule["field"].as_str().ok_or(Rules)?;
            if !matches!(field, "title" | "description" | "cover" | "order")
                || !matches!(rule["authority"].as_str(), Some("platform" | "native"))
                || !fields.insert(field)
            {
                return Err(Rules);
            }
        }
        if mapping["enabled"] == false {
            return Ok(());
        }
        let other = existing
            .iter()
            .copied()
            .filter(|m| m["enabled"] == true && m["id"] != mapping["id"]);
        if other.clone().any(|m| {
            m["accountId"] == mapping["accountId"]
                && m["remoteGalleryId"] == mapping["remoteGalleryId"]
        }) {
            return Err(GalleryOwned);
        }
        let mut same = other.filter(|m| m["collectionId"] == mapping["collectionId"]);
        if mapping["authority"] == "platform" && same.clone().any(|m| m["authority"] == "platform")
        {
            return Err(InboundAuthority);
        }
        if same.any(|m| {
            m["fieldRules"].as_array().is_some_and(|rules| {
                rules
                    .iter()
                    .any(|r| r["field"].as_str().is_some_and(|k| fields.contains(k)))
            })
        }) {
            return Err(FieldAuthority);
        }
        Ok(())
    }
}
