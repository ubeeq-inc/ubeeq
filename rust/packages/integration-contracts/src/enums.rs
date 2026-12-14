use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum ProductCode {
    Ub,
    Es,
    Nf,
    Bp,
}

impl ProductCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ub => "UB",
            Self::Es => "ES",
            Self::Nf => "NF",
            Self::Bp => "BP",
        }
    }

    pub const fn into_manifest_code(self) -> ManifestProductCode {
        match self {
            Self::Ub => ManifestProductCode::Ub,
            Self::Es => ManifestProductCode::Es,
            Self::Nf => ManifestProductCode::Nf,
            Self::Bp => ManifestProductCode::Bp,
        }
    }
}

impl fmt::Display for ProductCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum ManifestProductCode {
    Ub,
    Es,
    Nf,
    Bp,
    Commercial,
}

impl ManifestProductCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ub => "UB",
            Self::Es => "ES",
            Self::Nf => "NF",
            Self::Bp => "BP",
            Self::Commercial => "COMMERCIAL",
        }
    }
}

impl fmt::Display for ManifestProductCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum PriorityTier {
    P1,
    P2,
    P3,
    P4,
}

impl PriorityTier {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::P1 => "P1",
            Self::P2 => "P2",
            Self::P3 => "P3",
            Self::P4 => "P4",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum FitRating {
    High,
    Useful,
    Low,
    Unrated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum OutcomeStatus {
    #[serde(rename = "Unassessed")]
    Unassessed,
    #[serde(rename = "In progress")]
    InProgress,
    #[serde(rename = "Fixture pass")]
    FixturePass,
    #[serde(rename = "Dev pass")]
    DevPass,
    #[serde(rename = "Live verified")]
    LiveVerified,
    #[serde(rename = "Blocked")]
    Blocked,
    #[serde(rename = "Excluded")]
    Excluded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RegistrationMode {
    ManagedUbeeqApp,
    CreatorOwnApp,
    PersonalKey,
    SitePassword,
    BotToken,
    IncomingWebhookUrl,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OwnerModel {
    Creator,
    User,
    Workspace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AvailabilityState {
    Available,
    Conditional,
    Blocked,
    Excluded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VisibilityLevel {
    Private,
    Unlisted,
    Subscribers,
    Public,
    Organization,
    Channel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Prepared,
    AwaitingApproval,
    Scheduled,
    Queued,
    Running,
    Verifying,
    Succeeded,
    RetryWait,
    RequiresAction,
    Uncertain,
    CancelRequested,
    Cancelled,
    Failed,
    HandedOff,
}

impl JobState {
    pub const ALL: [JobState; 14] = [
        Self::Prepared,
        Self::AwaitingApproval,
        Self::Scheduled,
        Self::Queued,
        Self::Running,
        Self::Verifying,
        Self::Succeeded,
        Self::RetryWait,
        Self::RequiresAction,
        Self::Uncertain,
        Self::CancelRequested,
        Self::Cancelled,
        Self::Failed,
        Self::HandedOff,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Prepared => "prepared",
            Self::AwaitingApproval => "awaiting_approval",
            Self::Scheduled => "scheduled",
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Verifying => "verifying",
            Self::Succeeded => "succeeded",
            Self::RetryWait => "retry_wait",
            Self::RequiresAction => "requires_action",
            Self::Uncertain => "uncertain",
            Self::CancelRequested => "cancel_requested",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
            Self::HandedOff => "handed_off",
        }
    }

    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Succeeded | Self::Cancelled | Self::HandedOff)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteState {
    Draft,
    Processing,
    Private,
    Public,
    Withdrawn,
    Unknown,
}

impl RemoteState {
    pub const ALL: [RemoteState; 6] = [
        Self::Draft,
        Self::Processing,
        Self::Private,
        Self::Public,
        Self::Withdrawn,
        Self::Unknown,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Processing => "processing",
            Self::Private => "private",
            Self::Public => "public",
            Self::Withdrawn => "withdrawn",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepOutcomeKind {
    CompletedWithReceipt,
    ContinueWithCheckpoint,
    RetryAfter,
    ReconnectRequired,
    PolicyBlocked,
    UncertainOutcome,
    TerminalFailure,
}

impl StepOutcomeKind {
    pub const ALL: [StepOutcomeKind; 7] = [
        Self::CompletedWithReceipt,
        Self::ContinueWithCheckpoint,
        Self::RetryAfter,
        Self::ReconnectRequired,
        Self::PolicyBlocked,
        Self::UncertainOutcome,
        Self::TerminalFailure,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CompletedWithReceipt => "completed_with_receipt",
            Self::ContinueWithCheckpoint => "continue_with_checkpoint",
            Self::RetryAfter => "retry_after",
            Self::ReconnectRequired => "reconnect_required",
            Self::PolicyBlocked => "policy_blocked",
            Self::UncertainOutcome => "uncertain_outcome",
            Self::TerminalFailure => "terminal_failure",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderReadiness {
    Ready,
    RequiresConfiguration,
    PendingReview,
    PolicyBlocked,
    Excluded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionHealth {
    Healthy,
    Degraded,
    Blocked,
    Disconnected,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionRemediation {
    Reconnect,
    GrantScopes,
    WaitForCooldown,
    RetrySync,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportMode {
    ReferenceOnly,
    ApprovedSourceCopy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetRole {
    Primary,
    Attachment,
    Thumbnail,
    Audio,
    Video,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationIntent {
    Confirm,
}

/// Canonical 36 target providers (ranks 1..=36; ranks 37..=65 remain unpromoted in roadmap).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum TargetProviderSlug {
    #[serde(rename = "vimeo")]
    Vimeo,
    #[serde(rename = "wordpress")]
    WordPress,
    #[serde(rename = "tumblr")]
    Tumblr,
    #[serde(rename = "deviantart")]
    DeviantArt,
    #[serde(rename = "ghost")]
    Ghost,
    #[serde(rename = "discord")]
    Discord,
    #[serde(rename = "flickr")]
    Flickr,
    #[serde(rename = "smugmug")]
    SmugMug,
    #[serde(rename = "youtube")]
    YouTube,
    #[serde(rename = "bluesky")]
    Bluesky,
    #[serde(rename = "mastodon")]
    Mastodon,
    #[serde(rename = "google_drive")]
    GoogleDrive,
    #[serde(rename = "dropbox")]
    Dropbox,
    #[serde(rename = "notion")]
    Notion,
    #[serde(rename = "webflow")]
    Webflow,
    #[serde(rename = "blogger")]
    Blogger,
    #[serde(rename = "peertube")]
    PeerTube,
    #[serde(rename = "patreon")]
    Patreon,
    #[serde(rename = "telegram")]
    Telegram,
    #[serde(rename = "kit")]
    Kit,
    #[serde(rename = "mailchimp")]
    Mailchimp,
    #[serde(rename = "onedrive")]
    OneDrive,
    #[serde(rename = "shopify")]
    Shopify,
    #[serde(rename = "box")]
    Box,
    #[serde(rename = "soundcloud")]
    SoundCloud,
    #[serde(rename = "pinterest")]
    Pinterest,
    #[serde(rename = "instagram")]
    Instagram,
    #[serde(rename = "facebook_pages")]
    FacebookPages,
    #[serde(rename = "threads")]
    Threads,
    #[serde(rename = "linkedin")]
    LinkedIn,
    #[serde(rename = "tiktok")]
    TikTok,
    #[serde(rename = "slack")]
    Slack,
    #[serde(rename = "pixelfed")]
    Pixelfed,
    #[serde(rename = "micro_blog")]
    MicroBlog,
    #[serde(rename = "fourthwall")]
    Fourthwall,
    #[serde(rename = "transistor")]
    Transistor,
}

impl TargetProviderSlug {
    pub const ALL: [TargetProviderSlug; 36] = [
        Self::Vimeo,
        Self::WordPress,
        Self::Tumblr,
        Self::DeviantArt,
        Self::Ghost,
        Self::Discord,
        Self::Flickr,
        Self::SmugMug,
        Self::YouTube,
        Self::Bluesky,
        Self::Mastodon,
        Self::GoogleDrive,
        Self::Dropbox,
        Self::Notion,
        Self::Webflow,
        Self::Blogger,
        Self::PeerTube,
        Self::Patreon,
        Self::Telegram,
        Self::Kit,
        Self::Mailchimp,
        Self::OneDrive,
        Self::Shopify,
        Self::Box,
        Self::SoundCloud,
        Self::Pinterest,
        Self::Instagram,
        Self::FacebookPages,
        Self::Threads,
        Self::LinkedIn,
        Self::TikTok,
        Self::Slack,
        Self::Pixelfed,
        Self::MicroBlog,
        Self::Fourthwall,
        Self::Transistor,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Vimeo => "vimeo",
            Self::WordPress => "wordpress",
            Self::Tumblr => "tumblr",
            Self::DeviantArt => "deviantart",
            Self::Ghost => "ghost",
            Self::Discord => "discord",
            Self::Flickr => "flickr",
            Self::SmugMug => "smugmug",
            Self::YouTube => "youtube",
            Self::Bluesky => "bluesky",
            Self::Mastodon => "mastodon",
            Self::GoogleDrive => "google_drive",
            Self::Dropbox => "dropbox",
            Self::Notion => "notion",
            Self::Webflow => "webflow",
            Self::Blogger => "blogger",
            Self::PeerTube => "peertube",
            Self::Patreon => "patreon",
            Self::Telegram => "telegram",
            Self::Kit => "kit",
            Self::Mailchimp => "mailchimp",
            Self::OneDrive => "onedrive",
            Self::Shopify => "shopify",
            Self::Box => "box",
            Self::SoundCloud => "soundcloud",
            Self::Pinterest => "pinterest",
            Self::Instagram => "instagram",
            Self::FacebookPages => "facebook_pages",
            Self::Threads => "threads",
            Self::LinkedIn => "linkedin",
            Self::TikTok => "tiktok",
            Self::Slack => "slack",
            Self::Pixelfed => "pixelfed",
            Self::MicroBlog => "micro_blog",
            Self::Fourthwall => "fourthwall",
            Self::Transistor => "transistor",
        }
    }

    pub const fn provider_id(self) -> &'static str {
        match self {
            Self::Vimeo => "INT-01",
            Self::WordPress => "INT-02",
            Self::Tumblr => "INT-03",
            Self::DeviantArt => "INT-04",
            Self::Ghost => "INT-05",
            Self::Discord => "INT-06",
            Self::Flickr => "INT-07",
            Self::SmugMug => "INT-08",
            Self::YouTube => "INT-09",
            Self::Bluesky => "INT-10",
            Self::Mastodon => "INT-11",
            Self::GoogleDrive => "INT-12",
            Self::Dropbox => "INT-13",
            Self::Notion => "INT-14",
            Self::Webflow => "INT-15",
            Self::Blogger => "INT-16",
            Self::PeerTube => "INT-17",
            Self::Patreon => "INT-18",
            Self::Telegram => "INT-19",
            Self::Kit => "INT-20",
            Self::Mailchimp => "INT-21",
            Self::OneDrive => "INT-22",
            Self::Shopify => "INT-23",
            Self::Box => "INT-24",
            Self::SoundCloud => "INT-25",
            Self::Pinterest => "INT-26",
            Self::Instagram => "INT-27",
            Self::FacebookPages => "INT-28",
            Self::Threads => "INT-29",
            Self::LinkedIn => "INT-30",
            Self::TikTok => "INT-31",
            Self::Slack => "INT-32",
            Self::Pixelfed => "INT-33",
            Self::MicroBlog => "INT-34",
            Self::Fourthwall => "INT-35",
            Self::Transistor => "INT-36",
        }
    }

    pub const fn priority(self) -> PriorityTier {
        match self {
            Self::Vimeo
            | Self::WordPress
            | Self::Tumblr
            | Self::DeviantArt
            | Self::Ghost
            | Self::Discord
            | Self::Flickr
            | Self::SmugMug
            | Self::YouTube
            | Self::Bluesky => PriorityTier::P1,
            Self::Mastodon
            | Self::GoogleDrive
            | Self::Dropbox
            | Self::Notion
            | Self::Webflow
            | Self::Blogger
            | Self::PeerTube
            | Self::Patreon
            | Self::Telegram
            | Self::Kit
            | Self::Mailchimp
            | Self::OneDrive
            | Self::Shopify
            | Self::Box => PriorityTier::P2,
            Self::SoundCloud
            | Self::Pinterest
            | Self::Instagram
            | Self::FacebookPages
            | Self::Threads
            | Self::LinkedIn
            | Self::TikTok
            | Self::Slack => PriorityTier::P3,
            Self::Pixelfed | Self::MicroBlog | Self::Fourthwall | Self::Transistor => {
                PriorityTier::P4
            }
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Vimeo => "Vimeo",
            Self::WordPress => "WordPress",
            Self::Tumblr => "Tumblr",
            Self::DeviantArt => "DeviantArt",
            Self::Ghost => "Ghost",
            Self::Discord => "Discord",
            Self::Flickr => "Flickr",
            Self::SmugMug => "SmugMug",
            Self::YouTube => "YouTube",
            Self::Bluesky => "Bluesky",
            Self::Mastodon => "Mastodon",
            Self::GoogleDrive => "Google Drive",
            Self::Dropbox => "Dropbox",
            Self::Notion => "Notion",
            Self::Webflow => "Webflow",
            Self::Blogger => "Blogger",
            Self::PeerTube => "PeerTube",
            Self::Patreon => "Patreon",
            Self::Telegram => "Telegram",
            Self::Kit => "Kit",
            Self::Mailchimp => "Mailchimp",
            Self::OneDrive => "OneDrive",
            Self::Shopify => "Shopify",
            Self::Box => "Box",
            Self::SoundCloud => "SoundCloud",
            Self::Pinterest => "Pinterest",
            Self::Instagram => "Instagram",
            Self::FacebookPages => "Facebook Pages",
            Self::Threads => "Threads",
            Self::LinkedIn => "LinkedIn",
            Self::TikTok => "TikTok",
            Self::Slack => "Slack",
            Self::Pixelfed => "Pixelfed",
            Self::MicroBlog => "Micro.blog",
            Self::Fourthwall => "Fourthwall",
            Self::Transistor => "Transistor",
        }
    }
}

impl fmt::Display for TargetProviderSlug {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
