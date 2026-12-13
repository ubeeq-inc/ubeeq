type SavedWork = { workId: string; revision: number };
type SavedFile = { assetId: string; workId: string; checksum: string; collectionCover?: unknown };
type LocalPublication = {
  title: string;
  sourceCollectionId?: string;
  sourceCollectionRevision?: number;
  retainedSourceCollectionRevision?: number;
  works: readonly SavedWork[];
  retainedSourceWorks?: readonly SavedWork[];
  batches: readonly { files: readonly SavedFile[] }[];
};

export type DiscordLocalReviewChange =
  | { kind: 'attachments' | 'works'; count: number }
  | { kind: 'membership'; added: number; removed: number }
  | { kind: 'title'; previous: string; current: string }
  | { kind: 'metadata' | 'settings' };

type Collection = {
  collectionId: string;
  title: string;
  description?: string;
  metadataRevision?: number;
  revision?: number;
};

export async function prepareDiscordLocalReview<Work extends { workId: string; revision: number }, Draft extends { description?: string }>(
  ctx: {
    publication?: LocalPublication;
    row: {
      communityDeliveryId: string;
      editOperation?: { state: string; unknownCreate?: boolean };
      forumReplacement?: { deliveryId: string; fingerprint: string };
    };
    destination: { channelType?: number };
    draft: Draft;
    works: ReadonlyArray<{ work: Work; assets: ReadonlyArray<{
      assetId: string; replacedByAssetId?: string; deletedAt?: string; checksumSha256?: string;
    }> }>;
  },
  input: { choice: string; cleanup?: string; confirmed?: boolean; requestId?: string; fingerprint?: string },
  deps: {
    sourceSignature(): Promise<string>;
    getCollection(id: string): Promise<Collection | undefined>;
    getCollectionWorkIds(id: string): Promise<string[]>;
    getEffectiveMetadata(work: Work): Promise<{ title: string; description?: string }>;
  },
  hash: (value: unknown) => string,
) {
  const p = ctx.publication;
  if (!p) throw Error('This delivery has no saved publication record. Use the full editor.');
  const { choice } = input;
  const reservation = ctx.row.forumReplacement;
  const resuming = choice === 'replace' && input.confirmed === true &&
    reservation?.deliveryId === input.requestId && reservation?.fingerprint === input.fingerprint;
  if (ctx.row.editOperation?.state === 'applying' || ctx.row.editOperation?.unknownCreate || (reservation && !resuming)) {
    throw Error('An edit or replacement is already in progress. Use publishing history to check it.');
  }
  if (choice !== 'replace' && choice !== 'accept') throw Error('Choose ignore or replace.');

  const signature = await deps.sourceSignature();
  const collection = p.sourceCollectionId ? await deps.getCollection(p.sourceCollectionId) : undefined;
  const source = p.retainedSourceWorks ?? p.works;
  const currentIds = collection ? await deps.getCollectionWorkIds(collection.collectionId) : p.works.map(work => work.workId);
  const changes: DiscordLocalReviewChange[] = [];
  const previousFiles = p.batches.flatMap(batch => batch.files).filter(file => !file.collectionCover);
  const changedFiles = previousFiles.filter(file => {
    const asset = ctx.works.find(item => item.work.workId === file.workId)?.assets.find(asset => asset.assetId === file.assetId);
    return !asset || asset.replacedByAssetId || asset.deletedAt || asset.checksumSha256 !== file.checksum;
  }).length;
  if (changedFiles) changes.push({ kind: 'attachments', count: changedFiles });
  const changedWorks = source.filter(old => ctx.works.find(item => item.work.workId === old.workId)?.work.revision !== old.revision).length;
  if (changedWorks) changes.push({ kind: 'works', count: changedWorks });
  const added = currentIds.filter(workId => !source.some(old => old.workId === workId)).length;
  const removed = source.filter(old => !currentIds.includes(old.workId)).length;
  if (added || removed) changes.push({ kind: 'membership', added, removed });

  const effective = ctx.works.length === 1 ? await deps.getEffectiveMetadata(ctx.works[0].work) : undefined;
  const draft = {
    ...ctx.draft,
    title: collection?.title ?? effective?.title ?? p.title,
    description: collection?.description ?? effective?.description ?? ctx.draft.description,
    workIds: currentIds,
    assetIds: [],
    replaceImages: true,
    advanced: false,
    deletePreviousPost: input.cleanup === 'delete',
  };
  if (draft.title !== p.title) changes.push({ kind: 'title', previous: p.title, current: draft.title });
  if (collection && (p.retainedSourceCollectionRevision ?? p.sourceCollectionRevision) !== (collection.metadataRevision ?? collection.revision ?? 0)) {
    changes.push({ kind: 'metadata' });
  }
  if (!changes.length) changes.push({ kind: 'settings' });
  const fingerprint = hash({ delivery: ctx.row.communityDeliveryId, publication: p, source: signature, choice, destination: ctx.destination, draft });
  return { choice, draft, fingerprint, changes, forum: ctx.destination.channelType === 15 };
}

type LocalReview = Awaited<ReturnType<typeof prepareDiscordLocalReview>>;

export function resolveDiscordLocalReviewAction(
  review: Pick<LocalReview, 'fingerprint' | 'choice' | 'forum'>,
  confirmed: unknown,
  fingerprint: unknown,
) {
  if (confirmed !== true || fingerprint !== review.fingerprint) {
    return { error: 'The local changes or connection changed. Review this Discord action again.' } as const;
  }
  return { action: review.choice === 'accept' || review.forum ? 'forum' : 'edit' } as const;
}
