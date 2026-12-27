use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    Youtube,
    Vimeo,
    Bunny,
}

impl Provider {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Youtube => "youtube",
            Self::Vimeo => "vimeo",
            Self::Bunny => "bunny",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoError {
    InvalidUrl,
    Insecure,
    Unsupported,
    Expiring,
}

/// Canonical link and player URL. A private link can carry a viewing hash.
/// Do not log either URL, or grant access based on parsing alone.
#[derive(Clone, PartialEq, Eq)]
pub struct Video {
    pub provider: Provider,
    pub url: String,
    pub embed_url: String,
}

impl std::fmt::Debug for Video {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Video")
            .field("provider", &self.provider)
            .finish_non_exhaustive()
    }
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}
fn hex(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_hexdigit())
}
fn guid(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}
fn param(url: &Url, key: &str) -> Option<String> {
    url.query_pairs()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
        .filter(|v| !v.is_empty())
}

impl Video {
    /// Parse a permanent link. Only provider-defined identifiers and a valid
    /// Vimeo viewing hash can flow into output. No client-supplied player HTML.
    pub fn parse(value: &str) -> Result<Self, VideoError> {
        use VideoError::*;
        if value.encode_utf16().take(2001).count() > 2000 {
            return Err(Insecure);
        }
        let url = Url::parse(value.trim()).map_err(|_| InvalidUrl)?;
        if url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.port().is_some()
        {
            return Err(Insecure);
        }
        let path = url.path().strip_prefix('/').ok_or(Unsupported)?;
        let parts = path
            .strip_suffix('/')
            .unwrap_or(path)
            .split('/')
            .collect::<Vec<_>>();
        match url.host_str().ok_or(Unsupported)? {
            host @ ("youtu.be"
            | "youtube.com"
            | "www.youtube.com"
            | "m.youtube.com"
            | "www.youtube-nocookie.com") => {
                let query = param(&url, "v");
                let id = match parts.as_slice() {
                    [id, ..] if host == "youtu.be" => *id,
                    _ if query.is_some() => query.as_deref().ok_or(Unsupported)?,
                    ["embed" | "shorts" | "live", id, ..] => *id,
                    _ => return Err(Unsupported),
                };
                if id.len() != 11
                    || !id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                {
                    return Err(Unsupported);
                }
                Ok(Self {
                    provider: Provider::Youtube,
                    url: format!("https://www.youtube.com/watch?v={id}"),
                    embed_url: format!("https://www.youtube-nocookie.com/embed/{id}"),
                })
            }
            "vimeo.com" | "www.vimeo.com" | "player.vimeo.com" => {
                let rest = match parts.as_slice() {
                    [word, rest @ ..] if word.eq_ignore_ascii_case("video") => rest,
                    rest => rest,
                };
                let (id, hash) = match rest {
                    [id] if digits(id) => (id, None),
                    [id, hash] if digits(id) && hex(hash) => (id, Some(*hash)),
                    _ => return Err(Unsupported),
                };
                let mut link = Self {
                    provider: Provider::Vimeo,
                    url: format!("https://vimeo.com/{id}"),
                    embed_url: format!("https://player.vimeo.com/video/{id}"),
                };
                let query = param(&url, "h");
                if let Some(token) = query
                    .as_deref()
                    .or(hash)
                    .filter(|s| (6..=64).contains(&s.len()) && hex(s))
                {
                    link.url.push('/');
                    link.url.push_str(token);
                    link.embed_url.push_str("?h=");
                    link.embed_url.push_str(token);
                }
                Ok(link)
            }
            "iframe.mediadelivery.net" | "player.mediadelivery.net" | "video.bunnycdn.com" => {
                let [action, library, id] = parts.as_slice() else {
                    return Err(Unsupported);
                };
                if !(action.eq_ignore_ascii_case("embed") || action.eq_ignore_ascii_case("play"))
                    || !digits(library)
                    || !guid(id)
                {
                    return Err(Unsupported);
                }
                if url.query_pairs().any(|(k, _)| {
                    k.eq_ignore_ascii_case("token") || k.eq_ignore_ascii_case("expires")
                }) {
                    return Err(Expiring);
                }
                let link = format!("https://player.mediadelivery.net/embed/{library}/{id}");
                Ok(Self {
                    provider: Provider::Bunny,
                    embed_url: format!("{link}?autoplay=false"),
                    url: link,
                })
            }
            _ => Err(Unsupported),
        }
    }
}
