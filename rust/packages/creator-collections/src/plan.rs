//! Compare an authorized collection snapshot with observed membership.
//! The plan is evidence for review. It grants no execution authority.
use super::{Scope, Value, json};
use std::collections::{HashMap, HashSet};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidPlan;

impl InvalidPlan {
    pub fn code(self) -> &'static str {
        "invalid_mapping"
    }
    pub fn message(self) -> &'static str {
        "Planning inputs do not match the destination configuration."
    }
}

type Result<T> = std::result::Result<T, InvalidPlan>;

/// Supply a single consistent home-cell snapshot. The host is responsible
/// for current account control, a verified capability revision and checking
/// all seven input revisions at the time the plan is used.
pub struct Comparison<'a> {
    pub id: &'a str,
    pub mapping: &'a Value,
    pub inputs: &'a Value,
    pub capabilities: &'a Value,
    pub observation: &'a Value,
    pub members: &'a [Value],
    pub now: &'a str,
}

fn id(value: &Value) -> Result<&str> {
    value
        .as_str()
        .filter(|v| !v.trim().is_empty())
        .ok_or(InvalidPlan)
}

fn timestamp(value: &str) -> Result<i128> {
    let time = OffsetDateTime::parse(value, &Rfc3339).map_err(|_| InvalidPlan)?;
    Ok(time.unix_timestamp_nanos().div_euclid(1_000_000))
}

fn expires(ms: i128) -> Result<String> {
    let t = OffsetDateTime::from_unix_timestamp_nanos(ms * 1_000_000).map_err(|_| InvalidPlan)?;
    if !(0..=9999).contains(&t.year()) {
        return Err(InvalidPlan);
    }
    Ok(format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        t.year(),
        t.month() as u8,
        t.day(),
        t.hour(),
        t.minute(),
        t.second(),
        t.millisecond()
    ))
}

fn ordered_unique<'a>(items: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
    let mut seen = HashSet::new();
    items
        .into_iter()
        .filter(|item| seen.insert(*item))
        .collect()
}

struct Review<'a> {
    intended: Vec<&'a str>,
    blocked: Vec<Value>,
    excluded: Vec<Value>,
    additions: Vec<&'a str>,
    removals: Vec<&'a str>,
    inbound_additions: Vec<&'a str>,
    inbound_removals: Vec<&'a str>,
    inbound_review: bool,
}

impl<'a> Comparison<'a> {
    fn validate(&self, scope: &Scope<'_>) -> Result<()> {
        let (m, o, inputs, c, members) = (
            self.mapping,
            self.observation,
            self.inputs,
            self.capabilities,
            self.members,
        );
        let selected = m["selections"].as_array().ok_or(InvalidPlan)?;
        let resolved = o["resolvedWorks"].as_array().ok_or(InvalidPlan)?;
        let scoped = |v: &Value| {
            v.is_object()
                && v.get("tenantId").is_none_or(|s| s == scope.tenant)
                && v.get("creatorId").is_none_or(|s| s == scope.creator)
                && v["contentRestoreId"].is_null()
        };
        let valid_inputs = [
            "membership",
            "metadata",
            "release",
            "access",
            "mapping",
            "generation",
            "capability",
        ]
        .into_iter()
        .all(|k| {
            inputs[k]
                .as_u64()
                .is_some_and(|n| n <= 9_007_199_254_740_991)
        });
        if self.id.trim().is_empty()
            || ![m, o, inputs, c]
                .into_iter()
                .chain(members)
                .chain(selected)
                .chain(resolved)
                .all(scoped)
            || !valid_inputs
            || inputs["mapping"] == 0
            || inputs["generation"] == 0
            || m["enabled"] != true
            || !matches!(
                m["authority"].as_str(),
                Some("native" | "platform" | "manual")
            )
            || !matches!(m["scope"].as_str(), Some("released" | "selected"))
            || !matches!(m["reconciliation"].as_str(), Some("custom" | "exact"))
            || !matches!(m["removalPolicy"].as_str(), Some("review" | "propagate"))
            || !matches!(o["source"].as_str(), Some("api" | "manual"))
            || !o["complete"].is_boolean()
            || [
                "listMembership",
                "completeMembership",
                "addMembership",
                "removeMembership",
                "membershipMayChangeAccess",
            ]
            .iter()
            .any(|k| !c[*k].is_boolean())
            || o["mappingId"] != id(&m["id"])?
            || inputs["mapping"] != m["revision"]
            || inputs["generation"] != m["generation"]
            || inputs["capability"] != c["revision"]
        {
            return Err(InvalidPlan);
        }
        Ok(())
    }

