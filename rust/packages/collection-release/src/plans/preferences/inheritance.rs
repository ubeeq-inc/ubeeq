//! Resolve a saved hierarchy without reading storage or enabling any rule.
//! Only groups within a trigger are replaceable. They are never deep merged.
use super::{MAX, PlanError, invalid, validate};
use serde_json::{Value, json};

/// Initial values for a new Creator. Both triggers stay off.
pub fn defaults(time_zone: &str) -> Result<Value, PlanError> {
    let trigger = |text: &str| {
        json!({
            "behaviour":"off",
            "template":{"blocks":[{"id":"announcement-text","type":"paragraph","text":text}]},
            "destinations":[], "media":{"mode":"none"}, "links":{"secondary":[]},
            "completion":{"mode":"all_required"},
            "timing":{"mode":"after_publication","timeZone":time_zone},
            "latePolicy":{"mode":"hold","maximumLatenessMs":86_400_000}
        })
    };
    let value = json!({
        "schemaVersion":1,
        "initial":trigger("Now available: {{collection.title}} — {{primaryLink.url}}"),
        "additions":trigger("Added {{release.newWorkCount}} new works to {{collection.title}} — {{primaryLink.url}}")
    });
    validate(&value)?;
    Ok(value)
}

/// Validation uses the plan error contract and can identify an unknown
/// preference group. Never include the contents of a rejected patch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolutionError {
    pub code: &'static str,
    pub message: String,
}
impl From<PlanError> for ResolutionError {
    fn from(error: PlanError) -> Self {
        Self {
            code: error.code,
            message: error.message.into(),
        }
    }
}
impl std::fmt::Display for ResolutionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for ResolutionError {}

const GROUPS: [&str; 9] = [
    "behaviour",
    "template",
    "destinations",
    "media",
    "links",
    "completion",
    "timing",
    "latePolicy",
    "followUp",
];

/// Apply collection and then release overrides to a Creator setting.
/// Each layer supplies a positive revision. A null group inherits its prior
/// source. Validate the assembled settings, including disabled triggers,
/// before returning the contributing revisions and group provenance.
/// The caller is responsible for loading all layers from the same scope.
pub fn resolve(input: &Value) -> Result<Value, ResolutionError> {
    let mut revisions = json!({});
    for source in ["creator", "collection", "release"] {
        let layer = &input[source];
        if layer.is_null() && source != "creator" {
            continue;
        }
        let revision = layer["revision"]
            .as_u64()
            .filter(|n| (1..=MAX).contains(n))
            .ok_or_else(|| invalid("Preference revisions must be positive integers."))?;
        revisions[source] = json!(revision);
    }
    let mut settings = input["creator"]["settings"].clone();
    let mut inheritance = json!({"initial":{},"additions":{}});
    for kind in ["initial", "additions"] {
        let trigger = settings
            .get_mut(kind)
            .and_then(Value::as_object_mut)
            .ok_or_else(|| invalid("Choose a valid announcement trigger."))?;
        for key in trigger.keys() {
            inheritance[kind][key] = json!("creator");
        }
        for source in ["collection", "release"] {
            let patch = &input[source]["patch"][kind];
            if patch.is_null() {
                continue;
            }
            let fields = patch
                .as_object()
                .ok_or_else(|| invalid("Choose a valid announcement trigger."))?;
            for (name, value) in fields {
                if !GROUPS.contains(&name.as_str()) {
                    let message = if name.len() <= 100
                        && name
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
                    {
                        format!("Unknown preference group: {name}.")
                    } else {
                        "Unknown preference group.".into()
                    };
                    return Err(ResolutionError {
                        code: "INVALID_INPUT",
                        message,
                    });
                }
                if value.is_null() {
                    continue;
                }
                trigger.insert(name.clone(), value.clone());
                inheritance[kind][name] = json!(source);
            }
        }
    }
    validate(&settings)?;
    Ok(
        json!({"schemaVersion":1,"settings":settings,"inheritance":inheritance,"contributingRevisions":revisions}),
    )
}
