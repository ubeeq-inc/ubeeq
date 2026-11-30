import { retainDiscordPublishedImages, buildDiscordEditMessageDrafts } from './discord-edit-images.js';
import { planDiscordMessageEdits, prepareDiscordEditReview } from './discord-edit-planning.js';

type EditFile = Parameters<typeof prepareDiscordEditReview>[0]['planned'][number]['uploads'][number];

type EditPublication<File extends EditFile> = Parameters<typeof retainDiscordPublishedImages<File>>[0] & {
  sourceForumDeliveryId?: string;
  threadId?: string;
  guildId?: string;
  layout?: string;
  forum?: unknown;
  tags: string[];
  works: { workId: string; revision: number }[];
};

type ReviewInput = Parameters<typeof prepareDiscordEditReview>[1];
type ReviewHost = Parameters<typeof prepareDiscordEditReview>[2];

export async function prepareDiscordEditorEdit<File extends EditFile, Publication extends EditPublication<File>>(
  ctx: {
    destination: ReviewInput['destination'] & { channelType?: number };
    publication?: Publication;
    row: { creatorIdentityId: string };
    announcement?: { sourceWorkIds?: string[] };
    works: ReadonlyArray<{ work: { workId: string }; assets: ReturnType<Parameters<typeof retainDiscordPublishedImages>[2]> }>;
    files: Map<string, File>;
    messages: any[];
    messageIds: string[];
    managementConfig?: unknown;
    threadConfig?: unknown;
    thread?: unknown;
  },
  raw: unknown,
  deps: Omit<ReviewHost, 'getWork'> & {
    getWork(id: string): Promise<(NonNullable<Awaited<ReturnType<ReviewHost['getWork']>>> & { workId: string }) | null | undefined>;
    refreshShareImages(ids: string[] | undefined): Promise<{ draft: any; files: Map<string, File> }>;
    snapshot(draft: Record<string, unknown>): Promise<Publication>;
    admit(publication: Publication): Promise<void>;
    actorAllowed(): Promise<boolean>;
    renderAnnouncement(draft: any): Promise<{ announcement: any; rendered: any }>;
  },
  fingerprint: (value: unknown) => string,
) {
  let draft = JSON.parse(JSON.stringify(raw || {}));
  if (ctx.destination.channelType === 15 && (draft.replaceImages === true || draft.refreshShareImages === true)) {
    throw Error('Replace the forum post to update its images, or keep the current post and accept the difference.');
  }
  if (draft.refreshShareImages === true) {
    const fresh = await deps.refreshShareImages(draft.refreshShareAssetIds);
    if (fingerprint(draft) !== fingerprint(fresh.draft)) {
      throw Error('Share image updates cannot change message content or unrelated attachments. Reload the review.');
    }
    draft = fresh.draft;
    for (const [id, file] of fresh.files) ctx.files.set(id, file);
  }
  if (Buffer.byteLength(JSON.stringify(draft)) > 300000) throw Error('The edited publication is too large.');
  let publication: Publication | undefined, announcement: any, messageDrafts: any[];
  if (draft.advanced) {
    if (draft.replaceImages === true) throw Error('Use the generated content fields to replace images from the current selection.');
    if (!Array.isArray(draft.messages) || !draft.messages.length || draft.messages.length > 200) throw Error('Provide between 1 and 200 messages.');
    messageDrafts = draft.messages;
  } else if (ctx.publication) {
    publication = await deps.snapshot({
      ...draft, tags: draft.thread?.applied_tags || draft.tags,
      editSelection: true, sourceForumDeliveryId: ctx.publication.sourceForumDeliveryId,
    });
    publication = {
      ...publication,
      batches: publication.batches.map(batch => ({ ...batch, files: [...batch.files] })),
      threadId: ctx.publication.threadId, guildId: ctx.publication.guildId,
      layout: ctx.publication.layout, forum: ctx.publication.forum,
    };
    if (draft.replaceImages !== true) {
      retainDiscordPublishedImages(publication, ctx.publication, workId =>
        ctx.works.find(item => item.work.workId === workId)?.assets ?? [],
      );
    }
    await deps.admit(publication);
    for (const file of publication.batches.flatMap(batch => batch.files)) ctx.files.set(file.assetId, file);
    messageDrafts = buildDiscordEditMessageDrafts(publication, ctx.publication, ctx.messages, draft.replaceImages === true);
  } else {
    const prepared = await deps.renderAnnouncement(draft);
    announcement = prepared.announcement;
    const rendered = prepared.rendered;
    messageDrafts = [{
      content: rendered.content || '',
      embeds: rendered.embeds || [],
      components: rendered.components || [],
      suppressEmbeds: Boolean(rendered.flags & 4),
      attachments: ctx.messages[0].attachments?.map((file: any) => ({
        id: file.id,
        description: file.description || '',
        is_spoiler: Boolean(file.is_spoiler || file.filename?.startsWith('SPOILER_')),
      })) || [],
    }];
  }
  if (!await deps.actorAllowed()) throw Error('Creator publishing access changed.');
  // Even advanced message editing retains the original source admission checks.
  if (!publication && ctx.publication) {
    const works = await Promise.all(ctx.publication.works.map(async source => {
      const work = await deps.getWork(source.workId);
      if (!work) throw Error('A source Work is unavailable.');
      return { workId: work.workId, revision: work.revision };
    }));
    const validation = {
      ...ctx.publication, tags: draft.thread?.applied_tags || draft.tags || ctx.publication.tags, works,
    };
    await deps.admit(validation);
  }
  const { targets, planned, pins } = planDiscordMessageEdits(messageDrafts, {
    advanced: Boolean(draft.advanced), forum: ctx.destination.channelType === 15,
    hasPublication: Boolean(ctx.publication), canManagePins: Boolean(ctx.managementConfig),
    messageIds: ctx.messageIds, messages: ctx.messages, files: ctx.files,
  });
  const review = await prepareDiscordEditReview({ targets, planned, pins }, {
    creatorId: ctx.row.creatorIdentityId,
    sourceWorkIds: publication?.works.map(work => work.workId) || ctx.publication?.works.map(work => work.workId) ||
      ctx.announcement?.sourceWorkIds || [],
    messageIds: ctx.messageIds, thread: draft.thread,
    canEditThread: Boolean(ctx.threadConfig && ctx.thread), destination: ctx.destination,
  }, deps);
  return { draft, publication, announcement, planned, targets, pins, ...review };
}