    fn compare(&self, reliable: bool) -> Result<Review<'a>> {
        let (m, o, members) = (self.mapping, self.observation, self.members);
        let inbound = m["authority"] == "platform";
        let exact = m["reconciliation"] == "exact";
        let selected = m["selections"].as_array().ok_or(InvalidPlan)?;
        let resolved = o["resolvedWorks"].as_array().ok_or(InvalidPlan)?;
        let restricted = m["scope"] == "selected";
        let mut blocked = vec![];
        let mut excluded = vec![];
        let native = ordered_unique(
            members
                .iter()
                .map(|r| id(&r["workId"]))
                .collect::<Result<Vec<_>>>()?,
        );
        let current: HashSet<_> = native.iter().copied().collect();
        let mut choices = HashMap::new();
        for choice in selected {
            let work = id(&choice["workId"])?;
            let publication = choice
                .get("publicationId")
                .filter(|p| !p.is_null())
                .map(id)
                .transpose()?;
            if choices.insert(work, publication).is_some() {
                return Err(InvalidPlan);
            }
            if restricted && !current.contains(work) {
                blocked.push(json!({"workId":work,"reason":"Selected Work is no longer a collection member."}));
            }
        }
        let mut publications = vec![];
        if !inbound {
            for member in members {
                let work = id(&member["workId"])?;
                if restricted && !choices.contains_key(work) {
                    continue;
                }
                let reason = if !member["released"].as_bool().ok_or(InvalidPlan)? {
                    Some("Not released for this destination.")
                } else {
                    member["exclusion"].as_str().filter(|s| !s.is_empty())
                };
                if let Some(reason) = reason {
                    excluded.push(json!({"workId":work,"reason":reason}));
                } else if let Some(pub_id) = choices
                    .get(work)
                    .copied()
                    .flatten()
                    .or_else(|| member["publicationId"].as_str())
                    .filter(|s| !s.is_empty())
                {
                    publications.push(pub_id);
                } else {
                    blocked.push(json!({"workId":work,"reason":"Required Publication is missing; review publication separately."}));
                }
            }
        }
        let intended = ordered_unique(publications);
        let remote = ordered_unique(
            o["publicationIds"]
                .as_array()
                .ok_or(InvalidPlan)?
                .iter()
                .map(id)
                .collect::<Result<Vec<_>>>()?,
        );
        let mut bindings = HashMap::new();
        for row in resolved {
            let publication = id(&row["publicationId"])?;
            let work = row
                .get("workId")
                .filter(|v| !v.is_null())
                .map(id)
                .transpose()?;
            if bindings
                .insert(publication, work)
                .is_some_and(|old| old != work)
            {
                return Err(InvalidPlan);
            }
        }
        // The review prompt includes potential exact differences even
        // for an inbound source. Never expose these as outbound removals.
        let inbound_review = inbound && exact && !remote.is_empty();
        let (mut additions, mut removals, mut inbound_additions, mut inbound_removals) =
            (vec![], vec![], vec![], vec![]);
        if inbound {
            let mut source = vec![];
            for &p in &remote {
                if let Some(work) = bindings.get(p).copied().flatten() {
                    source.push(work)
                } else {
                    blocked.push(json!({"reason":format!("Unresolved remote Publication: {p}")}));
                }
            }
            let source = ordered_unique(source);
            inbound_additions.extend(source.iter().copied().filter(|w| !current.contains(w)));
            // No missing Work can imply removal while identity, coverage or
            // freshness is in doubt.
            if reliable && blocked.is_empty() {
                let known: HashSet<_> = source.into_iter().collect();
                inbound_removals.extend(native.into_iter().filter(|w| !known.contains(w)));
            }
        } else {
            let actual: HashSet<_> = remote.iter().copied().collect();
            additions.extend(intended.iter().copied().filter(|p| !actual.contains(p)));
            if exact {
                let expected: HashSet<_> = intended.iter().copied().collect();
                removals.extend(remote.into_iter().filter(|p| !expected.contains(p)));
            }
        }

