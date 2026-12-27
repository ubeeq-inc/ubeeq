//! Read-only admission of a stored Vimeo player. No HTTP or token access.
//! The caller supplies current records from one authorized tenant and cell,
//! selected by the host's live publication for this exact work and asset.
use reqwest::Url;
use serde_json::Value;

/// Trusted selection. The origin is the configured site, never a form field.
pub struct Selection<'a> {
    pub publication_id: &'a str,
    pub work_id: &'a str,
    pub asset_id: &'a str,
    pub site_origin: &'a str,
}

/// Only expose this URL to a viewer who passed the host's audience checks.
/// A player can contain an unlisted access parameter. Do not log it.
pub struct Player(Url);

impl Player {
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

fn id(value: &str) -> bool {
    !value.is_empty() && value.trim() == value && !value.chars().any(char::is_control)
}

fn site(origin: &str) -> Option<String> {
    let url = Url::parse(origin).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    Some(url.host_str()?.to_ascii_lowercase())
}

/// Check publication, embed policy, connection and origin together. A
/// missing, inconsistent or disabled record makes playback unavailable.
/// The result does not confer authority to publish or to access the source.
pub fn player(
    selection: Selection<'_>,
    publication: &Value,
    policy: &Value,
    connection: &Value,
) -> Option<Player> {
    let owner = publication["ownerId"].as_str()?;
    let linked = publication["connectionId"].as_str()?;
    let video = publication["remoteVideoId"].as_str()?;
    if ![
        owner,
        linked,
        selection.publication_id,
        selection.work_id,
        selection.asset_id,
    ]
    .into_iter()
    .all(id)
        || publication["id"] != selection.publication_id
        || publication["workId"] != selection.work_id
        || publication["sourceAssetId"] != selection.asset_id
        || publication["state"] != "PUBLISHED"
        || !matches!(
            publication["privacy"].as_str(),
            Some("anybody" | "unlisted")
        )
        || !video.bytes().all(|c| c.is_ascii_digit())
        || video.is_empty()
        || policy["publicationId"] != selection.publication_id
        || policy["enabled"] != true
        || policy["state"] != "READY"
        || policy["ownerId"] != owner
        || connection["id"] != linked
        || connection["state"] != "CONNECTED"
        || connection["ownerId"] != owner
        || !connection["capabilities"]
            .as_array()?
            .iter()
            .any(|v| v == "embed_reference")
    {
        return None;
    }
    let host = site(selection.site_origin)?;
    let domains = policy["allowedDomains"].as_array()?;
    if !domains.is_empty() && !domains.iter().any(|d| d == &host) {
        return None;
    }
    let raw = policy["playerUrl"].as_str()?;
    if !id(raw) || raw.contains('\\') {
        return None;
    }
    let url = Url::parse(raw).ok()?;
    if url.scheme() != "https"
        || url.host_str() != Some("player.vimeo.com")
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != format!("/video/{video}")
    {
        return None;
    }
    Some(Player(url))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn selected() -> Selection<'static> {
        Selection {
            publication_id: "pub",
            work_id: "w",
            asset_id: "a",
            site_origin: "https://STUDIO.example.test:443",
        }
    }
    fn records() -> [Value; 3] {
        [
            json!({"id":"pub","workId":"w","sourceAssetId":"a","state":"PUBLISHED","privacy":"unlisted","ownerId":"creator","remoteVideoId":"123","connectionId":"connection"}),
            json!({"publicationId":"pub","state":"READY","ownerId":"creator","enabled":true,"allowedDomains":["other.example.test","studio.example.test"],"playerUrl":"https://player.vimeo.com/video/123?h=fixture"}),
            json!({"id":"connection","ownerId":"creator","state":"CONNECTED","capabilities":["upload","embed_reference"]}),
        ]
    }
    #[test]
    fn exact_identity_and_unlisted_parameter_survive() {
        let [mut item, mut policy, link] = records();
        let result = player(selected(), &item, &policy, &link).unwrap();
        assert_eq!(
            result.as_str(),
            "https://player.vimeo.com/video/123?h=fixture"
        );
        item["privacy"] = json!("anybody");
        policy["allowedDomains"] = json!([]);
        policy["playerUrl"] = json!("https://player.vimeo.com:443/video/123");
        assert_eq!(
            player(selected(), &item, &policy, &link).unwrap().as_str(),
            "https://player.vimeo.com/video/123"
        );
    }
    #[test]
    fn missing_or_stale_evidence_never_enables_a_player() {
        for (index, field, other) in [
            (0, "id", json!("stale")),
            (0, "workId", json!("other")),
            (0, "sourceAssetId", json!("replaced")),
            (0, "ownerId", json!("other")),
            (0, "connectionId", json!("retired")),
            (0, "state", json!("UPLOADING")),
            (0, "privacy", json!("private")),
            (0, "remoteVideoId", json!("124")),
            (1, "publicationId", json!("other")),
            (1, "ownerId", json!("other")),
            (1, "enabled", json!(false)),
            (1, "state", json!("DEGRADED")),
            (1, "allowedDomains", json!(["example.test"])),
            (2, "id", json!("retired")),
            (2, "ownerId", json!("other")),
            (2, "state", json!("DISCONNECTED")),
            (2, "capabilities", json!(["upload"])),
        ] {
            for value in [Value::Null, other] {
                let mut rows = records();
                rows[index][field] = value;
                assert!(
                    player(selected(), &rows[0], &rows[1], &rows[2]).is_none(),
                    "{index} {field}"
                );
            }
        }
    }
    #[test]
    fn reject_foreign_origins_and_mismatched_player_paths() {
        let [item, mut policy, link] = records();
        for site_origin in [
            "https://example.test",
            "https://a.studio.example.test",
            "file:///tmp/test",
            "invalid",
        ] {
            assert!(
                player(
                    Selection {
                        site_origin,
                        ..selected()
                    },
                    &item,
                    &policy,
                    &link
                )
                .is_none()
            );
        }
        for url in [
            "https://player.vimeo.com.example.test/video/123",
            "https://player.vimeo.com/video/123/",
            "https://player.vimeo.com:8000/video/123",
            "http://player.vimeo.com/video/123",
            "https://user@player.vimeo.com/video/123",
            "https://player.vimeo.com/video/124",
            "https://player.vimeo.com/video/123\n",
        ] {
            policy["playerUrl"] = json!(url);
            assert!(player(selected(), &item, &policy, &link).is_none());
        }
    }
}
