type ForumFile = { assetId: string; workId: string; checksum: string; collectionCover?: unknown };
type ForumWork = { workId: string; revision: number; metadataRevision?: string };
type ForumPublication<File> = {
  mode: string; title: string; link?: string; secondaryLinks?: { label: string; url: string }[];
  tags: string[]; sourceCollectionId?: string; sourceCollectionRevision?: number;
  works: ForumWork[]; retainedSourceWorks?: ForumWork[]; retainedSourceCollectionRevision?: number;
  batches: { text: string; status: 'queued' | 'sending' | 'sent'; files: File[] }[];
  threadId?: string; guildId?: string; review?: unknown;
};

type Row = { editOperation?: { state: string; unknownCreate?: boolean }; forumReplacement?: unknown; remoteUrl?: string };
type Asset = { replacedByAssetId?: string; deletedAt?: string; checksumSha256?: string };

export async function prepareDiscordForumReview<File extends ForumFile, Publication extends ForumPublication<File>>(
  context: {
    row: Row; publication?: Publication; draft: object; remote: unknown;
    channelType?: number; canReplace: boolean;
  },
  choice: string,
  draft: Record<string, unknown> | undefined,
  host: {
    sourceSignature(): Promise<string>;
    snapshot(input: Record<string, unknown>): Promise<Publication>;
    refreshShareFiles(ids: unknown): Promise<ReadonlyMap<string, File>>;
    getAsset(workId: string, assetId: string): Asset | undefined;
    bind(publication: Publication, input: Record<string, unknown>): void;
    admit(publication: Publication): Promise<void>;
    describeAction(action: 'accept' | 'archive' | 'delete'): string;
  },
  fingerprint: (value: unknown) => string,
) {
  const { row, publication: previous } = context;
  if (!previous || !['replace', 'accept'].includes(choice) || choice === 'replace' && context.channelType !== 15) {
    throw Error('Choose an existing Discord publication; whole-post replacement requires a forum.');
  }
  if (row.editOperation?.state === 'applying' || row.editOperation?.unknownCreate) throw Error('Reconcile the previous edit before continuing.');
  if (row.forumReplacement && choice === 'accept') {
    throw Error('A replacement is already reserved. Resume it before accepting a difference.');
  }
  const signature = await host.sourceSignature();
  const cleanup: 'delete' | 'archive' = draft?.deletePreviousPost === true ? 'delete' : 'archive';
  let publication: Publication | undefined;
  let replacementDraft: Record<string, unknown> | undefined;
  if (choice === 'replace') {
    if (!context.canReplace) throw Error('Connect a bot with thread management permission before replacing this post.');
    replacementDraft = {
      ...context.draft, ...draft, mode: previous.mode, collectionId: previous.sourceCollectionId,
      advanced: false, editSelection: false, replaceImages: true, refreshShareImages: false, sourceForumDeliveryId: undefined,
    };
    publication = await host.snapshot(replacementDraft);
    if (draft?.refreshShareImages === true) {
      const files = await host.refreshShareFiles(draft.refreshShareAssetIds);
      // Keep the previous text baseline so this image-only operation cannot clear metadata drift.
      publication = {
        ...publication, title: previous.title, link: previous.link, secondaryLinks: previous.secondaryLinks, tags: previous.tags,
        retainedSourceWorks: previous.retainedSourceWorks ?? previous.works,
        retainedSourceCollectionRevision: previous.retainedSourceCollectionRevision ?? previous.sourceCollectionRevision,
        batches: previous.batches.map(batch => ({
          text: batch.text, status: 'queued', files: batch.files.map(file => files.get(file.assetId) ?? file),
        })),
      };
      for (const file of publication.batches.flatMap(batch => batch.files)) {
        if (file.collectionCover) continue;
        const asset = host.getAsset(file.workId, file.assetId);
        if (!asset || asset.replacedByAssetId || asset.deletedAt || asset.checksumSha256 !== file.checksum) {
          throw Error('A recorded source image was replaced. Open the regular forum editor to review a full replacement with current images instead.');
        }
      }
    }
    delete publication.threadId;
    delete publication.guildId;
    delete publication.review;
    host.bind(publication, { ...replacementDraft, layout: 'forum' });
    await host.admit(publication);
  }

  const proposed = choice === 'replace' ? {
    action: host.describeAction(cleanup),
    previousUrl: row.remoteUrl, publication,
  } : {
    action: host.describeAction('accept'),
    previousUrl: row.remoteUrl, signature,
  };
  const local = { row: { ...row, forumReplacement: undefined, editRevision: undefined, updatedAt: undefined }, signature };
  const remoteHash = fingerprint(context.remote);
  const review = {
    remote: context.remote, proposed, remoteHash,
    fingerprint: fingerprint({ local, remoteHash, proposed, draft }),
  };
  return { review, proposed, signature, cleanup, publication, replacementDraft };
}
