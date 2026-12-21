use super::{
    ReadError::InvalidRecord,
    Result,
    projection::{draft, preset},
};
use serde_json::{Value, json};

fn detach(record: &mut Value, reusable: bool) -> Result<()> {
    let settings = &mut record["settings"];
    let map = settings.as_object_mut().ok_or(InvalidRecord)?;
    for key in ["releaseTime", "commerceOffer", "offerId"] {
        map.remove(key);
    }
    if let Some(metadata) = map.get_mut("metadata") {
        metadata["overrides"]
            .as_array_mut()
            .ok_or(InvalidRecord)?
            .retain(|v| {
                v["accountId"].as_str().is_none_or(str::is_empty)
                    && v["targetIds"].as_array().is_none_or(Vec::is_empty)
            });
    }
    for dest in settings["publishDestinations"]
        .as_array_mut()
        .ok_or(InvalidRecord)?
    {
        let d = dest.as_object_mut().ok_or(InvalidRecord)?;
        d.remove("connectionId");
        d.remove("targetId");
    }
    let a = settings["announce"].as_object_mut().ok_or(InvalidRecord)?;
    a.insert("destinationIds".into(), json!([]));
    if a.get("mode").and_then(Value::as_str) != Some("off") {
        a.insert("mode".into(), json!("draft"));
    }
    a.remove("followUp");
    a.remove("followUpDelayMs");
    if let Some(template) = a.get_mut("template") {
        let template = template.as_object_mut().ok_or(InvalidRecord)?;
        template.remove("destinationOverrides");
        template.remove("destinationCustomizations");
    }
    if let Some(t) = a.get_mut("timing")
        && t["mode"] == "at_time"
    {
        *t = json!({"mode":"after_publication","timeZone":t["civilTime"]["timeZone"].as_str().ok_or(InvalidRecord)?});
    }
    if reusable
        && a.get("media")
            .is_some_and(|v| v["mode"] == "managed_previews")
    {
        a.insert("media".into(), json!({"mode":"none"}));
        a.insert("mediaRequirement".into(), json!("select_managed_previews"));
    }
    Ok(())
}

pub(super) fn export(drafts: &[Value], presets: &[Value]) -> Result<Value> {
    let mut private = Vec::new();
    let mut reusable = Vec::new();
    for source in drafts.iter().filter(|row| row["state"] != "cancelled") {
        let mut d = draft(source)?;
        d.as_object_mut().ok_or(InvalidRecord)?.remove("review");
        d["actorId"] = json!("restore-required");
        d["state"] = json!("draft");
        d["operationIds"] = json!([]);
        detach(&mut d, false)?;
        private.push(d);
    }
    for row in presets {
        let mut p = preset(row)?;
        p["isDefault"] = json!(false);
        detach(&mut p, true)?;
        reusable.push(p);
    }
    Ok(
        json!({"schemaVersion":1,"destinationBindingsRequireReview":true,"drafts":private,"presets":reusable}),
    )
}