export function findDiscordEditPreflightConflict(
  context: {
    row: { editOperation?: { state: string; unknownCreate?: boolean }; forumReplacement?: unknown };
    publication?: { batches: ReadonlyArray<{ remoteSnapshot?: unknown }> };
    remote: { messages: readonly unknown[] };
  },
  localReviewVerified: boolean,
  fingerprint: (value: unknown) => string,
) {
  const operation = context.row.editOperation;
  if (operation?.state === 'applying' || operation?.unknownCreate) {
    return 'An edit is in progress or an interrupted message creation needs reconciliation. Check Discord before continuing.';
  }
  if (context.row.forumReplacement) {
    throw Error('This forum post has a replacement reserved. Resume the replacement from publishing history.');
  }
  if (localReviewVerified && context.publication?.batches.some((batch, index) =>
    !batch.remoteSnapshot || fingerprint(batch.remoteSnapshot) !== fingerprint(context.remote.messages[index]),
  )) {
    return 'The Discord messages differ from their saved publication record. Open the full editor to review the remote changes.';
  }
}

export function reviewDiscordEditorEdit(
  context: { row: unknown; remote: unknown },
  prepared: { sources: unknown; proposed: unknown; draft: unknown },
  fingerprint: (value: unknown) => string,
) {
  const { remote, row } = context;
  const { proposed, draft, sources } = prepared;
  const remoteHash = fingerprint(remote);
  return { remote, proposed, remoteHash, fingerprint: fingerprint({ local: { row, sources }, remoteHash, proposed, draft }) };
}

export function isDiscordEditorEditConfirmed(
  review: { fingerprint: string },
  confirmation: { confirmed?: unknown; fingerprint?: unknown } | undefined,
  localReviewVerified: boolean,
) {
  return confirmation?.confirmed === true && (localReviewVerified || confirmation.fingerprint === review.fingerprint);
}
