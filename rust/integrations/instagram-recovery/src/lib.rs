use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, future::Future};
fn js_whitespace(c: char) -> bool {
    matches!(c,'\u{0009}'..='\u{000d}'|'\u{0020}'|'\u{00a0}'|'\u{1680}'|'\u{2000}'..='\u{200a}'|'\u{2028}'|'\u{2029}'|'\u{202f}'|'\u{205f}'|'\u{3000}'|'\u{feff}')
}
fn id(v: &Value) -> bool {
    v.as_str().is_some_and(|s| {
        !s.is_empty() && s.encode_utf16().count() <= 512 && s.trim_matches(js_whitespace) == s
    })
}
fn media_id(v: &Value) -> bool {
    v.as_str()
        .is_some_and(|s| !s.is_empty() && s.len() <= 100 && s.bytes().all(|b| b.is_ascii_digit()))
}
fn revision(v: &Value) -> bool {
    v.as_f64().is_some_and(|n| {
        n.is_finite() && (0.0..=9_007_199_254_740_991.0).contains(&n) && n.fract() == 0.0
    })
}
/// Host binds authenticated scope, owned account credentials and current safety.
/// Commit must atomically enforce revision/lease, unique remote adoption,
/// idempotency and audit evidence. The verifier performs no provider writes.
pub trait InstagramRecoveryPort {
    fn authorize(&mut self, command: Value) -> impl Future<Output = Result<(), String>> + Send;
    fn list_owned_media(
        &mut self,
        command: Value,
        cursor: Option<String>,
    ) -> impl Future<Output = Result<Value, String>> + Send;
    fn get_media(&mut self, command: Value) -> impl Future<Output = Result<Value, String>> + Send;
    fn commit(
        &mut self,
        command: Value,
        media: Value,
    ) -> impl Future<Output = Result<(), String>> + Send;
}
pub async fn recover_instagram_publication<P: InstagramRecoveryPort + Send>(
    port: &mut P,
    command: Value,
) -> Result<Value, String> {
    let publication = &command["publication"];
    let valid = [
        &command["scope"]["tenantId"],
        &command["scope"]["creatorId"],
        &command["scope"]["cellId"],
        &command["actorId"],
        &command["operationId"],
        &publication["id"],
        &publication["workId"],
        &publication["accountId"],
    ]
    .into_iter()
    .all(id)
        && command["confirmed"] == true
        && media_id(&command["remoteMediaId"])
        && revision(&publication["revision"])
        && matches!(
            publication["placement"].as_str(),
            Some("IMAGE" | "CAROUSEL" | "REEL" | "STORY")
        )
        && matches!(
            publication["status"].as_str(),
            Some("unknown" | "publishing" | "live")
        )
        && publication["captionSha256"].as_str().is_some_and(|s| {
            s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        });
    if !valid {
        return Err("Invalid scoped recovery command.".into());
    }
    port.authorize(command.clone()).await?;
    if publication["status"] == "live" {
        if publication["remoteId"] != command["remoteMediaId"] {
            return Err("REMOTE_ID_CONFLICT".into());
        }
        return Ok(json!({"remoteId":publication["remoteId"],"idempotent":true}));
    }
    if publication["publishingConfirmed"] != true {
        return Err("RECOVERY_NOT_REQUIRED".into());
    }
    let mut cursor = None;
    let mut seen = HashSet::new();
    let mut owned = false;
    for _ in 0..10 {
        let result = port
            .list_owned_media(command.clone(), cursor.clone())
            .await?;
        let Some(ids) = result["ids"]
            .as_array()
            .filter(|ids| ids.len() <= 50 && ids.iter().all(media_id))
        else {
            return Err("REMOTE_OWNERSHIP_UNVERIFIED".into());
        };
        if ids.contains(&command["remoteMediaId"]) {
            owned = true;
            break;
        }
        match &result["nextCursor"] {
            Value::Null | Value::Bool(false) => break,
            Value::String(s) if s.is_empty() => break,
            Value::Number(n) if n.as_f64() == Some(0.0) => break,
            _ => {}
        }
        if !id(&result["nextCursor"])
            || !seen.insert(result["nextCursor"].as_str().unwrap().to_owned())
        {
            return Err("REMOTE_OWNERSHIP_UNVERIFIED".into());
        }
        cursor = result["nextCursor"].as_str().map(str::to_owned);
    }
    if !owned {
        return Err("REMOTE_OWNERSHIP_UNVERIFIED".into());
    }
    let media = port.get_media(command.clone()).await?;
    let shape = match publication["placement"].as_str() {
        Some("CAROUSEL") => media["mediaType"] == "CAROUSEL_ALBUM",
        Some("IMAGE") => media["mediaType"] == "IMAGE",
        Some("REEL") => media["mediaType"] == "VIDEO" && media["placement"] == "REELS",
        _ => media["placement"] == "STORY",
    };
    let caption = match &media["caption"] {
        Value::Null => Some(""),
        Value::String(s) => Some(s.as_str()),
        _ => None,
    };
    if media["id"] != command["remoteMediaId"] || !shape || caption.is_none() {
        return Err("REMOTE_INTENT_MISMATCH".into());
    }
    let digest: String = Sha256::digest(caption.unwrap().as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if publication["captionSha256"] != digest {
        return Err("REMOTE_INTENT_MISMATCH".into());
    }
    port.authorize(command.clone()).await?;
    port.commit(command.clone(), media.clone()).await?;
    Ok(json!({"remoteId":media["id"],"idempotent":false}))
}
