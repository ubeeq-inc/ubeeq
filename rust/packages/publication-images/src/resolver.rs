use crate::{
    Error, VARIANTS, configuration_revision, fingerprint, inherited_selection, is_identifier,
    revision, safe_integer, validate_selection,
};
use serde_json::{Value, json};

const CONTEXT_UNAVAILABLE: &str = "publication_context_unavailable";
const IMAGE_UNAVAILABLE: &str = "publication_image_unavailable";

#[derive(Clone, Copy)]
struct Source<'a> {
    name: &'static str,
    id: &'a Value,
    row: &'a Value,
}

impl<'a> Source<'a> {
    fn at(self, scope: &str) -> Result<Value, Error> {
        let mut result = json!({"source":self.name,"id":self.id,"scope":scope});
        let rev = if self.name == "publication" {
            Some(configuration_revision(self.row)?)
        } else {
            revision(self.row, "revision")?
        };
        if let Some(n) = rev {
            result["revision"] = json!(n);
        }
        Ok(result)
    }

    fn preference(self, connection: &str, destination: &str) -> Option<(&'a Value, &'static str)> {
        let prefs = &self.row["preferences"];
        if let Some(choice) = prefs["connections"].get(connection) {
            return Some((choice, "connection"));
        }
        // Work settings support a connection and a default, but no platform scope.
        if self.name != "work"
            && let Some(choice) = prefs["platforms"].get(destination)
        {
            return Some((choice, "platform"));
        }
        prefs.get("default").map(|value| (value, "default"))
    }
}

fn same_owner(row: &Value, publication: &Value) -> bool {
    row["tenantId"] == publication["tenantId"] && row["creatorId"] == publication["creatorId"]
}

fn check_identity(input: &Value) -> Result<(), Error> {
    let p = &input["publication"];
    let connection = &input["connection"];
    if [
        "tenantId",
        "creatorId",
        "workId",
        "publicationId",
        "connectionId",
        "destination",
    ]
    .iter()
    .any(|id| !is_identifier(&p[*id]))
        || [&input["work"], connection, &input["creator"]]
            .iter()
            .any(|row| !same_owner(row, p))
        || input["work"]["workId"] != p["workId"]
        || connection["connectionId"] != p["connectionId"]
        || connection["destination"] != p["destination"]
    {
        return Err(Error::NotFound);
    }
    Ok(())
}

struct Context<'a> {
    id: Option<&'a Value>,
    member: Option<Source<'a>>,
    scope: &'static str,
    blocked: bool,
}

