use super::*;
use regex::Regex;
use std::sync::LazyLock;

static LOCALE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-zA-Z]{2,3}(?:-[a-zA-Z0-9]{2,8})*$").unwrap());

fn canvases(theme: &str) -> Result<[&'static str; 2]> {
    // The comparison suite walks the exported design catalogue.
    Ok(match theme {
        "neutral" => ["#fafaf9", "#181e1a"],
        "peril-poise" => ["#f7f1e7", "#151517"],
        "ink" => ["#ffffff", "#17191f"],
        "ocean" => ["#f2f8fc", "#102531"],
        "modernist" => ["#f3f2ef", "#1b1918"],
        "minimal" => ["#ffffff", "#161616"],
        "editorial" => ["#f9f5ed", "#24211e"],
        "poster" => ["#fff9ec", "#182036"],
        "broadsheet" => ["#f3f2f2", "#1b2024"],
        "cinema" => ["#f2f2f3", "#171b20"],
        "literary" => ["#f8f4eb", "#24221d"],
        "organic" => ["#f5ead8", "#25211b"],
        "nocturne" => ["#f5f5fa", "#11121c"],
        "plum" => ["#fcf6fb", "#241927"],
        _ => return Err(Invalid),
    })
}

fn luminance(color: &str) -> Result<f64> {
    let hex = color.strip_prefix('#').ok_or(Invalid)?;
    check(hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()))?;
    let mut result = 0.0;
    for (n, weight) in [0.2126, 0.7152, 0.0722].into_iter().enumerate() {
        let channel =
            f64::from(u8::from_str_radix(&hex[n * 2..n * 2 + 2], 16).map_err(|_| Invalid)?) / 255.0;
        let linear = if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        };
        result += weight * linear;
    }
    Ok(result)
}

fn theme(v: &Value) -> Result<()> {
    let canvases = canvases(text(&v["id"])?)?;
    check(v["version"] == "1")?;
    let settings = &v["settings"];
    for (key, value) in settings.as_object().ok_or(Invalid)? {
        match key.as_str() {
            "colorMode" => one_of(value, &["light", "dark", "system"])?,
            "width" => one_of(value, &["reading", "wide"])?,
            "font" => one_of(value, &["system", "serif"])?,
            "headerLayout" => one_of(value, &["split", "centered", "stacked"])?,
            "footerLayout" => one_of(value, &["split", "centered", "minimal"])?,
            "showWordmark" | "showCopyright" => check(value.is_boolean())?,
            "footer" | "logoAssetId" | "faviconAssetId" => check(value.is_string())?,
            "membershipUrl" | "memberAccountUrl" | "mailingListUrl" | "bookingUrl"
            | "clientGalleryUrl" | "trailerUrl" | "podcastFeedUrl" | "sponsorshipUrl"
            | "inquiryUrl" | "ticketsUrl" | "courseUrl" | "storeUrl" | "audioUrl"
            | "releaseUrl" | "merchandiseUrl" => {
                links::external(value, false)?;
            }
            "accentColor" => {
                let color = luminance(string(value)?)?;
                let selected = match settings["colorMode"].as_str() {
                    Some("dark") => &canvases[1..],
                    Some("system") => &canvases[..],
                    _ => &canvases[..1],
                };
                for hex in selected {
                    let bg = luminance(hex)?;
                    check((color.max(bg) + 0.05) / (color.min(bg) + 0.05) >= 4.5)?;
                }
            }
            _ => return Err(Invalid),
        }
    }
    Ok(())
}

pub(super) fn validate(site: &Value) -> Result<()> {
    text(&site["id"])?;
    text(&site["workspaceId"])?;
    text(&site["creatorIdentityId"])?;
    revision(site)?;
    text(&site["title"])?;
    check(LOCALE.is_match(string(&site["locale"])?))?;
    if let Some(intent) = site.get("intent") {
        one_of(
            intent,
            &[
                "portfolio",
                "photography",
                "film",
                "literature",
                "music",
                "podcast",
                "commissions",
                "collective",
                "events",
                "education",
                "archive",
                "shop",
            ],
        )?;
    }
    let mut contributors = BTreeSet::new();
    for person in list(site, "contributingCreatorIds")? {
        check(
            person != &site["creatorIdentityId"]
                && contributors.insert(id(person)?)
                && contributors.len() <= 50,
        )?;
    }
    let mut editors = BTreeSet::new();
    for person in list(site, "editingCreatorIds")? {
        let user = id(person)?;
        check(contributors.contains(user) && editors.insert(user))?;
    }
    one_of(&site["mediaMode"], &["bundled", "linked"])?;
    theme(&site["theme"])
}
