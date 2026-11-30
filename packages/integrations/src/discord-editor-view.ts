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
