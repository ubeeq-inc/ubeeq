//! Channel-owned lists. Playlist membership can include another channel's
//! videos, so a row here cannot establish ownership or publication rights.
use super::*;

pub struct InventoryPlaylist {
    channel_id: String,
    id: String,
    pub title: String,
    pub description: Option<String>,
    pub privacy: Privacy,
    pub item_count: u64,
}
impl InventoryPlaylist {
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn channel_id(&self) -> &str {
        &self.channel_id
    }
}
pub struct PlaylistPage {
    pub playlists: Vec<InventoryPlaylist>,
    pub next_page_token: Option<String>,
}
pub struct MembershipPage {
    /// Preserve order and duplicates. Intersect with separately verified
    /// uploads when selecting videos owned by this channel.
    pub video_ids: Vec<String>,
    pub next_page_token: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Counts {
    item_count: u64,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InventoryComment {
    /// The thread and its first comment have distinct provider identifiers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    pub id: String,
    pub video_id: String,
    pub author_name: Option<String>,
    pub avatar_url: Option<String>,
    pub text: String,
    pub published_at: String,
    pub reply_count: u64,
}
pub struct CommentPage {
    pub comments: Vec<InventoryComment>,
    pub next_page_token: Option<String>,
}

#[derive(Deserialize)]
struct Thread {
    id: Option<String>,
    snippet: ThreadSnippet,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadSnippet {
    channel_id: String,
    video_id: String,
    total_reply_count: u64,
    top_level_comment: Comment,
}
#[derive(Deserialize)]
struct Comment {
    id: String,
    snippet: CommentSnippet,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommentSnippet {
    channel_id: Option<String>,
    video_id: Option<String>,
    author_display_name: Option<String>,
    author_profile_image_url: Option<String>,
    text_display: String,
    published_at: String,
}
impl<T: Transport> Client<T> {
    /// Read one page of playlists belonging to the authenticated channel.
    pub async fn playlist_page(
        &self,
        access: &str,
        channel: &ChannelInventory,
        cursor: Option<&str>,
        limit: u8,
    ) -> Result<PlaylistPage, Error> {
        let list: List<Details<Snippet, Counts>> = self
            .page(
                access,
                "playlists",
                &[("part", "snippet,contentDetails,status"), ("mine", "true")],
                cursor,
                limit,
            )
            .await?;
        let mut seen = HashSet::new();
        let mut playlists = Vec::new();
        for item in list.items {
            if item.snippet.channel_id.as_deref() != Some(channel.id())
                || !video_id(&item.id)
                || !seen.insert(item.id.clone())
            {
                return Err(Code::InvalidResponse.into());
            }
            playlists.push(InventoryPlaylist {
                id: item.id,
                channel_id: channel.id.clone(),
                title: item
                    .snippet
                    .title
                    .filter(|v| !v.trim().is_empty())
                    .unwrap_or_else(|| "Untitled playlist".into()),
                description: item.snippet.description,
                privacy: item.status.ok_or(Code::InvalidResponse)?.privacy_status,
                item_count: item.content_details.item_count,
            });
        }
        Ok(PlaylistPage {
            playlists,
            next_page_token: list.next_page_token,
        })
    }

    pub async fn playlist_members(
        &self,
        access: &str,
        channel: &ChannelInventory,
        playlist: &InventoryPlaylist,
        cursor: Option<&str>,
        limit: u8,
    ) -> Result<MembershipPage, Error> {
        if playlist.channel_id != channel.id() {
            return Err(Code::InvalidInput.into());
        }
        self.playlist_entries(access, playlist.id(), cursor, limit)
            .await
    }

    /// Read top-level comments for a known upload. Always render the result
    /// as text. A reply count does not mean we retrieved the replies.
    pub async fn comment_page(
        &self,
        access: &str,
        channel: &ChannelInventory,
        video: &str,
        cursor: Option<&str>,
        limit: u8,
    ) -> Result<CommentPage, Error> {
        if !video_id(video) {
            return Err(Code::InvalidInput.into());
        }
        let list: List<Thread> = self
            .page(
                access,
                "commentThreads",
                &[
                    ("part", "snippet"),
                    ("videoId", video),
                    ("textFormat", "plainText"),
                ],
                cursor,
                limit,
            )
            .await?;
        let mut seen = HashSet::new();
        let mut comments = Vec::new();
        for thread in list.items {
            let top = thread.snippet.top_level_comment;
            let item = top.snippet;
            if thread.id.as_deref().is_some_and(|id| !video_id(id))
                || thread.snippet.channel_id != channel.id()
                || thread.snippet.video_id != video
                || item.video_id.as_deref().is_some_and(|v| v != video)
                || item
                    .channel_id
                    .as_deref()
                    .is_some_and(|v| v != channel.id())
                || item.published_at.is_empty()
                || !video_id(&top.id)
                || !seen.insert(top.id.clone())
            {
                return Err(Code::InvalidResponse.into());
            }
            comments.push(InventoryComment {
                thread_id: thread.id,
                id: top.id,
                video_id: thread.snippet.video_id,
                author_name: item.author_display_name,
                avatar_url: item.author_profile_image_url.as_deref().and_then(image_url),
                text: item.text_display,
                published_at: item.published_at,
                reply_count: thread.snippet.total_reply_count,
            });
        }
        Ok(CommentPage {
            comments,
            next_page_token: list.next_page_token,
        })
    }
}
