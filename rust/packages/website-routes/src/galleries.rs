use super::*;
use serde_json::json;

fn destination(choice: &Value) -> Result<()> {
    match choice["mode"].as_str() {
        Some("local") => {}
        Some("manual") => {
            addresses::external(&choice["url"], false)?;
        }
        Some("connected") => {
            if !named(&choice["destinationId"]) || !named(&choice["accountId"]) {
                return Err(issue(
                    "invalid_destination",
                    "Connected destinations require an instance and account.",
                ));
            }
        }
        _ => {
            return Err(issue(
                "invalid_destination",
                "Choose Local, a manual URL or a connected destination.",
            ));
        }
    }
    Ok(())
}
fn rule(r: &Value) -> Result<()> {
    destination(&r["destination"])?;
    if truthy(&r["missing"])
        && !matches!(r["missing"].as_str(), Some("error" | "omit" | "fallback"))
    {
        return Err(issue(
            "invalid_destination",
            "Unsupported missing-target behavior.",
        ));
    }
    if r["missing"] == "fallback" && !truthy(&r["fallback"]) {
        return Err(issue(
            "invalid_destination",
            "A fallback rule requires a separately configured destination.",
        ));
    }
    if truthy(&r["fallback"]) {
        destination(&r["fallback"])?
    }
    Ok(())
}

fn settings(site: &Value, pool: &HashSet<&Value>) -> Result<()> {
    let settings = optional_list(site, "gallerySettings", || {
        issue(
            "duplicate_selection",
            "Gallery settings must select unique publications.",
        )
    })?;
    let mut seen = HashSet::new();
    if settings.iter().any(|s| !seen.insert(&s["publicationId"])) {
        return Err(issue(
            "duplicate_selection",
            "Gallery settings must select unique publications.",
        ));
    }
    for card in settings {
        if !pool.contains(&card["publicationId"]) {
            return Err(issue(
                "foreign_reference",
                "Gallery settings must reference a selected publication.",
            ));
        }
        if card.get("description").is_some_and(|s| !short(s, 5000)) {
            return Err(issue(
                "invalid_gallery",
                "Public gallery summaries must be 5,000 characters or fewer.",
            ));
        }
        if card.get("previewAssetId").is_some_and(|s| !identifier(s)) {
            return Err(issue(
                "invalid_gallery",
                "Choose a valid public preview image.",
            ));
        }
        if truthy(&card["destination"]) {
            rule(&card["destination"])?
        }
        if truthy(&card["slug"]) {
            let slug = card["slug"]
                .as_str()
                .filter(|s| !s.contains('/'))
                .ok_or_else(|| issue("invalid_path", "Gallery slug must be a single segment."))?;
            website_path(slug)?;
        }
        if truthy(&card["canonicalUrl"]) {
            addresses::external(&card["canonicalUrl"], false)?;
        }
    }
    Ok(())
}
fn links(gallery: &Value) -> Result<()> {
    for (heading, key) in [
        ("purchaseText", "purchaseLinks"),
        ("externalLinksText", "externalLinks"),
    ] {
        if gallery.get(heading).is_some_and(|v| !short(v, 1000)) {
            return Err(issue(
                "invalid_gallery",
                "Link group text must be at most 1,000 characters.",
            ));
        }
        let Some(rows) = gallery.get(key) else {
            continue;
        };
        let rows = rows
            .as_array()
            .filter(|rows| rows.len() <= 10)
            .ok_or_else(|| {
                issue(
                    "invalid_gallery",
                    "Use up to 10 links per gallery link group.",
                )
            })?;
        for item in rows {
            if !named(&item["label"])
                || !short(&item["label"], 120)
                || !short(&item["url"], 1000)
                || item.get("priceText").is_some_and(|s| !short(s, 120))
            {
                return Err(issue(
                    "invalid_gallery",
                    "Each link needs a label and a public web address. Price text is optional.",
                ));
            }
            addresses::external(&item["url"], false)?;
        }
    }
    Ok(())
}

pub(super) fn named_rows(site: &Value) -> Result<&[Value]> {
    optional_list(site, "namedGalleries", || {
        issue(
            "invalid_gallery",
            "Use up to 100 uniquely identified website galleries.",
        )
    })
}

pub(super) fn validate(site: &Value) -> Result<()> {
    rule(&site["galleryDefault"])?;
    let pool = site["galleryPublicationIds"]
        .as_array()
        .ok_or_else(|| {
            issue(
                "invalid_gallery",
                "Name each gallery and select publications from this website.",
            )
        })?
        .iter()
        .collect::<HashSet<_>>();
    settings(site, &pool)?;
    let rows = named_rows(site)?;
    let mut seen = HashSet::new();
    if rows.len() > 100 || rows.iter().any(|g| !seen.insert(&g["id"])) {
        return Err(issue(
            "invalid_gallery",
            "Use up to 100 uniquely identified website galleries.",
        ));
    }
    let mut routes = HashSet::new();
    for row in rows {
        let slug = row["slug"]
            .as_str()
            .filter(|s| !s.is_empty() && !s.contains('/'))
            .ok_or_else(|| {
                issue(
                    "invalid_gallery",
                    "Name each gallery and select publications from this website.",
                )
            })?;
        let items = row["publicationIds"].as_array().ok_or_else(|| {
            issue(
                "invalid_gallery",
                "Name each gallery and select publications from this website.",
            )
        })?;
        let mut selected = HashSet::new();
        if !identifier(&row["id"])
            || !named(&row["title"])
            || !short(&row["title"], 120)
            || row
                .get("hostingTargetId")
                .is_some_and(|id| id == "" || !short(id, 200))
            || !matches!(row["kind"].as_str(), Some("works" | "galleries"))
            || !matches!(row["access"].as_str(), Some("free" | "preview"))
            || items
                .iter()
                .any(|id| !pool.contains(id) || !selected.insert(id))
        {
            return Err(issue(
                "invalid_gallery",
                "Name each gallery and select publications from this website.",
            ));
        }
        links(row)?;
        let parent = row["parentId"].as_str().unwrap_or_default();
        if !routes.insert((parent, website_path(slug)?)) {
            return Err(issue(
                "invalid_gallery",
                "Gallery paths must be unique within their parent.",
            ));
        }
        if truthy(&row["parentId"]) {
            let owner=rows.iter().find(|v|v["id"]==row["parentId"]).ok_or_else(||issue("invalid_gallery","Galleries support two levels. A gallery of sub-galleries can contain only Work galleries."))?;
            if owner["id"] == row["id"]
                || truthy(&owner["parentId"])
                || owner["kind"] != "galleries"
                || row["kind"] != "works"
            {
                return Err(issue(
                    "invalid_gallery",
                    "Galleries support two levels. A gallery of sub-galleries can contain only Work galleries.",
                ));
            }
        }
        if row["kind"] == "galleries" && !items.is_empty() {
            return Err(issue(
                "invalid_gallery",
                "Choose Works or sub-galleries for each gallery; mixed content is not supported yet.",
            ));
        }
    }
    Ok(())
}

