use crate::dto::AssetReference;
use crate::enums::{ImportMode, TargetProviderSlug, VisibilityLevel};
use crate::ids::{
    ConnectionId, DestinationId, InventoryId, IsoTimestamp, NonEmptyString, NonEmptyVec,
    OrganizationId, RemoteReceiptId, SchemaVersionV1, WorkId,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaggedOperationName {
    Create,
    Draft,
    Publish,
    Schedule,
    Update,
    RemoteUpdate,
    Withdraw,
    Delete,
    RemoteDelete,
    Handoff,
    Comment,
    MembershipSync,
    AnnouncementImport,
    EngagementRead,
    EngagementWrite,
    OrganizationPublish,
    NewsletterSend,
    DirectPost,
    ScheduleOrSendBroadcast,
    CampaignSendOrSchedule,
    CatalogueImport,
    SourceMigration,
}

impl TaggedOperationName {
    pub const ALL: [TaggedOperationName; 22] = [
        Self::Create,
        Self::Draft,
        Self::Publish,
        Self::Schedule,
        Self::Update,
        Self::RemoteUpdate,
        Self::Withdraw,
        Self::Delete,
        Self::RemoteDelete,
        Self::Handoff,
        Self::Comment,
        Self::MembershipSync,
        Self::AnnouncementImport,
        Self::EngagementRead,
        Self::EngagementWrite,
        Self::OrganizationPublish,
        Self::NewsletterSend,
        Self::DirectPost,
        Self::ScheduleOrSendBroadcast,
        Self::CampaignSendOrSchedule,
        Self::CatalogueImport,
        Self::SourceMigration,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Draft => "draft",
            Self::Publish => "publish",
            Self::Schedule => "schedule",
            Self::Update => "update",
            Self::RemoteUpdate => "remote_update",
            Self::Withdraw => "withdraw",
            Self::Delete => "delete",
            Self::RemoteDelete => "remote_delete",
            Self::Handoff => "handoff",
            Self::Comment => "comment",
            Self::MembershipSync => "membership_sync",
            Self::AnnouncementImport => "announcement_import",
            Self::EngagementRead => "engagement_read",
            Self::EngagementWrite => "engagement_write",
            Self::OrganizationPublish => "organization_publish",
            Self::NewsletterSend => "newsletter_send",
            Self::DirectPost => "direct_post",
            Self::ScheduleOrSendBroadcast => "schedule_or_send_broadcast",
            Self::CampaignSendOrSchedule => "campaign_send_or_schedule",
            Self::CatalogueImport => "catalogue_import",
            Self::SourceMigration => "source_migration",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContentCreatePayload {
    pub schema_version: SchemaVersionV1,
    pub provider: TargetProviderSlug,
    pub connection_id: ConnectionId,
    pub destination_id: DestinationId,
    pub work_id: WorkId,
    pub work_revision: NonEmptyString,
    pub assets: Vec<AssetReference>,
    pub visibility: VisibilityLevel,
    pub notify: bool,
    pub subscriber_email: bool,
    pub metadata: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleOperationPayload {
    pub schema_version: SchemaVersionV1,
    pub provider: TargetProviderSlug,
    pub connection_id: ConnectionId,
    pub destination_id: DestinationId,
    pub work_id: WorkId,
    pub work_revision: NonEmptyString,
    pub assets: Vec<AssetReference>,
    pub visibility: VisibilityLevel,
    pub notify: bool,
    pub subscriber_email: bool,
    pub scheduled_at: IsoTimestamp,
    pub metadata: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExistingContentUpdatePayload {
    pub schema_version: SchemaVersionV1,
    pub provider: TargetProviderSlug,
    pub connection_id: ConnectionId,
    pub destination_id: DestinationId,
    pub work_id: WorkId,
    pub work_revision: NonEmptyString,
    pub remote_receipt_id: RemoteReceiptId,
    pub expected_remote_version: NonEmptyString,
    pub visibility: VisibilityLevel,
    pub notify: bool,
    pub subscriber_email: bool,
    pub assets: Vec<AssetReference>,
    pub metadata: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WithdrawOperationPayload {
    pub schema_version: SchemaVersionV1,
    pub provider: TargetProviderSlug,
    pub connection_id: ConnectionId,
    pub destination_id: DestinationId,
    pub work_id: WorkId,
    pub work_revision: NonEmptyString,
    pub remote_receipt_id: RemoteReceiptId,
    pub expected_remote_version: NonEmptyString,
    pub confirm_withdraw: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeleteOperationPayload {
    pub schema_version: SchemaVersionV1,
    pub provider: TargetProviderSlug,
    pub connection_id: ConnectionId,
    pub destination_id: DestinationId,
    pub work_id: WorkId,
    pub work_revision: NonEmptyString,
    pub remote_receipt_id: RemoteReceiptId,
    pub expected_remote_version: NonEmptyString,
    pub confirm_delete: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HandoffOperationPayload {
    pub schema_version: SchemaVersionV1,
    pub provider: TargetProviderSlug,
    pub connection_id: ConnectionId,
    pub destination_id: DestinationId,
    pub work_id: WorkId,
    pub work_revision: NonEmptyString,
    pub assets: Vec<AssetReference>,
    pub visibility: VisibilityLevel,
    pub notify: bool,
    pub subscriber_email: bool,
    pub rights_confirmed: bool,
    pub creator_confirmed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CommentOperationPayload {
    pub schema_version: SchemaVersionV1,
    pub provider: TargetProviderSlug,
    pub connection_id: ConnectionId,
    pub destination_id: DestinationId,
    pub remote_receipt_id: RemoteReceiptId,
    pub body: NonEmptyString,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MembershipSyncOperationPayload {
    pub schema_version: SchemaVersionV1,
    pub provider: TargetProviderSlug,
    pub connection_id: ConnectionId,
    pub destination_id: DestinationId,
    pub campaign_id: String,
    pub consented_identity_mapping_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dry_run: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnnouncementImportOperationPayload {
    pub schema_version: SchemaVersionV1,
    pub provider: TargetProviderSlug,
    pub connection_id: ConnectionId,
    pub destination_id: DestinationId,
    pub remote_ids: NonEmptyVec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EngagementReadOperationPayload {
    pub schema_version: SchemaVersionV1,
    pub provider: TargetProviderSlug,
    pub connection_id: ConnectionId,
    pub destination_id: DestinationId,
    pub remote_receipt_id: RemoteReceiptId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EngagementWriteOperationPayload {
    pub schema_version: SchemaVersionV1,
    pub provider: TargetProviderSlug,
    pub connection_id: ConnectionId,
    pub destination_id: DestinationId,
    pub remote_receipt_id: RemoteReceiptId,
    pub expected_remote_version: NonEmptyString,
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<BTreeMap<String, serde_json::Value>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OrganizationPublishOperationPayload {
    pub schema_version: SchemaVersionV1,
    pub provider: TargetProviderSlug,
    pub connection_id: ConnectionId,
    pub destination_id: DestinationId,
    pub organization_id: OrganizationId,
    pub work_id: WorkId,
    pub work_revision: NonEmptyString,
    pub assets: Vec<AssetReference>,
    pub visibility: VisibilityLevel,
    pub notify: bool,
    pub subscriber_email: bool,
    pub metadata: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewsletterSendOperationPayload {
    pub schema_version: SchemaVersionV1,
    pub provider: TargetProviderSlug,
    pub connection_id: ConnectionId,
    pub destination_id: DestinationId,
    pub work_id: WorkId,
    pub work_revision: NonEmptyString,
    pub visibility: VisibilityLevel,
    pub notify: bool,
    pub subscriber_email: bool,
    pub confirm_delivery: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DirectPostOperationPayload {
    pub schema_version: SchemaVersionV1,
    pub provider: TargetProviderSlug,
    pub connection_id: ConnectionId,
    pub destination_id: DestinationId,
    pub work_id: WorkId,
    pub work_revision: NonEmptyString,
    pub assets: Vec<AssetReference>,
    pub visibility: VisibilityLevel,
    pub notify: bool,
    pub subscriber_email: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BroadcastOperationPayload {
    pub schema_version: SchemaVersionV1,
    pub provider: TargetProviderSlug,
    pub connection_id: ConnectionId,
    pub destination_id: DestinationId,
    pub work_id: WorkId,
    pub work_revision: NonEmptyString,
    pub visibility: VisibilityLevel,
    pub notify: bool,
    pub subscriber_email: bool,
    pub confirm_broadcast_delivery: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CampaignOperationPayload {
    pub schema_version: SchemaVersionV1,
    pub provider: TargetProviderSlug,
    pub connection_id: ConnectionId,
    pub destination_id: DestinationId,
    pub work_id: WorkId,
    pub work_revision: NonEmptyString,
    pub visibility: VisibilityLevel,
    pub notify: bool,
    pub subscriber_email: bool,
    pub confirm_campaign_delivery: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CatalogueImportOperationPayload {
    pub schema_version: SchemaVersionV1,
    pub provider: TargetProviderSlug,
    pub connection_id: ConnectionId,
    pub destination_id: DestinationId,
    pub inventory_id: InventoryId,
    pub item_ids: NonEmptyVec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SourceMigrationOperationPayload {
    pub schema_version: SchemaVersionV1,
    pub provider: TargetProviderSlug,
    pub connection_id: ConnectionId,
    pub destination_id: DestinationId,
    pub inventory_id: InventoryId,
    pub item_ids: NonEmptyVec<String>,
    pub import_mode: ImportMode,
}

/// Discriminated 22-variant operation schema aligned with OpenAPI `TaggedOperationRequest`.
///
/// Every variant enforces `additionalProperties: false` via `deny_unknown_fields` on its
/// payload struct, pins `schemaVersion: "1"`, and requires explicit `visibility`, `notify`,
/// `subscriberEmail`, `remoteReceiptId`, and `expectedRemoteVersion` where specified.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "operation")]
pub enum TaggedOperationRequest {
    #[serde(rename = "create")]
    Create(ContentCreatePayload),
    #[serde(rename = "draft")]
    Draft(ContentCreatePayload),
    #[serde(rename = "publish")]
    Publish(ContentCreatePayload),
    #[serde(rename = "schedule")]
    Schedule(ScheduleOperationPayload),
    #[serde(rename = "update")]
    Update(ExistingContentUpdatePayload),
    #[serde(rename = "remote_update")]
    RemoteUpdate(ExistingContentUpdatePayload),
    #[serde(rename = "withdraw")]
    Withdraw(WithdrawOperationPayload),
    #[serde(rename = "delete")]
    Delete(DeleteOperationPayload),
    #[serde(rename = "remote_delete")]
    RemoteDelete(DeleteOperationPayload),
    #[serde(rename = "handoff")]
    Handoff(HandoffOperationPayload),
    #[serde(rename = "comment")]
    Comment(CommentOperationPayload),
    #[serde(rename = "membership_sync")]
    MembershipSync(MembershipSyncOperationPayload),
    #[serde(rename = "announcement_import")]
    AnnouncementImport(AnnouncementImportOperationPayload),
    #[serde(rename = "engagement_read")]
    EngagementRead(EngagementReadOperationPayload),
    #[serde(rename = "engagement_write")]
    EngagementWrite(EngagementWriteOperationPayload),
    #[serde(rename = "organization_publish")]
    OrganizationPublish(OrganizationPublishOperationPayload),
    #[serde(rename = "newsletter_send")]
    NewsletterSend(NewsletterSendOperationPayload),
    #[serde(rename = "direct_post")]
    DirectPost(DirectPostOperationPayload),
    #[serde(rename = "schedule_or_send_broadcast")]
    ScheduleOrSendBroadcast(BroadcastOperationPayload),
    #[serde(rename = "campaign_send_or_schedule")]
    CampaignSendOrSchedule(CampaignOperationPayload),
    #[serde(rename = "catalogue_import")]
    CatalogueImport(CatalogueImportOperationPayload),
    #[serde(rename = "source_migration")]
    SourceMigration(SourceMigrationOperationPayload),
}

impl TaggedOperationRequest {
    pub const fn operation_name(&self) -> TaggedOperationName {
        match self {
            Self::Create(_) => TaggedOperationName::Create,
            Self::Draft(_) => TaggedOperationName::Draft,
            Self::Publish(_) => TaggedOperationName::Publish,
            Self::Schedule(_) => TaggedOperationName::Schedule,
            Self::Update(_) => TaggedOperationName::Update,
            Self::RemoteUpdate(_) => TaggedOperationName::RemoteUpdate,
            Self::Withdraw(_) => TaggedOperationName::Withdraw,
            Self::Delete(_) => TaggedOperationName::Delete,
            Self::RemoteDelete(_) => TaggedOperationName::RemoteDelete,
            Self::Handoff(_) => TaggedOperationName::Handoff,
            Self::Comment(_) => TaggedOperationName::Comment,
            Self::MembershipSync(_) => TaggedOperationName::MembershipSync,
            Self::AnnouncementImport(_) => TaggedOperationName::AnnouncementImport,
            Self::EngagementRead(_) => TaggedOperationName::EngagementRead,
            Self::EngagementWrite(_) => TaggedOperationName::EngagementWrite,
            Self::OrganizationPublish(_) => TaggedOperationName::OrganizationPublish,
            Self::NewsletterSend(_) => TaggedOperationName::NewsletterSend,
            Self::DirectPost(_) => TaggedOperationName::DirectPost,
            Self::ScheduleOrSendBroadcast(_) => TaggedOperationName::ScheduleOrSendBroadcast,
            Self::CampaignSendOrSchedule(_) => TaggedOperationName::CampaignSendOrSchedule,
            Self::CatalogueImport(_) => TaggedOperationName::CatalogueImport,
            Self::SourceMigration(_) => TaggedOperationName::SourceMigration,
        }
    }

    pub const fn provider(&self) -> TargetProviderSlug {
        match self {
            Self::Create(p) | Self::Draft(p) | Self::Publish(p) => p.provider,
            Self::Schedule(p) => p.provider,
            Self::Update(p) | Self::RemoteUpdate(p) => p.provider,
            Self::Withdraw(p) => p.provider,
            Self::Delete(p) | Self::RemoteDelete(p) => p.provider,
            Self::Handoff(p) => p.provider,
            Self::Comment(p) => p.provider,
            Self::MembershipSync(p) => p.provider,
            Self::AnnouncementImport(p) => p.provider,
            Self::EngagementRead(p) => p.provider,
            Self::EngagementWrite(p) => p.provider,
            Self::OrganizationPublish(p) => p.provider,
            Self::NewsletterSend(p) => p.provider,
            Self::DirectPost(p) => p.provider,
            Self::ScheduleOrSendBroadcast(p) => p.provider,
            Self::CampaignSendOrSchedule(p) => p.provider,
            Self::CatalogueImport(p) => p.provider,
            Self::SourceMigration(p) => p.provider,
        }
    }

    pub const fn connection_id(&self) -> &ConnectionId {
        match self {
            Self::Create(p) | Self::Draft(p) | Self::Publish(p) => &p.connection_id,
            Self::Schedule(p) => &p.connection_id,
            Self::Update(p) | Self::RemoteUpdate(p) => &p.connection_id,
            Self::Withdraw(p) => &p.connection_id,
            Self::Delete(p) | Self::RemoteDelete(p) => &p.connection_id,
            Self::Handoff(p) => &p.connection_id,
            Self::Comment(p) => &p.connection_id,
            Self::MembershipSync(p) => &p.connection_id,
            Self::AnnouncementImport(p) => &p.connection_id,
            Self::EngagementRead(p) => &p.connection_id,
            Self::EngagementWrite(p) => &p.connection_id,
            Self::OrganizationPublish(p) => &p.connection_id,
            Self::NewsletterSend(p) => &p.connection_id,
            Self::DirectPost(p) => &p.connection_id,
            Self::ScheduleOrSendBroadcast(p) => &p.connection_id,
            Self::CampaignSendOrSchedule(p) => &p.connection_id,
            Self::CatalogueImport(p) => &p.connection_id,
            Self::SourceMigration(p) => &p.connection_id,
        }
    }

    pub const fn destination_id(&self) -> &DestinationId {
        match self {
            Self::Create(p) | Self::Draft(p) | Self::Publish(p) => &p.destination_id,
            Self::Schedule(p) => &p.destination_id,
            Self::Update(p) | Self::RemoteUpdate(p) => &p.destination_id,
            Self::Withdraw(p) => &p.destination_id,
            Self::Delete(p) | Self::RemoteDelete(p) => &p.destination_id,
            Self::Handoff(p) => &p.destination_id,
            Self::Comment(p) => &p.destination_id,
            Self::MembershipSync(p) => &p.destination_id,
            Self::AnnouncementImport(p) => &p.destination_id,
            Self::EngagementRead(p) => &p.destination_id,
            Self::EngagementWrite(p) => &p.destination_id,
            Self::OrganizationPublish(p) => &p.destination_id,
            Self::NewsletterSend(p) => &p.destination_id,
            Self::DirectPost(p) => &p.destination_id,
            Self::ScheduleOrSendBroadcast(p) => &p.destination_id,
            Self::CampaignSendOrSchedule(p) => &p.destination_id,
            Self::CatalogueImport(p) => &p.destination_id,
            Self::SourceMigration(p) => &p.destination_id,
        }
    }

    pub fn work_ref(&self) -> Option<(&WorkId, &str)> {
        match self {
            Self::Create(p) | Self::Draft(p) | Self::Publish(p) => {
                Some((&p.work_id, p.work_revision.as_str()))
            }
            Self::Schedule(p) => Some((&p.work_id, p.work_revision.as_str())),
            Self::Update(p) | Self::RemoteUpdate(p) => Some((&p.work_id, p.work_revision.as_str())),
            Self::Withdraw(p) => Some((&p.work_id, p.work_revision.as_str())),
            Self::Delete(p) | Self::RemoteDelete(p) => Some((&p.work_id, p.work_revision.as_str())),
            Self::Handoff(p) => Some((&p.work_id, p.work_revision.as_str())),
            Self::OrganizationPublish(p) => Some((&p.work_id, p.work_revision.as_str())),
            Self::NewsletterSend(p) => Some((&p.work_id, p.work_revision.as_str())),
            Self::DirectPost(p) => Some((&p.work_id, p.work_revision.as_str())),
            Self::ScheduleOrSendBroadcast(p) => Some((&p.work_id, p.work_revision.as_str())),
            Self::CampaignSendOrSchedule(p) => Some((&p.work_id, p.work_revision.as_str())),
            Self::Comment(_)
            | Self::MembershipSync(_)
            | Self::AnnouncementImport(_)
            | Self::EngagementRead(_)
            | Self::EngagementWrite(_)
            | Self::CatalogueImport(_)
            | Self::SourceMigration(_) => None,
        }
    }

    pub fn assets(&self) -> &[AssetReference] {
        match self {
            Self::Create(p) | Self::Draft(p) | Self::Publish(p) => &p.assets,
            Self::Schedule(p) => &p.assets,
            Self::Update(p) | Self::RemoteUpdate(p) => &p.assets,
            Self::Handoff(p) => &p.assets,
            Self::OrganizationPublish(p) => &p.assets,
            Self::DirectPost(p) => &p.assets,
            _ => &[],
        }
    }

    pub const fn explicit_visibility(&self) -> Option<VisibilityLevel> {
        match self {
            Self::Create(p) | Self::Draft(p) | Self::Publish(p) => Some(p.visibility),
            Self::Schedule(p) => Some(p.visibility),
            Self::Update(p) | Self::RemoteUpdate(p) => Some(p.visibility),
            Self::Handoff(p) => Some(p.visibility),
            Self::OrganizationPublish(p) => Some(p.visibility),
            Self::NewsletterSend(p) => Some(p.visibility),
            Self::DirectPost(p) => Some(p.visibility),
            Self::ScheduleOrSendBroadcast(p) => Some(p.visibility),
            Self::CampaignSendOrSchedule(p) => Some(p.visibility),
            Self::Withdraw(_)
            | Self::Delete(_)
            | Self::RemoteDelete(_)
            | Self::Comment(_)
            | Self::MembershipSync(_)
            | Self::AnnouncementImport(_)
            | Self::EngagementRead(_)
            | Self::EngagementWrite(_)
            | Self::CatalogueImport(_)
            | Self::SourceMigration(_) => None,
        }
    }

    pub const fn notify_and_subscriber_email(&self) -> Option<(bool, bool)> {
        match self {
            Self::Create(p) | Self::Draft(p) | Self::Publish(p) => {
                Some((p.notify, p.subscriber_email))
            }
            Self::Schedule(p) => Some((p.notify, p.subscriber_email)),
            Self::Update(p) | Self::RemoteUpdate(p) => Some((p.notify, p.subscriber_email)),
            Self::Handoff(p) => Some((p.notify, p.subscriber_email)),
            Self::OrganizationPublish(p) => Some((p.notify, p.subscriber_email)),
            Self::NewsletterSend(p) => Some((p.notify, p.subscriber_email)),
            Self::DirectPost(p) => Some((p.notify, p.subscriber_email)),
            Self::ScheduleOrSendBroadcast(p) => Some((p.notify, p.subscriber_email)),
            Self::CampaignSendOrSchedule(p) => Some((p.notify, p.subscriber_email)),
            _ => None,
        }
    }

    pub fn organization_id(&self) -> Option<&OrganizationId> {
        match self {
            Self::OrganizationPublish(p) => Some(&p.organization_id),
            _ => None,
        }
    }

    pub fn scheduled_at(&self) -> Option<&IsoTimestamp> {
        match self {
            Self::Schedule(p) => Some(&p.scheduled_at),
            _ => None,
        }
    }

    pub fn remote_precondition(&self) -> Option<(&RemoteReceiptId, &str)> {
        match self {
            Self::Update(p) | Self::RemoteUpdate(p) => {
                Some((&p.remote_receipt_id, p.expected_remote_version.as_str()))
            }
            Self::Withdraw(p) => Some((&p.remote_receipt_id, p.expected_remote_version.as_str())),
            Self::Delete(p) | Self::RemoteDelete(p) => {
                Some((&p.remote_receipt_id, p.expected_remote_version.as_str()))
            }
            Self::EngagementWrite(p) => {
                Some((&p.remote_receipt_id, p.expected_remote_version.as_str()))
            }
            _ => None,
        }
    }

    pub fn explicit_confirmation_ok(&self) -> bool {
        match self {
            Self::Withdraw(p) => p.confirm_withdraw,
            Self::Delete(p) | Self::RemoteDelete(p) => p.confirm_delete,
            Self::Handoff(p) => p.rights_confirmed && p.creator_confirmed,
            Self::NewsletterSend(p) => p.confirm_delivery,
            Self::ScheduleOrSendBroadcast(p) => p.confirm_broadcast_delivery,
            Self::CampaignSendOrSchedule(p) => p.confirm_campaign_delivery,
            _ => true,
        }
    }
}
