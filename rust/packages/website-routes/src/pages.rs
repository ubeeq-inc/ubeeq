use super::*;
use std::collections::HashMap;

type Pages<'a> = HashMap<&'a str, &'a Value>;
fn menu_parent(page: &Value, footer: bool) -> Option<&str> {
    let name = if footer {
        "footerNavigationParentId"
    } else {
        "navigationParentId"
    };
    page.get(name)
        .unwrap_or(&page["parentId"])
        .as_str()
        .filter(|s| !s.is_empty())
}
fn menus(pages: &Pages<'_>) -> Result<()> {
    for (key, footer) in [("navigation", false), ("footerNavigation", true)] {
        let included = |p: &&Value| truthy(&p[key]);
        for p in pages.values().filter(|p| included(p)) {
            let Some(parent) = menu_parent(p, footer)
                .and_then(|id| pages.get(id))
                .filter(|v| included(v))
            else {
                continue;
            };
            if parent["id"] == p["id"]
                || menu_parent(parent, footer)
                    .and_then(|id| pages.get(id))
                    .is_some_and(included)
            {
                return Err(issue(
                    "invalid_navigation",
                    "Navigation supports top-level items and one dropdown level.",
                ));
            }
        }
    }
    Ok(())
}
fn validate(site: &Value, page: &Value, pages: &Pages<'_>) -> Result<()> {
    if page["websiteId"] != site["id"]
        || page["workspaceId"] != site["workspaceId"]
        || !["id", "documentId"]
            .iter()
            .all(|field| page[*field].as_str().is_some_and(|s| !s.is_empty()))
        || !named(&page["title"])
        || !safe_integer(&page["revision"], 1)
        || !page["order"].is_number()
        || !matches!(
            page["kind"].as_str(),
            Some("home" | "page" | "portfolio" | "update")
        )
        || !matches!(page["state"].as_str(), Some("draft" | "ready" | "archived"))
    {
        return Err(issue(
            "invalid_page",
            "Pages and documents must belong to this website and workspace.",
        ));
    }
    if page.get("heading").is_some_and(|v| !v.is_string())
        || page.get("showHeading").is_some_and(|v| !v.is_boolean())
    {
        return Err(issue(
            "invalid_page",
            "Choose a text heading and whether it is shown.",
        ));
    }
    if truthy(&page["template"])
        && !matches!(
            page["template"].as_str(),
            Some("standard" | "cover" | "profile" | "portfolio" | "gallery")
        )
    {
        return Err(issue(
            "invalid_template",
            "Choose a supported page template.",
        ));
    }
    for position in [&page["coverPosition"], &page["backgroundPosition"]] {
        if truthy(position)
            && !["x", "y"].iter().all(|k| {
                position[*k]
                    .as_f64()
                    .is_some_and(|n| (0.0..=1.0).contains(&n))
            })
        {
            return Err(issue(
                "invalid_position",
                "Image positions must be between zero and one.",
            ));
        }
    }
    for key in ["coverAssetId", "backgroundAssetId"] {
        if truthy(&page[key]) && !identifier(&page[key]) {
            return Err(issue("invalid_media", "Choose an image from the library."));
        }
    }
    if page
        .get("footerNavigation")
        .is_some_and(|v| !v.is_boolean())
    {
        return Err(issue(
            "invalid_navigation",
            "Choose whether this page appears in the footer.",
        ));
    }
    for key in ["navigationOrder", "footerNavigationOrder"] {
        if page.get(key).is_some_and(|v| !safe_integer(v, 0)) {
            return Err(issue(
                "invalid_navigation",
                "Menu order must be a non-negative integer.",
            ));
        }
    }
    for key in ["navigationParentId", "footerNavigationParentId"] {
        if !page[key].is_null()
            && (!page[key].as_str().is_some_and(|s| pages.contains_key(s))
                || page[key] == page["id"])
        {
            return Err(issue(
                "invalid_navigation",
                "Choose another page in this website as the menu parent.",
            ));
        }
    }
    if truthy(&page["canonicalUrl"]) {
        addresses::external(&page["canonicalUrl"], false)?;
    }
    Ok(())
}

