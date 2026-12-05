import type { RetainedCreatorContent } from './retained-creator-content.js';

type Publication = RetainedCreatorContent.Publication;

type DiscordPublicationStore = {
  getPublication(tenantId: string, publicationId: string): Promise<Publication | null>;
  upsertPublication(publication: Publication): Promise<void>;
};

type DiscordIndexSnapshot = {
  works: readonly { workId: string; revision: number }[];
  threadId?: string;
  mode: 'previews' | 'collection';
};

export async function indexDiscordEditReceipt(
  store: DiscordPublicationStore,
  context: {
    tenantId: string; creatorId: string; deliveryId: string; destinationId: string;
    previousPublication?: Pick<DiscordIndexSnapshot, 'works'>;
    receipt: { discordPublication?: DiscordIndexSnapshot; remoteUrl?: string; createdAt: string; updatedAt: string };
    messages: readonly { id: string }[];
  },
) {
  const { tenantId, creatorId, deliveryId, destinationId, previousPublication, receipt, messages } = context;
  const { discordPublication: publication, remoteUrl, updatedAt } = receipt;
  if (!publication) return;
  try {
    for (const work of publication.works) {
      const publicationId = `discord:${deliveryId}:${work.workId}`;
      const previous = await store.getPublication(tenantId, publicationId);
      await store.upsertPublication({
        ...previous, publicationId, tenantId, creatorId, workId: work.workId, destination: 'discord',
        integrationAccountId: destinationId, status: 'live', visibility: 'private',
        remoteId: publication.threadId || messages[0].id, remoteUrl,
        sync: { ...previous?.sync, status: 'in_sync', localRevision: work.revision, lastSuccessfulAt: updatedAt },
        providerData: {
          ...previous?.providerData, mode: publication.mode, communityDeliveryId: deliveryId,
          batchMessageIds: messages.map(message => message.id),
        },
        createdAt: previous?.createdAt || receipt.createdAt, updatedAt,
      });
    }
    for (const work of previousPublication?.works || []) {
      if (publication.works.some(source => source.workId === work.workId)) continue;
      const previous = await store.getPublication(tenantId, `discord:${deliveryId}:${work.workId}`);
      if (previous) await store.upsertPublication({ ...previous, status: 'removed', updatedAt });
    }
  } catch {
    return 'Discord edits were verified and saved, but the Work publication index needs refreshing.';
  }
}

export async function retireSupersededDiscordPublications(
  store: DiscordPublicationStore,
  tenantId: string,
  previous: { communityDeliveryId: string; discordPublication?: { works: readonly { workId: string }[] } },
  replacementId: string,
) {
  for (const source of previous.discordPublication?.works ?? []) {
    const publication = await store.getPublication(tenantId, `discord:${previous.communityDeliveryId}:${source.workId}`);
    if (!publication || publication.status === 'removed') continue;
    await store.upsertPublication({
      ...publication, status: 'removed',
      providerData: { ...publication.providerData, supersededBy: replacementId },
      updatedAt: new Date().toISOString(),
    });
  }
}
