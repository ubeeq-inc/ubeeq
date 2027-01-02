//! Read one page of an authenticated channel's uploads. A partial page
//! never establishes that a missing video was deleted.
mod lists;
use crate::{Client, Code, Error, Privacy, Request, Transport, session::video_id};
pub use lists::{CommentPage, InventoryComment, InventoryPlaylist, MembershipPage, PlaylistPage};
use reqwest::{Method, Url};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};

/// The host must verify the grant for each scan. Only this module can
/// construct the binding between a channel and its uploads playlist.
pub struct ChannelInventory {
    id: String,
    playlist: String,
    pub title: String,
    pub description: Option<String>,
    pub joined_at: Option<String>,
    pub thumbnail_url: Option<String>,
    pub video_count: Option<u64>,
    pub view_count: Option<u64>,
}
impl ChannelInventory {
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn playlist_id(&self) -> &str {
        &self.playlist
    }
}

/// Metadata only. Never treat a playback link as a downloadable file.
#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InventoryVideo {
    pub id: String,
    pub channel_id: String,
    pub title: String,
    pub description: Option<String>,
    pub tags: Vec<String>,
    pub published_at: Option<String>,
    pub privacy: Privacy,
    pub thumbnail_url: Option<String>,
    pub duration: Option<String>,
    pub view_count: Option<u64>,
    pub comment_count: Option<u64>,
    pub like_count: Option<u64>,
}

