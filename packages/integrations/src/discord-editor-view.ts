type Announcement = {
  title?: string; text?: string; primary?: { url: string; label: string };
  secondaryLinks?: readonly { label: string; url: string }[]; forumTags?: Record<string, string[]>;
  format?: string; sourceWorkIds?: string[]; sourceCollectionId?: string;
};

type DraftPublication = {
  title: string;
  link?: string;
  secondaryLinks?: { label: string; url: string }[];
  tags: string[];
  mode: string;
  works: readonly { workId: string }[];
  sourceCollectionId?: string;
  editIntent?: Record<string, any>;
  batches: readonly { files: readonly { collectionCover?: unknown; assetId: string; workId: string }[] }[];
};

export function buildDiscordEditorDraft(
  publication: DraftPublication | undefined,
  announcement: Announcement | undefined,
  destinationId: string,
  thread: any,
  messages: readonly any[],
  currentAssetId: (assetId: string, workId: string) => string,
  defaultPrimaryLabel: string,
) {
  const publishedAssetIds = publication?.batches.flatMap(batch => batch.files
    .filter(file => !file.collectionCover)
    .map(file => currentAssetId(file.assetId, file.workId))) ?? [];
  const savedIntent = { ...publication?.editIntent };
  delete savedIntent.refreshShareImages;
  delete savedIntent.refreshShareAssetIds;
  delete savedIntent.replaceImages;
  delete savedIntent.imageSizing;
  delete savedIntent.imageSizingByWork;

  return {
    title: publication?.title || announcement?.title || '',
    description: announcement?.text || savedIntent.description || '',
    link: publication?.link || announcement?.primary?.url || '',
    primaryLabel: announcement?.primary?.label || defaultPrimaryLabel,
    secondaryLinks: publication?.secondaryLinks || announcement?.secondaryLinks || [],
    tags: publication?.tags || announcement?.forumTags?.[destinationId] || [],
    mode: publication?.mode || 'announcement',
    format: announcement?.format || 'text_only',
    workIds: publication?.works.map(work => work.workId) || announcement?.sourceWorkIds || [],
    collectionId: publication?.sourceCollectionId || '',
    advanced: false,
    ...savedIntent,
    assetIds: [...new Set(publishedAssetIds)],
    replaceImages: false,
    imageSizing: 'inherit',
    imageSizingByWork: {},
    thread: thread && {
      name: thread.name,
      applied_tags: thread.applied_tags || [],
      archived: Boolean(thread.thread_metadata?.archived),
      locked: Boolean(thread.thread_metadata?.locked),
      auto_archive_duration: thread.thread_metadata?.auto_archive_duration,
    },
    messages: messages.map(message => ({
      id: message.id,
      content: message.content || '',
      embeds: message.embeds || [],
      components: message.components || [],
      pinned: Boolean(message.pinned),
      suppressEmbeds: Boolean(message.flags & 4),
      attachments: (message.attachments || []).map((file: any) => ({
        id: file.id,
        filename: file.filename,
        description: file.description || '',
        is_spoiler: Boolean(file.is_spoiler || file.filename?.startsWith('SPOILER_')),
      })),
    })),
  };
}

export function getDiscordEditorCapabilities(context: {
  publication?: { summaryOnly?: boolean };
  destination: { channelType?: number };
  row: { editOperation?: { state: string; unknownCreate?: boolean } };
  threadConfig?: unknown;
  managementConfig?: unknown;
}, replacementAvailable: boolean) {
  const { publication, destination, row } = context;
  const forum = destination.channelType === 15;
  return {
    forumPublication: Boolean(publication && forum),
    forumReplaceable: Boolean(publication && forum && context.threadConfig && replacementAvailable),
    canReplaceImages: Boolean(publication && !publication.summaryOnly && !forum),
    busy: row.editOperation?.state === 'applying' || Boolean(row.editOperation?.unknownCreate),
    threadEditable: Boolean(context.threadConfig),
    pinEditable: Boolean(context.managementConfig),
  };
}

export async function prepareDiscordEditorView<Work extends { workId: string }>(
  context: {
    works: readonly { work: Work }[];
    publication?: { works: readonly { workId: string; metadataRevision?: string }[] };
    announcement?: { sourceWorkIds?: string[] };
    draft: { title: string };
  },
  shareImageUpdates: boolean,
  host: {
    getEffectiveWork(work: Work): Promise<{
      title: string; description?: string; tags: string[]; destinationMetadataRevision?: string;
    }>;
    refreshDraft(): Promise<{ draft: object }>;
  },
) {
  const { publication } = context;
  const sourceId = publication?.works[0]?.workId || context.announcement?.sourceWorkIds?.[0];
  const work = context.works.find(item => item.work.workId === sourceId)?.work;
  const effectiveWork = work ? await host.getEffectiveWork(work) : undefined;

  if (shareImageUpdates) {
    const fresh = await host.refreshDraft();
    Object.assign(context.draft, fresh.draft);
  } else if (effectiveWork && publication?.works.length === 1 &&
      effectiveWork.destinationMetadataRevision !== publication.works[0].metadataRevision) {
    context.draft.title = effectiveWork.title;
  }

  return effectiveWork;
}
