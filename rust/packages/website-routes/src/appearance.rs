use super::*;

// Palette backgrounds only. The differential suite checks every theme
// exported by the core design catalogue in light, dark and system mode.
fn canvases(theme: &str) -> Option<(&'static str, &'static str)> {
    Some(match theme {
        "neutral" => ("#fafaf9", "#181e1a"),
        "peril-poise" => ("#f7f1e7", "#151517"),
        "ink" => ("#ffffff", "#17191f"),
        "ocean" => ("#f2f8fc", "#102531"),
        "modernist" => ("#f3f2ef", "#1b1918"),
        "minimal" => ("#ffffff", "#161616"),
        "editorial" => ("#f9f5ed", "#24211e"),
        "poster" => ("#fff9ec", "#182036"),
        "broadsheet" => ("#f3f2f2", "#1b2024"),
        "cinema" => ("#f2f2f3", "#171b20"),
        "literary" => ("#f8f4eb", "#24221d"),
        "organic" => ("#f5ead8", "#25211b"),
        "nocturne" => ("#f5f5fa", "#11121c"),
        "plum" => ("#fcf6fb", "#241927"),
        _ => return None,
    })
}
fn luminance(hex: &str) -> Result<f64> {
    if hex.len() != 7 || !hex.starts_with('#') || !hex[1..].bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(issue(
            "invalid_theme",
            "Accent color must be a six-digit hexadecimal value.",
        ));
    }
    let mut total = 0.0;
    for (start, factor) in [(1, 0.2126), (3, 0.7152), (5, 0.0722)] {
        let c = f64::from(u8::from_str_radix(&hex[start..start + 2], 16).map_err(|_| {
            issue(
                "invalid_theme",
                "Accent color must be a six-digit hexadecimal value.",
            )
        })?) / 255.0;
        total += factor
            * if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            };
    }
    Ok(total)
}
const LINKS: [&str; 15] = [
    "membershipUrl",
    "memberAccountUrl",
    "mailingListUrl",
    "bookingUrl",
    "clientGalleryUrl",
    "trailerUrl",
    "podcastFeedUrl",
    "sponsorshipUrl",
    "inquiryUrl",
    "ticketsUrl",
    "courseUrl",
    "storeUrl",
    "audioUrl",
    "releaseUrl",
    "merchandiseUrl",
];
fn one_of(v: &Value, choices: &[&str]) -> bool {
    !truthy(v) || v.as_str().is_some_and(|v| choices.contains(&v))
}
fn theme(theme: &Value) -> Result<()> {
    let (light, dark) = theme["id"]
        .as_str()
        .and_then(canvases)
        .ok_or_else(|| issue("unsupported_theme", "Unsupported theme or settings."))?;
    let options = &theme["settings"];
    let mut keys = options
        .as_object()
        .ok_or_else(|| issue("unsupported_theme", "Unsupported theme or settings."))?
        .keys();
    if theme["version"] != "1"
        || keys.any(|k| {
            !LINKS.contains(&k.as_str())
                && !matches!(
                    k.as_str(),
                    "colorMode"
                        | "width"
                        | "footer"
                        | "logoAssetId"
                        | "faviconAssetId"
                        | "font"
                        | "accentColor"
                        | "headerLayout"
                        | "footerLayout"
                        | "showWordmark"
                        | "showCopyright"
                )
        })
        || !one_of(&options["colorMode"], &["light", "dark", "system"])
        || !one_of(&options["width"], &["reading", "wide"])
        || !one_of(&options["font"], &["system", "serif"])
    {
        return Err(issue("unsupported_theme", "Unsupported theme or settings."));
    }
    for key in LINKS {
        if let Some(v) = options.get(key) {
            addresses::external(v, false)?;
        }
    }
    if options
        .get("showCopyright")
        .is_some_and(|v| !v.is_boolean())
    {
        return Err(issue(
            "invalid_theme",
            "Choose whether to show the copyright notice.",
        ));
    }
    if !one_of(&options["headerLayout"], &["split", "centered", "stacked"])
        || !one_of(&options["footerLayout"], &["split", "centered", "minimal"])
        || options.get("showWordmark").is_some_and(|v| !v.is_boolean())
    {
        return Err(issue(
            "invalid_theme",
            "Choose a supported header and footer layout.",
        ));
    }
    if truthy(&options["accentColor"]) {
        let accent = luminance(options["accentColor"].as_str().ok_or_else(|| {
            issue(
                "invalid_theme",
                "Accent color must be a six-digit hexadecimal value.",
            )
        })?)?;
        let mode = options["colorMode"].as_str();
        for canvas in [light, dark] {
            if (canvas == light && mode == Some("dark"))
                || (canvas == dark && !matches!(mode, Some("dark" | "system")))
            {
                continue;
            }
            let background = luminance(canvas)?;
            if (accent.max(background) + 0.05) / (accent.min(background) + 0.05) < 4.5 {
                return Err(issue(
                    "theme_contrast",
                    "Accent color needs at least 4.5:1 contrast against the selected canvas. Choose another color or color mode.",
                ));
            }
        }
    }
    Ok(())
}
pub(super) fn validate(site: &Value) -> Result<()> {
    if site.get("intent").is_some_and(|v| {
        !matches!(
            v.as_str(),
            Some(
                "portfolio"
                    | "photography"
                    | "film"
                    | "literature"
                    | "music"
                    | "podcast"
                    | "commissions"
                    | "collective"
                    | "events"
                    | "education"
                    | "archive"
                    | "shop"
            )
        )
    }) {
        return Err(issue(
            "invalid_intent",
            "Choose a supported website purpose.",
        ));
    }
    theme(&site["theme"])?;
    for name in ["navigationLinks", "footerLinks"] {
        for item in optional_list(site, name, || {
            issue(
                "invalid_navigation",
                "External navigation links require a label.",
            )
        })? {
            if !named(&item["label"]) {
                return Err(issue(
                    "invalid_navigation",
                    "External navigation links require a label.",
                ));
            }
            addresses::external(&item["url"], true)?;
        }
    }
    if !matches!(site["mediaMode"].as_str(), Some("bundled" | "linked")) {
        return Err(issue(
            "invalid_media_mode",
            "Choose bundled or linked public media.",
        ));
    }
    Ok(())
}
