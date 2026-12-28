use super::*;
use routes::path;

fn destination(v: &Value) -> Result<()> {
    match text(&v["mode"])? {
        "local" => Ok(()),
        "manual" => links::external(&v["url"], false).map(|_| ()),
        "connected" => {
            text(&v["destinationId"])?;
            text(&v["accountId"])?;
            Ok(())
        }
        _ => Err(Error::Gallery),
    }
}

fn rule(v: &Value) -> Result<()> {
    destination(&v["destination"])?;
    if let Some(missing) = v.get("missing") {
        one_of(missing, &["error", "omit", "fallback"])?;
    }
    if let Some(fallback) = v.get("fallback") {
        destination(fallback)?;
    } else if v["missing"] == "fallback" {
        return Err(Error::Gallery);
    }
    Ok(())
}

fn selection(site: &Value) -> Result<BTreeSet<&str>> {
    rule(&site["galleryDefault"])?;
    let mut all = BTreeSet::new();
    for key in rows(&site["galleryPublicationIds"])? {
        check(all.insert(text(key)?))?;
    }
    let mut settings = BTreeSet::new();
    for row in list(site, "gallerySettings")? {
        let key = text(&row["publicationId"])?;
        check(all.contains(key) && settings.insert(key))?;
        if let Some(description) = optional_str(row, "description")? {
            check(description.encode_utf16().count() <= 5000)?;
        }
        if let Some(asset) = row.get("previewAssetId") {
            id(asset)?;
        }
        if let Some(v) = row.get("destination") {
            rule(v)?;
        }
        if let Some(slug) = optional_str(row, "slug")? {
            check(!slug.contains('/'))?;
            path(slug)?;
        }
        if let Some(url) = row.get("canonicalUrl") {
            links::external(url, false)?;
        }
    }
    Ok(all)
}

fn link_groups(row: &Value) -> Result<()> {
    for (heading, group) in [
        ("purchaseText", "purchaseLinks"),
        ("externalLinksText", "externalLinks"),
    ] {
        if let Some(s) = optional_str(row, heading)? {
            check(s.encode_utf16().count() <= 1000)?;
        }
        let entries = list(row, group)?;
        check(entries.len() <= 10)?;
        for link in entries {
            check(
                text(&link["label"])?.encode_utf16().count() <= 120
                    && string(&link["url"])?.encode_utf16().count() <= 1000,
            )?;
            if let Some(s) = optional_str(link, "priceText")? {
                check(s.encode_utf16().count() <= 120)?;
            }
            links::external(&link["url"], false)?;
        }
    }
    Ok(())
}

pub(super) fn register(site: &Value, index: &mut routes::Index) -> Result<()> {
    let all = selection(site)?;
    let galleries = list(site, "namedGalleries")?;
    check(galleries.len() <= 100)?;
    let mut entries = BTreeMap::new();
    for gallery in galleries {
        let key = id(&gallery["id"])?;
        if entries.insert(key, gallery).is_some() {
            return Err(Error::Gallery);
        }
    }
    for gallery in galleries {
        let key = id(&gallery["id"])?;
        check(text(&gallery["title"])?.encode_utf16().count() <= 120)?;
        if let Some(target) = optional_str(gallery, "hostingTargetId")? {
            check(!target.is_empty() && target.encode_utf16().count() <= 200)?;
        }
        one_of(&gallery["kind"], &["works", "galleries"])?;
        one_of(&gallery["access"], &["free", "preview"])?;
        link_groups(gallery)?;
        let mut selected = BTreeSet::new();
        for pid in rows(&gallery["publicationIds"])? {
            let pid = text(pid)?;
            check(all.contains(pid) && selected.insert(pid))?;
        }
        check(gallery["kind"] != "galleries" || selected.is_empty())?;
        let slug = text(&gallery["slug"])?;
        check(!slug.contains('/'))?;
        let parent = optional_str(gallery, "parentId")?.filter(|s| !s.is_empty());
        let location = if let Some(parent) = parent {
            let record = entries.get(parent).ok_or(Error::Gallery)?;
            check(
                gallery["kind"] == "works"
                    && record["kind"] == "galleries"
                    && optional_str(record, "parentId")?
                        .unwrap_or_default()
                        .is_empty(),
            )?;
            format!("/galleries/collections/{}/{slug}", text(&record["slug"])?)
        } else {
            format!("/galleries/collections/{slug}")
        };
        index.insert(format!("gallery:{key}"), path(&location)?, true)?;
    }
    Ok(())
}