pub fn website_named_gallery_path(site: &Value, gallery: &Value) -> Result<String> {
    let owner = named_rows(site)?
        .iter()
        .find(|v| truthy(&gallery["parentId"]) && v["id"] == gallery["parentId"]);
    let slug = gallery["slug"].as_str().ok_or_else(|| {
        issue(
            "invalid_gallery",
            "Name each gallery and select publications from this website.",
        )
    })?;
    let parent = match owner {
        Some(v) => format!(
            "{}/",
            v["slug"].as_str().ok_or_else(|| issue(
                "invalid_gallery",
                "Name each gallery and select publications from this website."
            ))?
        ),
        None => String::new(),
    };
    website_path(&format!("/galleries/collections/{parent}{slug}"))
}

fn public(gallery: &Value) -> bool {
    !truthy(&gallery["premium"])
        && gallery["publicAssetIds"]
            .as_array()
            .is_some_and(|rows| !rows.is_empty())
}
fn resolve(
    site: &Value,
    gallery: &Value,
    mappings: &[Value],
    target: &Value,
) -> Result<Option<String>> {
    match target["mode"].as_str() {
        Some("local") => {
            if !public(gallery) {
                return Err(issue(
                    "local_not_public",
                    "Local galleries require a complete approved public selection.",
                ));
            }
            let slug = gallery["slug"].as_str().ok_or_else(|| {
                issue(
                    "invalid_path",
                    "Use safe path segments without traversal or reserved filenames.",
                )
            })?;
            Ok(Some(website_path(&format!("/galleries/{slug}"))?))
        }
        Some("manual") => Ok(Some(
            addresses::external(&target["url"], false)?.to_string(),
        )),
        Some("connected") => {
            if !named(&target["destinationId"]) || !named(&target["accountId"]) {
                return Err(issue(
                    "invalid_destination",
                    "Connected destinations require an instance and account.",
                ));
            }
            let mut matches = mappings.iter().filter(|m| {
                m["workspaceId"] == site["workspaceId"]
                    && m["publicationId"] == gallery["publicationId"]
                    && ["destinationId", "accountId", "spaceId"]
                        .iter()
                        .all(|k| m.get(*k) == target.get(*k))
            });
            let first = matches.next();
            if matches.next().is_some() {
                return Err(issue(
                    "ambiguous_destination",
                    "More than one exact publication mapping was supplied.",
                ));
            }
            first
                .map(|row| addresses::external(&row["publicUrl"], false).map(String::from))
                .transpose()
        }
        _ => Err(issue("invalid_destination", "Unknown gallery destination.")),
    }
}

/// Use the exact workspace, publication, destination, account and optional
/// Space. Only the configured missing-target policy may select a fallback.
pub fn resolve_website_gallery(site: &Value, gallery: &Value, mappings: &[Value]) -> Result<Value> {
    if !named(&site["workspaceId"])
        || gallery["workspaceId"] != site["workspaceId"]
        || !named(&gallery["publicationId"])
        || !site["galleryPublicationIds"]
            .as_array()
            .is_some_and(|items| items.contains(&gallery["publicationId"]))
    {
        return Err(issue(
            "foreign_reference",
            "Gallery is outside the selected website pool.",
        ));
    }
    let rule = gallery
        .get("destination")
        .filter(|v| !v.is_null())
        .unwrap_or(&site["galleryDefault"]);
    let mut reply = json!({});
    let href = match resolve(site, gallery, mappings, &rule["destination"])? {
        Some(s) => s,
        None if rule["missing"] == "fallback" && truthy(&rule["fallback"]) => {
            reply["warning"] = json!("Configured fallback destination used.");
            resolve(site,gallery,mappings,&rule["fallback"])?.ok_or_else(||issue("missing_destination","The intended publication has no mapping in the selected destination/account/Space."))?
        }
        None if rule["missing"] == "omit" => {
            return Ok(json!({"local":false,"warning":"Unmapped gallery omitted."}));
        }
        None => {
            return Err(issue(
                "missing_destination",
                "The intended publication has no mapping in the selected destination/account/Space.",
            ));
        }
    };
    let local = href.starts_with('/') || gallery["generateLocal"] == true;
    if local && !public(gallery) {
        return Err(issue(
            "local_not_public",
            "Protected galleries cannot be generated locally.",
        ));
    }
    reply["local"] = json!(local);
    reply["href"] = json!(href);
    Ok(reply)
}