fn context<'a>(input: &'a Value, selection: &'a Value) -> Result<Context<'a>, Error> {
    let p = &input["publication"];
    let collections = input["collections"]
        .as_array()
        .ok_or(Error::InvalidSelection)?;
    let eligible = collections.iter().filter(|c| {
        same_owner(c, p)
            && c["workIds"]
                .as_array()
                .is_some_and(|ids| ids.contains(&p["workId"]))
    });
    let (id, scope) = if selection["context"]["mode"] == "collection" {
        (selection["context"].get("collectionId"), "override")
    } else if let Some(id) = input["work"]
        .get("defaultsCollectionId")
        .filter(|id| !id.is_null())
    {
        (Some(id), "defaults-source")
    } else {
        let mut choices = eligible.clone();
        let first = choices.next();
        (
            first
                .filter(|_| choices.next().is_none())
                .and_then(|c| c.get("collectionId")),
            "sole-membership",
        )
    };
    let member = id
        .filter(|v| v.as_str().is_some_and(|s| !s.is_empty()))
        .and_then(|id| eligible.into_iter().find(|c| c["collectionId"] == *id))
        .map(|row| Source {
            name: "collection",
            id: &row["collectionId"],
            row,
        });
    let blocked = truthy(&p["unresolvedImageContext"])
        || id.is_some_and(truthy) && member.is_none()
        || input
            .get("requestedCollectionId")
            .is_some_and(|v| Some(v) != id);
    Ok(Context {
        id,
        member,
        scope,
        blocked,
    })
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

fn available(variant: &str, recipe: &Value) -> bool {
    VARIANTS.contains(&variant)
        && recipe["enabled"] == true
        && recipe["available"] == true
        && recipe["recipeFingerprint"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
        && ["width", "height"].iter().all(|key| {
            recipe
                .get(*key)
                .is_none_or(|v| safe_integer(v).is_some_and(|n| n > 0))
        })
}

/// Resolve settings for a previously authorized publication. Collection
/// memberships, preferences and rendition availability come from the host.
/// A successful resolution can have blockers. Never dispatch with blockers.
pub fn resolve(
    input: &Value,
    validate_watermark: &impl Fn(&Value) -> Result<Value, Error>,
) -> Result<Value, Error> {
    check_identity(input)?;
    let p = &input["publication"];
    let configuration_revision = configuration_revision(p)?;
    let selection = match p.get("imageSelection") {
        Some(value) => validate_selection(value, validate_watermark)?,
        None => inherited_selection(),
    };
    let ctx = context(input, &selection)?;
    let publication = Source {
        name: "publication",
        id: &p["publicationId"],
        row: p,
    };
    let work = Source {
        name: "work",
        id: &p["workId"],
        row: &input["work"],
    };
    let creator = Source {
        name: "creator",
        id: &p["creatorId"],
        row: &input["creator"],
    };
    let platform = Source {
        name: "platform",
        id: &p["destination"],
        row: &input["platform"],
    };
    let connection = p["connectionId"].as_str().ok_or(Error::NotFound)?;
    let destination = p["destination"].as_str().ok_or(Error::NotFound)?;
    let (chosen, source, scope) = if let Some(value) = selection["variant"].get("value") {
        (value, publication, "override")
    } else {
        [Some(work), ctx.member, Some(creator)]
            .into_iter()
            .flatten()
            .find_map(|source| {
                source
                    .preference(connection, destination)
                    .map(|(value, scope)| (value, source, scope))
            })
            .unwrap_or((&platform.row["variant"], platform, "default"))
    };
    let variant = chosen.as_str().ok_or(Error::InvalidSelection)?;
    let mut provenance = json!({"variant":source.at(scope)?});
    let mark = selection["watermark"]
        .get("value")
        .map(|value| (value, publication, "override"))
        .or_else(|| {
            ctx.member.and_then(|c| {
                c.row["preferences"]
                    .get("watermark")
                    .map(|v| (v, c, "default"))
            })
        })
        .or_else(|| {
            creator.row["preferences"]
                .get("watermark")
                .map(|v| (v, creator, "default"))
        })
        .or_else(|| {
            platform
                .row
                .get("watermark")
                .map(|v| (v, platform, "default"))
        });
    let watermark = if let Some((value, source, scope)) = mark {
        let normalized = validate_watermark(value)?;
        provenance["watermark"] = source.at(scope)?;
        Some(normalized)
    } else {
        None
    };
    let recipe = &input["variants"][variant];
    let mut blockers = Vec::new();
    if ctx.blocked {
        blockers.push(CONTEXT_UNAVAILABLE);
    }
    if !available(variant, recipe) {
        blockers.push(IMAGE_UNAVAILABLE);
    }
    let dormant = variant == "original"
        || !recipe["watermarkEnabled"].as_bool().unwrap_or(matches!(
            variant,
            "share" | "share-alternate" | "watermarked-original"
        ));
    if let Some(member) = ctx.member {
        let owner = if ctx.scope == "override" {
            publication
        } else {
            member
        };
        provenance["context"] = owner.at(ctx.scope)?;
    }

    // A missing field is omitted from both hashes. Explicit nulls in saved
    // data and dimensions reported on only one axis still affect identity.
    let mut effective = json!({"variant":variant,"blockers":blockers});
    for key in ["recipeFingerprint", "width", "height"] {
        if let Some(value) = recipe.get(key) {
            effective[key] = value.clone();
        }
    }
    if let Some(id) = ctx.id {
        effective["collectionId"] = id.clone();
    }
    if !dormant && let Some(value) = &watermark {
        effective["watermark"] = value.clone();
    }
    let dependency = json!({
        "tenantId":p["tenantId"],"creatorId":p["creatorId"],"workId":p["workId"],
        "publicationId":publication.id,"connectionId":connection,"destination":destination,
        "configurationRevision":configuration_revision,"effective":effective
    });
    let mut result = json!({
        "publicationId":publication.id,"configurationRevision":configuration_revision,"variant":variant,
        "watermarkDormant":dormant,"provenance":provenance,"blockers":blockers,
        "imageFingerprint":fingerprint(&effective)?,"dependencyFingerprint":fingerprint(&dependency)?
    });
    if let Some(value) = watermark {
        result["watermark"] = value;
    }
    if let Some(id) = ctx.id.filter(|id| truthy(id)) {
        result["collectionId"] = id.clone();
    }
    if truthy(&recipe["width"]) && truthy(&recipe["height"]) {
        result["dimensions"] = json!({"width":recipe["width"],"height":recipe["height"]});
    }
    Ok(result)
}
