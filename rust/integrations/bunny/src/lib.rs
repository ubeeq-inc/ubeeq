//! Format public, unsigned links from previously authorized records.
//!
//! Callers check the resource owner, connection state, visibility and signing
//! policy before requesting a link. These helpers never fetch or sign content.
use std::fmt::{self, Display, Write};

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Invalid {
    Library,
    Video,
    Hostname,
    StoragePath,
}
impl Display for Invalid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Library => "Invalid Bunny library ID.",
            Self::Video => "Invalid Bunny video ID.",
            Self::Hostname => "Use your Bunny pull zone’s b-cdn.net hostname.",
            Self::StoragePath => "Invalid Bunny Storage path.",
        })
    }
}
impl std::error::Error for Invalid {}

/// A stream player link or an embed with both autoplay and preload disabled.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Player {
    Play,
    Embed,
}

pub fn stream_url(library: &str, video: &str, player: Player) -> Result<String, Invalid> {
    if !(1..=12).contains(&library.len())
        || library.starts_with('0')
        || !library.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(Invalid::Library);
    }
    if video.len() != 36
        || !video.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
    {
        return Err(Invalid::Video);
    }
    let (segment, query) = match player {
        Player::Play => ("play", ""),
        Player::Embed => ("embed", "?autoplay=false&preload=false"),
    };
    Ok(format!(
        "https://player.mediadelivery.net/{segment}/{library}/{video}{query}"
    ))
}

/// Use the same UTF-16 length limit and segment escaping as the JavaScript
/// integration. A directory may be the root. A file must have a name.
pub fn storage_path(raw: &str, directory: bool) -> Result<String, Invalid> {
    if raw.encode_utf16().take(1025).count() > 1024
        || raw.starts_with('/')
        || raw
            .bytes()
            .any(|b| b.is_ascii_control() || matches!(b, b'\\' | b'%' | b'?' | b'#'))
    {
        return Err(Invalid::StoragePath);
    }
    let path = raw.strip_suffix('/').unwrap_or(raw);
    if path.is_empty() && directory {
        return Ok(String::new());
    }
    if path.split('/').any(|part| matches!(part, "" | "." | "..")) {
        return Err(Invalid::StoragePath);
    }
    let mut result = String::with_capacity(path.len());
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.!~*'()".contains(&b) {
            result.push(char::from(b));
        } else {
            write!(result, "%{b:02X}").expect("writing to a String");
        }
    }
    if directory {
        result.push('/');
    }
    Ok(result)
}

pub fn cdn_url(hostname: &str, path: &str) -> Result<String, Invalid> {
    let zone = hostname
        .strip_suffix(".b-cdn.net")
        .ok_or(Invalid::Hostname)?;
    if zone.is_empty()
        || zone.starts_with('-')
        || !zone
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(Invalid::Hostname);
    }
    Ok(format!("https://{hostname}/{}", storage_path(path, false)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    const VIDEO: &str = "01234567-89ab-cdef-0123-456789ABcdef";

    #[test]
    fn player_keeps_the_id_and_never_adds_a_token() {
        assert_eq!(
            stream_url("123", VIDEO, Player::Play).unwrap(),
            format!("https://player.mediadelivery.net/play/123/{VIDEO}")
        );
        assert_eq!(
            stream_url("123", VIDEO, Player::Embed).unwrap(),
            format!(
                "https://player.mediadelivery.net/embed/123/{VIDEO}?autoplay=false&preload=false"
            )
        );
    }
    #[test]
    fn invalid_ids_are_redacted() {
        for library in ["", "0", "012", "+1", "7\n", "1234567890123", "１２"] {
            assert_eq!(
                stream_url(library, VIDEO, Player::Play),
                Err(Invalid::Library)
            );
        }
        for video in [
            "",
            "bad-id",
            "01234567-89ab-cdef-0123-456789ABcde?",
            "01234567-89ab-cdef:0123-456789ABcdef",
        ] {
            assert_eq!(stream_url("1", video, Player::Play), Err(Invalid::Video));
        }
    }
    #[test]
    fn paths_match_uri_component_encoding() {
        assert_eq!(
            cdn_url("media-1.b-cdn.net", "Album A/Étoile !~*'()+.mp4/").unwrap(),
            "https://media-1.b-cdn.net/Album%20A/%C3%89toile%20!~*'()%2B.mp4"
        );
        assert_eq!(
            storage_path("álbum/😀", true).unwrap(),
            "%C3%A1lbum/%F0%9F%98%80/"
        );
        assert_eq!(storage_path("", true).unwrap(), "");
        assert!(storage_path(&"😀".repeat(512), false).is_ok());
        assert_eq!(
            storage_path(&"😀".repeat(513), false),
            Err(Invalid::StoragePath)
        );
    }
    #[test]
    fn paths_cannot_change_the_origin_or_inject_query_parameters() {
        for host in [
            "-a.b-cdn.net",
            "A.b-cdn.net",
            "a.b-cdn.net.example",
            "a.b-cdn.net:80",
            "user@a.b-cdn.net",
            "x.y.b-cdn.net",
            ".b-cdn.net",
        ] {
            assert_eq!(cdn_url(host, "ok"), Err(Invalid::Hostname));
        }
        for path in [
            "", ".", "a/../b", "../b", "/x", "a//b", "a//", "a/./b", "a\\b", "a%2fb", "a?x", "a#x",
            "a\u{7f}", "a\u{0}",
        ] {
            assert_eq!(cdn_url("a.b-cdn.net", path), Err(Invalid::StoragePath));
        }
    }
}
