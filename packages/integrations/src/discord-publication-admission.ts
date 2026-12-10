type Publication = {
  sourceForumDeliveryId?: string;
  link?: string;
  mode: string;
  forum?: { destinationId: string; channelId: string; deliveryMethod: string; channelType?: number };
  summaryOnly?: boolean;
  collectionConnection?: unknown;
  works: readonly { workId: string; revision: number }[];
  batches: readonly { files: readonly {
    assetId: string;
    collectionCover?: { sourceWorkId?: string };
    image?: { custom?: { sourceFileId: string } };
  }[] }[];
  tags: readonly string[];
};
type PolicyTarget = { type: 'creator' | 'integration_connection' | 'work' | 'asset'; id: string };

type Destination = {
  communityInstallationId: string; discordBotConnectionId?: string;
  communityDestinationId: string; remoteChannelId: string; provider: string; creatorIdentityId: string;
  channelType?: number; deliveryMethod?: string; forumRequiresTag?: boolean; channelTypeVerified?: boolean;
  forumTags?: readonly { id: string }[];
};
type Subject = { tenantId: string; userId: string; creatorIdentityId: string };
type SafetyTarget = { type: 'creator' | 'user' | 'account' | 'work' | 'asset'; id: string };

export async function checkDiscordPublicationAdmission(
  subject: Subject, publication: Publication, destination: Destination,
  host: {
    getSource(id: string): Promise<(Subject & {
      status: string; remoteUrl?: string; discordPublication?: Pick<Publication, 'mode' | 'forum'>;
    }) | null | undefined>;
    actorAllowed(): Promise<boolean>;
    destinationAvailable(): Promise<boolean>;
    assertCollection(): Promise<unknown>;
    getWork(id: string): Promise<{
      creatorId: string; status: string; revision: number; deletedAt?: string; archivedAt?: string;
    } | null | undefined>;
    safetyAllows?(targets: SafetyTarget[]): Promise<boolean>;
    evaluate(targets: PolicyTarget[]): Promise<{ allowed: boolean; reason?: string }>;
    verifyWorkCustody?(workId: string, customIds: string[]): Promise<void>;
  },
) {
  if (publication.sourceForumDeliveryId) {
    const source = await host.getSource(publication.sourceForumDeliveryId);
    if (!source || source.tenantId !== subject.tenantId || source.creatorIdentityId !== subject.creatorIdentityId ||
        source.status !== 'sent' || source.remoteUrl !== publication.link ||
        source.discordPublication?.mode !== 'collection' || source.discordPublication?.forum?.channelType !== 15) {
      throw Error('The source Discord forum publication is no longer available for this preview.');
    }
  }
  if (!await host.actorAllowed() || destination.provider !== 'discord' || !await host.destinationAvailable() ||
      ![0, 5, 15].includes(destination.channelType ?? 0) || destination.creatorIdentityId !== subject.creatorIdentityId) {
    throw Error('Creator publishing access or the publishing destination is unavailable.');
  }
  if (publication.forum && (
    publication.forum.destinationId !== destination.communityDestinationId ||
    publication.forum.channelId !== destination.remoteChannelId ||
    publication.forum.deliveryMethod !== (destination.deliveryMethod || 'bot') ||
    (publication.forum.channelType ?? 15) !== (destination.channelType ?? 0)
  )) throw Error('The publishing destination changed. Prepare a new publication.');

  if (publication.summaryOnly || publication.collectionConnection) await host.assertCollection();
  for (const expected of publication.works) {
    const work = await host.getWork(expected.workId);
    if (!work || work.creatorId !== subject.creatorIdentityId || work.revision !== expected.revision ||
        work.deletedAt || work.archivedAt || ['deleted', 'archived'].includes(work.status)) {
      throw Error('Selected content changed. Prepare a new publication.');
    }
  }

  const allFiles = publication.batches.flatMap(batch => batch.files);
  const files = allFiles.filter(file => !file.collectionCover);
  const contentTargets = [
    ...allFiles.flatMap(file => file.collectionCover?.sourceWorkId
      ? [{ type: 'work' as const, id: file.collectionCover.sourceWorkId }] : []),
    ...publication.works.map(work => ({ type: 'work' as const, id: work.workId })),
    ...files.flatMap(file => [
      { type: 'asset' as const, id: file.assetId },
      ...(file.image?.custom ? [{ type: 'asset' as const, id: file.image.custom.sourceFileId }] : []),
    ]),
  ];
  const creator = { type: 'creator' as const, id: subject.creatorIdentityId };
  if (host.safetyAllows && !await host.safetyAllows([
    creator, { type: 'user', id: subject.userId }, { type: 'account', id: subject.userId }, ...contentTargets,
  ])) throw Error('This content is restricted from external publishing.');

  const policy = await host.evaluate([creator, ...[destination.communityInstallationId, destination.discordBotConnectionId, destination.communityDestinationId]
    .filter((id): id is string => Boolean(id)).map(id => ({ type: 'integration_connection' as const, id })), ...contentTargets]);
  if (!policy.allowed) throw Error(policy.reason || 'Content is not eligible for publishing.');
  if (host.verifyWorkCustody) {
    const customIds = files.flatMap(file => file.image?.custom ? [file.image.custom.sourceFileId] : []);
    for (const work of publication.works) await host.verifyWorkCustody(work.workId, customIds);
  }
  if (destination.channelType === 15 && destination.forumRequiresTag && !publication.tags.length) {
    throw Error('This forum requires a tag.');
  }
  if (destination.channelType === 15 && destination.channelTypeVerified &&
      publication.tags.some(id => !destination.forumTags?.some(tag => tag.id === id))) {
    throw Error('A selected forum tag is unavailable.');
  }
}
