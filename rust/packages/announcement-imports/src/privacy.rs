//! Verify the normalized reference fields and inert source data. None
//! of these values may be used to choose a provider endpoint.
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use std::{collections::HashSet, fmt};
use url::Url;

fn permitted(name: &str, host: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let key = lower.trim_start_matches("amp;");
    if name.encode_utf16().count() > 200
        || key.starts_with("oauth")
        || key.starts_with("x-amz-")
        || key.starts_with("x-goog-")
        || (matches!(key, "ex" | "is" | "hm")
            && (host.ends_with("discordapp.net") || host.ends_with("discordapp.com")))
    {
        return false;
    }
    !matches!(
        key.replace(['_', '-'], "").as_str(),
        "accesstoken"
            | "refreshtoken"
            | "token"
            | "authorization"
            | "auth"
            | "password"
            | "passwd"
            | "secret"
            | "clientsecret"
            | "apikey"
            | "key"
            | "signature"
            | "sig"
            | "policy"
            | "keypairid"
            | "session"
            | "sessionid"
            | "jwt"
            | "credential"
            | "code"
    )
}

pub(crate) fn reference(value: &str) -> bool {
    allowed(value, 0, false)
}
pub(crate) fn media(value: &str) -> bool {
    value.starts_with("https://") && allowed(value, 0, true)
}
fn allowed(value: &str, depth: usize, bare: bool) -> bool {
    if depth > 4 || value.len() > 16384 || value.chars().any(char::is_control) {
        return false;
    }
    let Ok(url) = Url::parse(value) else {
        return false;
    };
    if url.as_str() != value || url.password().is_some() || !url.username().is_empty() {
        return false;
    }
    match url.scheme() {
        "http" | "https" if url.has_host() => (),
        "mailto"
            if url.path().contains('@')
                && !value.to_ascii_lowercase().contains("%0d")
                && !value.to_ascii_lowercase().contains("%0a") => {}
        "tel"
            if !url.path().is_empty()
                && url.path() != "+"
                && url
                    .path()
                    .strip_prefix('+')
                    .unwrap_or(url.path())
                    .bytes()
                    .all(|v| v.is_ascii_digit() || b"(). -".contains(&v)) => {}
        _ => return false,
    }
    if bare {
        return url.fragment().is_none() && url.query().is_none();
    }
    let host = url.host_str().unwrap_or_default();
    if let Some(hash) = url.fragment() {
        let decoded =
            url::form_urlencoded::parse(format!("v={}", hash.replace('&', "%26")).as_bytes())
                .next()
                .map(|(_, v)| v.to_ascii_lowercase())
                .unwrap_or_default();
        if [
            "token",
            "secret",
            "authorization",
            "password",
            "signature",
            "session",
        ]
        .iter()
        .any(|key| decoded.contains(&format!("{key}=")))
        {
            return false;
        }
    }
    url.query_pairs().all(|(k, v)| {
        permitted(&k, host)
            && v.encode_utf16().count() <= 8192
            && (!(v.to_ascii_lowercase().starts_with("http://")
                || v.to_ascii_lowercase().starts_with("https://"))
                || allowed(&v, depth + 1, false))
    })
}

// Read every occurrence of every key. A duplicate must never hide an
// earlier sensitive value inside a string preserved byte-for-byte.
pub(crate) fn source_data(raw: &str) -> bool {
    if raw.len() > 1_048_576 {
        return false;
    }
    let mut de = serde_json::Deserializer::from_str(raw);
    let mut remaining = 20_000;
    let root = Checked {
        remaining: &mut remaining,
        depth: 0,
        media: false,
    };
    root.deserialize(&mut de).is_ok() && de.end().is_ok()
}
struct Checked<'a> {
    remaining: &'a mut usize,
    depth: usize,
    media: bool,
}
impl Checked<'_> {
    fn next(&mut self, media: bool) -> Checked<'_> {
        Checked {
            remaining: self.remaining,
            depth: self.depth + 1,
            media: media || self.media,
        }
    }
}
fn invalid<E: de::Error>() -> E {
    E::custom("Invalid retained data")
}
impl<'de> DeserializeSeed<'de> for Checked<'_> {
    type Value = ();
    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        if self.depth > 16 || *self.remaining == 0 {
            return Err(invalid());
        }
        *self.remaining -= 1;
        deserializer.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for Checked<'_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("bounded, normalized source data")
    }
    fn visit_unit<E>(self) -> Result<(), E> {
        Ok(())
    }
    fn visit_bool<E>(self, _: bool) -> Result<(), E> {
        Ok(())
    }
    fn visit_i64<E>(self, _: i64) -> Result<(), E> {
        Ok(())
    }
    fn visit_u64<E>(self, _: u64) -> Result<(), E> {
        Ok(())
    }
    fn visit_f64<E: de::Error>(self, v: f64) -> Result<(), E> {
        if v.is_finite() {
            Ok(())
        } else {
            Err(invalid())
        }
    }
    fn visit_str<E: de::Error>(self, v: &str) -> Result<(), E> {
        if v.encode_utf16().count() > 100_000 {
            return Err(invalid());
        }
        for part in v.split(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'')) {
            let lower = part.to_ascii_lowercase();
            if let Some(i) = lower
                .find("https://")
                .into_iter()
                .chain(lower.find("http://"))
                .min()
            {
                let link = part[i..].trim_end_matches(['.', ',', ';', '!', '?', ')']);
                if !allowed(link, 0, self.media) {
                    return Err(invalid());
                }
            }
        }
        Ok(())
    }
    fn visit_seq<S: SeqAccess<'de>>(mut self, mut seq: S) -> Result<(), S::Error> {
        let mut n = 0;
        while seq.next_element_seed(self.next(false))?.is_some() {
            n += 1;
            if n > 1000 {
                return Err(invalid());
            }
        }
        Ok(())
    }
    fn visit_map<M: MapAccess<'de>>(mut self, mut map: M) -> Result<(), M::Error> {
        let mut seen = HashSet::new();
        while let Some(k) = map.next_key::<String>()? {
            if matches!(k.as_str(), "prototype" | "constructor" | "__proto__") || !permitted(&k, "")
            {
                return Err(invalid());
            }
            let media = matches!(
                k.as_str(),
                "media"
                    | "attachments"
                    | "poster"
                    | "thumbnail"
                    | "image"
                    | "video"
                    | "audio"
                    | "proxy_url"
            );
            if !seen.insert(k) {
                return Err(invalid());
            }
            map.next_value_seed(self.next(media))?;
        }
        Ok(())
    }
}
