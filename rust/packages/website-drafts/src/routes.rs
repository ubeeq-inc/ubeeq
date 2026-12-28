use super::*;
use icu_normalizer::ComposingNormalizer;
use regex::Regex;
use std::fmt::Write;
use std::sync::LazyLock;

static SEGMENT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[\p{L}\p{N}][\p{L}\p{N}_-]*$").unwrap());

/// Match the directory URL keys used by the website renderer. An
/// already encoded path is not an alternative spelling of a slug.
pub(super) fn path(raw: &str) -> Result<String> {
    if raw.encode_utf16().count() > 1024 || raw.chars().any(|c| c <= ' ' || "%\\?#\x7f".contains(c))
    {
        return Err(Error::InvalidPath);
    }
    let normalized = ComposingNormalizer::new_nfc().normalize(raw).to_lowercase();
    let mut result = String::from("/");
    for part in normalized.split('/').filter(|s| !s.is_empty()) {
        if !SEGMENT.is_match(part)
            || matches!(part, "con" | "prn" | "aux" | "nul" | "com1" | "lpt1")
        {
            return Err(Error::InvalidPath);
        }
        for byte in part.bytes() {
            if byte.is_ascii() {
                result.push(char::from(byte));
            } else {
                write!(result, "%{byte:02X}").map_err(|_| Error::InvalidPath)?;
            }
        }
        result.push('/');
    }
    Ok(result)
}

#[derive(Default)]
pub(super) struct Index {
    pub occupied: BTreeSet<String>,
    // Keep resource order for deterministic historical aliases.
    pub resources: Vec<(String, String)>,
    pub targets: BTreeSet<String>,
}

type Pages<'a> = BTreeMap<&'a str, &'a Value>;

fn menu_parent<'a>(page: &'a Value, property: &str) -> Result<Option<&'a str>> {
    match page.get(property) {
        Some(Value::Null) => Ok(None),
        Some(value) => text(value).map(Some),
        None => optional_str(page, "parentId"),
    }
}

fn navigation(pages: &Pages<'_>) -> Result<()> {
    for (menu, parent_key) in [
        ("navigation", "navigationParentId"),
        ("footerNavigation", "footerNavigationParentId"),
    ] {
        for (&key, &page) in pages {
            if let Some(v) = page.get(menu) {
                check(v.is_boolean())?;
            }
            if let Some(value) = page.get(parent_key).filter(|v| !v.is_null()) {
                let parent = text(value)?;
                check(parent != key && pages.contains_key(parent))?;
            }
            if page[menu] != true {
                continue;
            }
            if let Some(parent) = menu_parent(page, parent_key)?
                .and_then(|k| pages.get(k))
                .filter(|v| v[menu] == true)
            {
                let grandparent = menu_parent(parent, parent_key)?.and_then(|k| pages.get(k));
                check(parent["id"] != key && grandparent.is_none_or(|v| v[menu] != true))?;
            }
        }
    }
    Ok(())
}

fn page_fields(site: &Value, page: &Value) -> Result<()> {
    check(
        page["websiteId"] == site["id"]
            && page["workspaceId"] == site["workspaceId"]
            && page["order"].is_number(),
    )?;
    text(&page["documentId"])?;
    text(&page["title"])?;
    revision(page)?;
    one_of(&page["kind"], &["page", "home", "portfolio", "update"])?;
    one_of(&page["state"], &["draft", "ready", "archived"])?;
    optional_str(page, "heading")?;
    if let Some(show) = page.get("showHeading") {
        check(show.is_boolean())?;
    }
    if let Some(template) = page.get("template") {
        one_of(
            template,
            &["standard", "cover", "profile", "portfolio", "gallery"],
        )?;
    }
    for key in ["coverPosition", "backgroundPosition"] {
        if let Some(position) = page.get(key) {
            for axis in ["x", "y"] {
                check(
                    position[axis]
                        .as_f64()
                        .is_some_and(|n| (0.0..=1.0).contains(&n)),
                )?;
            }
        }
    }
    for key in ["coverAssetId", "backgroundAssetId"] {
        if let Some(asset) = page.get(key).filter(|v| *v != "") {
            id(asset)?;
        }
    }
    for key in ["navigationOrder", "footerNavigationOrder"] {
        if let Some(order) = page.get(key) {
            number(order)?;
        }
    }
    if let Some(canonical) = page.get("canonicalUrl").filter(|v| *v != "") {
        links::external(canonical, false)?;
    }
    Ok(())
}

fn page_route(page: &Value, pages: &Pages<'_>) -> Result<String> {
    let parent = optional_str(page, "parentId")?.filter(|p| !p.is_empty());
    if page["kind"] == "home" {
        check(
            parent.is_none()
                && optional_str(page, "slug")?.unwrap_or_default().is_empty()
                && page["state"] == "ready",
        )?;
        return Ok("/".to_owned());
    }
    let slug = text(&page["slug"])?;
    check(!slug.contains('/'))?;
    if page["kind"] == "update" {
        check(parent.is_none())?;
        return path(&format!("/updates/{slug}"));
    }
    let route = if let Some(key) = parent {
        let row = pages.get(key).ok_or(Invalid)?;
        check(
            page["id"] != key
                && row["kind"] != "home"
                && row["kind"] != "update"
                && row["state"] != "archived"
                && optional_str(row, "parentId")?
                    .unwrap_or_default()
                    .is_empty(),
        )?;
        path(&format!("/{}/{slug}", text(&row["slug"])?))?
    } else {
        path(&format!("/{slug}"))?
    };
    if route != "/galleries/"
        && ["/galleries/", "/updates/", "/assets/", "/page/", "/embed/"]
            .iter()
            .any(|p| route.starts_with(p))
    {
        return Err(Error::Collision);
    }
    Ok(route)
}

impl Index {
    pub fn insert(&mut self, key: String, route: String, active: bool) -> Result<()> {
        if !self.occupied.insert(route.clone()) {
            return Err(Error::Collision);
        }
        if active {
            self.targets.insert(route.clone());
            self.resources.push((key, route));
        }
        Ok(())
    }

    pub fn new(site: &Value) -> Result<Self> {
        design::validate(site)?;
        links::validate(site)?;
        path(string(&site["basePath"])?)?;
        let pages = rows(&site["pages"])?;
        let mut map = Pages::new();
        for row in pages {
            page_fields(site, row)?;
            check(map.insert(text(&row["id"])?, row).is_none())?;
        }
        check(
            pages.iter().filter(|p| p["kind"] == "home").count() == 1
                && map
                    .get(text(&site["homePageId"])?)
                    .is_some_and(|p| p["kind"] == "home"),
        )?;
        navigation(&map)?;
        let mut index = Self::default();
        for page in pages {
            let key = text(&page["id"])?;
            index.insert(
                format!("page:{key}"),
                page_route(page, &map)?,
                page["state"] == "ready",
            )?;
        }
        gallery::register(site, &mut index)?;
        Ok(index)
    }
}