pub struct UploadPage {
    pub videos: Vec<InventoryVideo>,
    /// Keep this opaque and scoped to the same account and playlist.
    pub next_page_token: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct List<T> {
    items: Vec<T>,
    next_page_token: Option<String>,
    error: Option<serde::de::IgnoredAny>,
}
impl<T> List<T> {
    fn valid(&self, limit: usize) -> Result<(), Error> {
        if self.error.is_some() || self.items.len() > limit {
            return Err(Code::InvalidResponse.into());
        }
        Ok(())
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Details<S, D> {
    id: String,
    snippet: S,
    content_details: D,
    #[serde(default)]
    statistics: Statistics,
    status: Option<Status>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Snippet {
    channel_id: Option<String>,
    title: Option<String>,
    description: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    published_at: Option<String>,
    #[serde(default)]
    thumbnails: Thumbnails,
}
#[derive(Deserialize, Default)]
struct Thumbnails {
    high: Option<Thumbnail>,
    medium: Option<Thumbnail>,
}
#[derive(Deserialize)]
struct Thumbnail {
    url: String,
}
impl Thumbnails {
    fn image(&self) -> Option<String> {
        self.high
            .iter()
            .chain(&self.medium)
            .find_map(|entry| image_url(&entry.url))
    }
}
fn image_url(entry: &str) -> Option<String> {
    if entry.len() > 2048 {
        return None;
    }
    let url = Url::parse(entry).ok()?;
    (url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && url.fragment().is_none()
        && matches!(
            url.host_str(),
            Some("i.ytimg.com" | "yt3.ggpht.com" | "yt3.googleusercontent.com")
        ))
    .then(|| url.to_string())
}
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct Statistics {
    video_count: Option<String>,
    view_count: Option<String>,
    comment_count: Option<String>,
    like_count: Option<String>,
}
fn count(s: Option<String>) -> Result<Option<u64>, Error> {
    s.map(|n| {
        if !n.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Code::InvalidResponse.into());
        }
        n.parse().map_err(|_| Code::InvalidResponse.into())
    })
    .transpose()
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChannelDetails {
    related_playlists: Playlists,
}
#[derive(Deserialize)]
struct Playlists {
    uploads: String,
}
#[derive(Deserialize)]
struct VideoDetails {
    duration: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    privacy_status: Privacy,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    content_details: VideoId,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VideoId {
    video_id: String,
}

fn token(s: &str) -> bool {
    (1..=2048).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_graphic())
}
fn get(access: &str, endpoint: &str, query: &[(&str, &str)]) -> Result<Request, Error> {
    let mut url =
        Url::parse("https://www.googleapis.com/youtube/v3/").map_err(|_| Code::InvalidInput)?;
    url.path_segments_mut()
        .map_err(|_| Code::InvalidInput)?
        .pop_if_empty()
        .push(endpoint);
    url.query_pairs_mut().extend_pairs(query);
    Request::new(access, Method::GET, url)
}

impl<T: Transport> Client<T> {
    /// Require exactly the channel the host previously authorized.
    pub async fn inventory_channel(
        &self,
        access: &str,
        expected_channel: &str,
    ) -> Result<ChannelInventory, Error> {
        if !video_id(expected_channel) {
            return Err(Code::InvalidInput.into());
        }
        let list: List<Details<Snippet, ChannelDetails>> = self
            .read_json(
                get(
                    access,
                    "channels",
                    &[
                        ("part", "id,snippet,statistics,contentDetails"),
                        ("mine", "true"),
                        ("maxResults", "2"),
                    ],
                )?,
                Code::Rejected,
            )
            .await?;
        list.valid(1)?;
        let item = list.items.into_iter().next().ok_or(Code::InvalidResponse)?;
        let playlist = item.content_details.related_playlists.uploads;
        if list.next_page_token.is_some() || item.id != expected_channel || !video_id(&playlist) {
            return Err(Code::InvalidResponse.into());
        }
        Ok(ChannelInventory {
            id: item.id,
            playlist,
            title: item
                .snippet
                .title
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| expected_channel.to_owned()),
            description: item.snippet.description,
            joined_at: item.snippet.published_at,
            thumbnail_url: item.snippet.thumbnails.image(),
            video_count: count(item.statistics.video_count)?,
            view_count: count(item.statistics.view_count)?,
        })
    }

    /// Fetch a single ordered page. The caller commits the cursor only after
    /// recording all items and must reject repeated cursors across pages.
    pub async fn upload_page(
        &self,
        access: &str,
        channel: &ChannelInventory,
        cursor: Option<&str>,
        limit: u8,
    ) -> Result<UploadPage, Error> {
        let page = self
            .playlist_entries(access, channel.playlist_id(), cursor, limit)
            .await?;
        let mut seen = HashSet::new();
        if page.video_ids.iter().any(|id| !seen.insert(id)) {
            return Err(Code::InvalidResponse.into());
        }
        let videos = self
            .inventory_details(access, channel, &page.video_ids)
            .await?;
        Ok(UploadPage {
            videos,
            next_page_token: page.next_page_token,
        })
    }

    async fn page<R: for<'de> Deserialize<'de>>(
        &self,
        access: &str,
        endpoint: &str,
        parts: &[(&str, &str)],
        cursor: Option<&str>,
        limit: u8,
    ) -> Result<List<R>, Error> {
        if !(1..=50).contains(&limit) || cursor.is_some_and(|s| !token(s)) {
            return Err(Code::InvalidInput.into());
        }
        let max = limit.to_string();
        let mut query = parts.to_vec();
        query.push(("maxResults", &max));
        if let Some(page) = cursor {
            query.push(("pageToken", page));
        }
        let list: List<R> = self
            .read_json(get(access, endpoint, &query)?, Code::Rejected)
            .await?;
        list.valid(limit as usize)?;
        if list
            .next_page_token
            .as_deref()
            .is_some_and(|s| !token(s) || Some(s) == cursor || list.items.is_empty())
        {
            return Err(Code::InvalidResponse.into());
        }
        Ok(list)
    }

    async fn playlist_entries(
        &self,
        access: &str,
        playlist: &str,
        cursor: Option<&str>,
        limit: u8,
    ) -> Result<MembershipPage, Error> {
        let list: List<Entry> = self
            .page(
                access,
                "playlistItems",
                &[("part", "contentDetails"), ("playlistId", playlist)],
                cursor,
                limit,
            )
            .await?;
        let ids = list
            .items
            .into_iter()
            .map(|i| i.content_details.video_id)
            .collect::<Vec<_>>();
        if ids.iter().any(|id| !video_id(id)) {
            return Err(Code::InvalidResponse.into());
        }
        Ok(MembershipPage {
            video_ids: ids,
            next_page_token: list.next_page_token,
        })
    }

    /// Refresh exactly these previously observed uploads. An absent video
    /// cannot be distinguished from a temporary visibility change.
    pub async fn inventory_details(
        &self,
        access: &str,
        channel: &ChannelInventory,
        ids: &[String],
    ) -> Result<Vec<InventoryVideo>, Error> {
        let mut seen = HashSet::new();
        if ids.len() > 50 || ids.iter().any(|id| !video_id(id) || !seen.insert(id)) {
            return Err(Code::InvalidInput.into());
        }
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let list: List<Details<Snippet, VideoDetails>> = self
            .read_json(
                get(
                    access,
                    "videos",
                    &[
                        ("part", "snippet,contentDetails,statistics,status"),
                        ("id", &ids.join(",")),
                    ],
                )?,
                Code::Rejected,
            )
            .await?;
        list.valid(ids.len())?;
        if list.next_page_token.is_some() {
            return Err(Code::InvalidResponse.into());
        }
        let mut details = HashMap::new();
        for item in list.items {
            let snippet = item.snippet;
            if !ids.contains(&item.id)
                || details.contains_key(&item.id)
                || snippet.channel_id.as_deref() != Some(channel.id())
            {
                return Err(Code::InvalidResponse.into());
            }
            details.insert(
                item.id.clone(),
                InventoryVideo {
                    title: snippet
                        .title
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| format!("YouTube video {}", item.id)),
                    id: item.id,
                    channel_id: channel.id.clone(),
                    description: snippet.description,
                    tags: snippet.tags,
                    published_at: snippet.published_at,
                    privacy: item.status.ok_or(Code::InvalidResponse)?.privacy_status,
                    thumbnail_url: snippet.thumbnails.image(),
                    duration: item.content_details.duration,
                    view_count: count(item.statistics.view_count)?,
                    comment_count: count(item.statistics.comment_count)?,
                    like_count: count(item.statistics.like_count)?,
                },
            );
        }
        ids.iter()
            .map(|id| details.remove(id).ok_or_else(|| Code::Transient.into()))
            .collect()
    }
}