        Ok(Review {
            intended,
            blocked,
            excluded,
            additions,
            removals,
            inbound_additions,
            inbound_removals,
            inbound_review,
        })
    }
}

impl Scope<'_> {
    /// Compare publication identities in first-occurrence order. Only a fresh,
    /// complete API observation can establish an exact membership match.
    pub fn plan_destination(&self, request: Comparison<'_>) -> Result<Value> {
        request.validate(self)?;
        let Comparison {
            id: plan_id,
            mapping: m,
            inputs,
            capabilities: c,
            observation: o,
            now,
            ..
        } = request;
        let observed = timestamp(id(&o["observedAt"])?)?;
        let at = timestamp(now)?;
        let ttl = c["freshnessMs"]
            .as_u64()
            .filter(|n| *n > 0)
            .ok_or(InvalidPlan)?;
        let deadline = observed + i128::from(ttl);
        let fresh = observed <= at && at <= deadline;
        let complete =
            o["complete"] == true && c["listMembership"] == true && c["completeMembership"] == true;

        let Review {
            intended,
            blocked,
            excluded,
            additions,
            mut removals,
            inbound_additions,
            inbound_removals,
            inbound_review,
        } = request.compare(complete && fresh)?;
        let mut steps = vec![];
        if !complete {
            steps.push(
                "Complete or restricted membership cannot be verified; removals are blocked.",
            );
        }
        if !fresh {
            steps.push("Refresh membership before applying this plan.");
        }
        if m["authority"] == "manual" {
            steps.push("Complete changes on the platform and confirm the specific actions.");
        }
        if m["authority"] == "native"
            && ((!additions.is_empty() && c["addMembership"] != true)
                || (!removals.is_empty() && c["removeMembership"] != true))
        {
            steps.push("Membership writes are unavailable; complete changes on the platform.");
        }
        if m["removalPolicy"] == "review"
            && (inbound_review || !removals.is_empty() || !inbound_removals.is_empty())
        {
            steps.push("Review membership removals.");
        }
        let different = !(additions.is_empty()
            && removals.is_empty()
            && inbound_additions.is_empty()
            && inbound_removals.is_empty());
        let verification = if c["listMembership"] != true {
            "unavailable"
        } else if !fresh {
            "stale"
        } else if !complete {
            "incomplete"
        } else if o["source"] == "manual" {
            "manually_confirmed"
        } else {
            "api_verified"
        };
        let comparison = if !blocked.is_empty() {
            "unresolved"
        } else if !complete || !fresh {
            "unknown"
        } else if different {
            "changes_pending"
        } else {
            "up_to_date"
        };
        let mut effects = vec!["membership"];
        if c["membershipMayChangeAccess"] == true {
            effects.push("access");
        }
        if !complete || !fresh {
            removals.clear();
        }
        Ok(json!({
            "id":plan_id,"mappingId":m["id"],"inputs":inputs,"observationId":id(&o["id"])?,
            "createdAt":now,"expiresAt":expires(deadline)?,"intendedPublicationIds":intended,
            "additions":additions,"removals":removals,"inboundAdditions":inbound_additions,
            "inboundRemovals":inbound_removals,"excluded":excluded,"blocked":blocked,
            "manualSteps":steps,"effects":effects,"comparison":comparison,"verification":verification,
            "exact":m["reconciliation"] == "exact" && comparison=="up_to_date" && o["source"]=="api"
        }))
    }
}