fn generated(path: &str) -> bool {
    ["/assets/", "/page/", "/embed/"]
        .iter()
        .any(|prefix| path.starts_with(prefix))
}
fn editorial(page: &Value, pages: &Pages<'_>) -> Result<String> {
    if page["kind"] == "home" {
        if truthy(&page["parentId"]) || truthy(&page["slug"]) || page["state"] != "ready" {
            return Err(issue(
                "invalid_home",
                "Home must be ready, without a parent or slug.",
            ));
        }
        return Ok("/".into());
    }
    let parent = if truthy(&page["parentId"]) {
        let row=page["parentId"].as_str().and_then(|id|pages.get(id)).ok_or_else(||issue("invalid_hierarchy","A sub-page requires a top-level editorial parent; cycles and third levels are forbidden."))?;
        if row["id"] == page["id"]
            || truthy(&row["parentId"])
            || matches!(row["kind"].as_str(), Some("home" | "update"))
            || row["state"] == "archived"
        {
            return Err(issue(
                "invalid_hierarchy",
                "A sub-page requires a top-level editorial parent; cycles and third levels are forbidden.",
            ));
        }
        Some(row)
    } else {
        None
    };
    let slug = page["slug"]
        .as_str()
        .filter(|s| !s.is_empty() && !s.contains('/'))
        .ok_or_else(|| {
            issue(
                "invalid_path",
                "Each editorial slug must be one path segment.",
            )
        })?;
    if page["kind"] == "update" {
        if parent.is_some() {
            return Err(issue(
                "invalid_hierarchy",
                "Update routes cannot have an editorial parent.",
            ));
        }
        return website_path(&format!("/updates/{slug}"));
    }
    let prefix = match parent {
        Some(row) => format!(
            "/{}",
            row["slug"].as_str().ok_or_else(|| issue(
                "invalid_path",
                "Each editorial slug must be one path segment."
            ))?
        ),
        None => String::new(),
    };
    let path = website_path(&format!("{prefix}/{slug}"))?;
    if path != "/galleries/"
        && (generated(&path) || path.starts_with("/galleries/") || path.starts_with("/updates/"))
    {
        return Err(issue(
            "reserved_route",
            "This route namespace is reserved for generated content.",
        ));
    }
    Ok(path)
}
fn reserved(path: &str) -> bool {
    let parts = path.trim_matches('/').split('/').collect::<Vec<_>>();
    generated(path)
        || match parts.as_slice() {
            ["galleries", "collections", _]
            | ["galleries", "collections", _, _]
            | ["updates", _] => false,
            ["galleries" | "updates", ..] => true,
            _ => false,
        }
}
pub(super) fn routes(site: &Value, check_redirects: bool) -> Result<IndexMap<String, String>> {
    let rows = site["pages"]
        .as_array()
        .ok_or_else(|| issue("invalid_home", "Exactly one Home page is required."))?;
    let mut pages = HashMap::new();
    for page in rows {
        let id = page["id"].as_str().ok_or_else(|| {
            issue(
                "invalid_page",
                "Pages and documents must belong to this website and workspace.",
            )
        })?;
        if pages.insert(id, page).is_some() {
            return Err(issue("invalid_home", "Exactly one Home page is required."));
        }
    }
    if rows.iter().filter(|p| p["kind"] == "home").count() != 1
        || !site["homePageId"]
            .as_str()
            .and_then(|id| pages.get(id))
            .is_some_and(|home| home["kind"] == "home")
    {
        return Err(issue("invalid_home", "Exactly one Home page is required."));
    }
    let selected = site["galleryPublicationIds"].as_array().ok_or_else(|| {
        issue(
            "duplicate_selection",
            "Gallery publication selections must be unique.",
        )
    })?;
    if selected.iter().collect::<HashSet<_>>().len() != selected.len() {
        return Err(issue(
            "duplicate_selection",
            "Gallery publication selections must be unique.",
        ));
    }
    menus(&pages)?;
    let mut occupied = HashSet::new();
    let mut targets = HashSet::new();
    let mut routes = IndexMap::new();
    for page in rows {
        validate(site, page, &pages)?;
        let path = editorial(page, &pages)?;
        if !occupied.insert(path.clone()) {
            return Err(issue(
                "route_collision",
                format!("Duplicate normalized route: {path}"),
            ));
        }
        if page["state"] == "ready" {
            targets.insert(path.clone());
        }
        routes.insert(
            page["id"]
                .as_str()
                .ok_or_else(|| {
                    issue(
                        "invalid_page",
                        "Pages and documents must belong to this website and workspace.",
                    )
                })?
                .to_owned(),
            path,
        );
    }
    for gallery in galleries::named_rows(site)? {
        let path = website_named_gallery_path(site, gallery)?;
        if !occupied.insert(path.clone()) {
            return Err(issue(
                "route_collision",
                "A named gallery conflicts with a page route.",
            ));
        }
        targets.insert(path);
    }
    if !check_redirects {
        return Ok(routes);
    }
    for redirect in site["redirects"].as_array().ok_or_else(|| {
        issue(
            "route_collision",
            "Redirect collides with a page or reserved namespace.",
        )
    })? {
        let path=website_path(redirect["from"].as_str().ok_or_else(||issue("invalid_path","Paths cannot contain encoding, whitespace, query strings, fragments, or backslashes."))?)?;
        if !occupied.insert(path.clone())
            || path == "/"
            || reserved(&path)
            || !matches!(redirect["status"].as_f64(), Some(301.0 | 308.0))
        {
            return Err(issue(
                "route_collision",
                "Redirect collides with a page or reserved namespace.",
            ));
        }
        if let Some(to) = redirect["to"].as_str().filter(|to| to.starts_with('/')) {
            let target = website_path(to)?;
            if !targets.contains(&target) || target == path {
                return Err(issue(
                    "invalid_redirect",
                    "Internal redirects must point directly to a ready page or collection gallery.",
                ));
            }
        } else {
            addresses::external(&redirect["to"], false)?;
        }
    }
    Ok(routes)
}
