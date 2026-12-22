//! Local content-v1 parity driver. Only synthetic fixtures from compare.mjs.
use serde_json::{Value, json};
use std::io::{self, BufRead};
use ubeeq_portability::{Error, Limits, Resource, Target, parse_with_limits};

fn execute(input: &Value) -> Result<Value, Error> {
    let src = input["data"].as_str().ok_or(Error::InvalidJson)?;
    let mut limits = Limits::default();
    for (bound, key) in [
        (&mut limits.bytes, "maxBytes"),
        (&mut limits.depth, "maxDepth"),
        (&mut limits.nodes, "maxNodes"),
    ] {
        if let Some(n) = input["limits"].get(key) {
            *bound = n
                .as_u64()
                .ok_or(Error::Budget)?
                .try_into()
                .map_err(|_| Error::Budget)?;
        }
    }
    // Announcement settings here have no external scheduling, customer
    // bindings or custom template engine. Test the host veto separately.
    let parsed = parse_with_limits(src.as_bytes(), limits, |row| {
        row["settings"]["announce"].get("template").is_none()
    })?;
    let counts = parsed.counts();
    let mut out = json!({"creatorId":parsed.creator(),"tenantId":parsed.tenant(),"counts":counts,"relatedIds":parsed.related_ids()});
    if let Some(inventory) = input.get("inventory") {
        let mut target = Target {
            tenant: inventory["targetTenantId"]
                .as_str()
                .ok_or(Error::InvalidTarget)?,
            creator: inventory["targetCreatorId"]
                .as_str()
                .ok_or(Error::InvalidTarget)?,
            existing: Default::default(),
        };
        for resource in Resource::ALL {
            let mut label = resource.name().to_owned();
            label[..1].make_ascii_uppercase();
            if let Some(values) = inventory.get(format!("existing{label}Ids")) {
                let ids = values.as_array().ok_or(Error::InvalidTarget)?;
                if ids.len() > 100_000 {
                    return Err(Error::InvalidTarget);
                }
                target.existing.insert(
                    resource,
                    ids.iter()
                        .map(|v| v.as_str().ok_or(Error::InvalidTarget))
                        .collect::<Result<_, _>>()?,
                );
            }
        }
        out["plan"] = parsed.plan(&target)?;
    }
    if let Some(slugs) = input.get("lookup") {
        let mut seen = std::collections::BTreeSet::new();
        for item in slugs.as_array().ok_or(Error::InvalidSlugs)? {
            seen.insert((
                if item[0] == "work" {
                    Resource::Work
                } else {
                    Resource::Collection
                },
                item[1].as_str().ok_or(Error::InvalidSlugs)?,
            ));
        }
        out["slugs"] = json!(parsed.slug_conflicts(
            input["maxCandidates"].as_u64().unwrap_or_default() as usize,
            &seen
        )?);
    }
    if let Some(target) = input.get("target") {
        out["fingerprint"] = json!(parsed.restore_fingerprint(target, &input["bindings"])?)
    }
    Ok(out)
}
fn main() {
    for line in io::stdin().lock().lines().map_while(Result::ok) {
        let fixture: Value = serde_json::from_str(&line).expect("fixture");
        match execute(&fixture) {
            Ok(output) => println!("{output}"),
            Err(_) => println!("null"),
        }
    }
}
