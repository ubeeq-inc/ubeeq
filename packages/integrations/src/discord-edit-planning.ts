const validateLink = (value: unknown): void => {
  if (typeof value !== 'string' || value.length > 2000) throw Error('Use a public HTTP or HTTPS link.');
  const url = new URL(value);
  if (!['http:', 'https:'].includes(url.protocol) || url.username || url.password || /[\x00-\x1f\x7f]/.test(value)) throw Error('Use a public HTTP or HTTPS link.');
};

type EditableFile = { filename: string; size: number; image?: { filename?: string; sizeBytes: number } };

const mentions = {parse:[],users:[],roles:[],replied_user:false};

export function checkDiscordMessageEdit<File extends EditableFile>(input: any, current: any, files: ReadonlyMap<string, File>) {
  if (!input || typeof input.content !== 'string' || input.content.length > 2000 || !Array.isArray(input.embeds) || input.embeds.length > 10 || !Array.isArray(input.components) || input.components.length > 5) throw Error('Use message text up to 2,000 characters, up to ten embeds and up to five CTA rows.');
  let embedLength = 0;
  for (const embed of input.embeds) {
    if (!embed || typeof embed !== 'object') throw Error('Invalid Discord embed.');
    for (const [key, max] of [['title',256],['description',4096]] as const) if (embed[key] !== undefined) {
      if (typeof embed[key] !== 'string' || embed[key].length > max) throw Error(`Embed ${key} is too long.`); embedLength += embed[key].length;
    }
    if (embed.url) validateLink(embed.url);
    for (const key of ['image','thumbnail']) if (embed[key]?.url && !embed[key].url.startsWith('attachment://')) validateLink(embed[key].url);
    if (embed.fields !== undefined && (!Array.isArray(embed.fields) || embed.fields.length > 25)) throw Error('An embed supports up to 25 fields.');
    for (const field of embed.fields || []) {
      if (typeof field.name !== 'string' || !field.name || field.name.length > 256 || typeof field.value !== 'string' || !field.value || field.value.length > 1024) throw Error('Invalid embed field.');
      embedLength += field.name.length + field.value.length;
    }
    if (embed.author) { if (typeof embed.author.name !== 'string' || embed.author.name.length > 256) throw Error('Invalid embed author.'); embedLength += embed.author.name.length; if (embed.author.url) validateLink(embed.author.url); }
    if (embed.footer) { if (typeof embed.footer.text !== 'string' || embed.footer.text.length > 2048) throw Error('Invalid embed footer.'); embedLength += embed.footer.text.length; }
  }
  if (embedLength > 6000) throw Error('Keep the combined embed text within 6,000 characters.');
  for (const row of input.components) {
    if (row.type !== 1 || !Array.isArray(row.components) || row.components.length > 5) throw Error('Use up to five link buttons per CTA row.');
    for (const button of row.components) {
      if (button.type !== 2 || button.style !== 5 || typeof button.label !== 'string' || !button.label.trim() || button.label.length > 80) throw Error('Only labeled link buttons are supported.');
      validateLink(button.url);
    }
  }
  const attachments: any[] = [], uploads: File[] = [];
  if (!Array.isArray(input.attachments) || input.attachments.length > 10) throw Error('Choose up to ten attachments per message.');
  const seen = new Set<string>();
  for (const file of input.attachments) {
    if (!file || typeof file !== 'object' || typeof (file.assetId || file.id) !== 'string' || seen.has(file.assetId || file.id)) throw Error('Choose distinct attachments.');
    seen.add(file.assetId || file.id);
    if (file.description !== undefined && (typeof file.description !== 'string' || file.description.length > 1024)) throw Error('Attachment alt text must be within 1,024 characters.');
    if (file.assetId) {
      const source = files.get(file.assetId); if (!source) throw Error('Choose an available file from this Creator Identity.');
      const uploadName=source.image?.filename??source.filename;
      attachments.push({id:uploads.length,filename:file.is_spoiler?'SPOILER_'+uploadName.replace(/^SPOILER_/, ''):uploadName.replace(/^SPOILER_/, ''),description:file.description || ''}); uploads.push(source);
    } else {
      const source = current?.attachments?.find((row: any) => row.id === file.id);
      if (!source) throw Error('Only attachments already on this message can be retained.');
      attachments.push({id:source.id,filename:file.is_spoiler?'SPOILER_'+source.filename.replace(/^SPOILER_/, ''):source.filename.replace(/^SPOILER_/, ''),description:file.description || ''});
    }
  }
  if (uploads.reduce((total,file) => total+(file.image?.sizeBytes??file.size),0) > 24*1024*1024) throw Error('Keep new attachments within 24 MiB per message.');
  if (!input.content && !input.embeds.length && !attachments.length) throw Error('A Discord message cannot be empty.');
  return { payload:{ content:input.content, embeds:input.embeds, components:input.components, attachments, allowed_mentions:mentions, flags:input.suppressEmbeds?4:0 }, uploads };
}

export function planDiscordMessageEdits<File extends EditableFile & { mime: string }>(
  messageDrafts: readonly any[],
  context: {
    advanced: boolean; forum: boolean; hasPublication: boolean; canManagePins: boolean;
    messageIds: string[]; messages: readonly any[]; files: ReadonlyMap<string, File>;
  },
) {
  const { advanced, forum, hasPublication, canManagePins, messageIds, messages, files } = context;
    const targets: Array<string | undefined> = advanced ? messageDrafts.map(message=>message.id || undefined) : messageDrafts.map((_,index)=>messageIds[index]);
    if(targets.some(value=>value && !messageIds.includes(value)) || new Set(targets.filter(Boolean)).size!==targets.filter(Boolean).length)throw Error('Only messages from this publication can be edited.');
    if(forum && !targets.includes(messageIds[0]))throw Error('Keep the forum starter message. Edit its content instead of removing it.');
    const positions=targets.filter((value):value is string=>Boolean(value)).map(value=>messageIds.indexOf(value));
    if(positions.some((position,index)=>index>0&&position<positions[index-1]))throw Error('Discord cannot reorder existing messages. Reorder their content or attachments instead.');
    const planned = messageDrafts.map((message,index)=>checkDiscordMessageEdit(message,targets[index]?messages[messageIds.indexOf(targets[index]!)]:undefined,files));
    if(!advanced&&hasPublication&&planned.some((item,index)=>item.payload.attachments.length<(messages[index]?.attachments?.length??0)))throw Error('This generated edit would remove existing attachments. Use an explicit image replacement or edit individual messages to review removals.');
    if(forum&&(messageIds.some((messageId,index)=>!targets.includes(messageId)&&(messages[index]?.attachments?.length??0)>0)||planned.some((item,index)=>item.uploads.some(file=>file.mime.startsWith('image/'))||(messages[index]?.attachments??[]).some((attachment:any)=>!item.payload.attachments.some((file:any)=>file.id===attachment.id)))))throw Error('Image changes require a replacement forum post. Choose Replace forum post, or keep this post and accept the difference.');
    const pins=messageDrafts.map((message,index)=>message.pinned === undefined?Boolean(messages[index]?.pinned):Boolean(message.pinned));
    if(!canManagePins && pins.some((pinned,index)=>pinned!==Boolean(messages[index]?.pinned)))throw Error('Pinning or unpinning requires a bot connected to this Creator Identity with Discord Pin Messages permission.');
    return { targets, planned, pins };
}

const validDiscordId = (value: unknown): value is string => typeof value === 'string' && /^\d{15,22}$/.test(value);

export function validateDiscordThreadEdit(
  input: any,
  canEditThread: boolean,
  destination: { channelType?: number; forumRequiresTag?: boolean; forumTags?: readonly { id: string }[] },
) {
    if (input !== undefined) {
      if (!canEditThread) throw Error('Editing forum or thread details requires a linked bot with thread permissions.');
      if (typeof input.name !== 'string' || !input.name.trim() || input.name.length>100 || !Array.isArray(input.applied_tags) || input.applied_tags.length>5 || input.applied_tags.some((tag:unknown)=>!validDiscordId(tag))) throw Error('Use a thread title of up to 100 characters and up to five valid forum tags.');
      if (destination.channelType!==15 && input.applied_tags.length) throw Error('Tags require a forum destination.');
      if (destination.channelType===15 && input.applied_tags.some((tag:string)=>!destination.forumTags?.some(item=>item.id===tag))) throw Error('A selected forum tag is unavailable. Refresh connection permissions and tags.');
      if (destination.forumRequiresTag && !input.applied_tags.length) throw Error('This forum requires a tag.');
      if (![60,1440,4320,10080].includes(input.auto_archive_duration)) throw Error('Choose a supported thread archive duration.');
      return { name:input.name.trim(),applied_tags:input.applied_tags,archived:Boolean(input.archived),locked:Boolean(input.locked),auto_archive_duration:input.auto_archive_duration };
    }
}

type ReviewFile = EditableFile & {
  mime: string; assetId: string; workId: string; checksum: string;
  image?: EditableFile['image'] & { checksumSha256?: string; custom?: { sourceFileId: string } };
};
type ReviewTarget = { type: 'creator' | 'work' | 'asset'; id: string };

/** Bind the review to the available source revisions and the exact proposed upload identities. */
export async function prepareDiscordEditReview<File extends ReviewFile>(
  plan: ReturnType<typeof planDiscordMessageEdits<File>>,
  input: {
    creatorId: string; sourceWorkIds: readonly string[]; messageIds: readonly string[];
    thread: unknown; canEditThread: boolean; destination: Parameters<typeof validateDiscordThreadEdit>[2];
  },
  host: {
    getWork(id: string): Promise<{
      creatorId: string; revision: number; deletedAt?: string; archivedAt?: string;
    } | null | undefined>;
    requireAdmission(targets: ReviewTarget[]): Promise<unknown>;
    safetyAllows?(targets: ReviewTarget[]): Promise<boolean>;
  },
) {
  const { targets, planned, pins } = plan;
  const files = planned.flatMap(item => item.uploads);
  const sourceIds = new Set([...input.sourceWorkIds, ...files.map(file => file.workId).filter(Boolean)]);
  const sources = await Promise.all([...sourceIds].map(async workId => {
    const work = await host.getWork(workId);
    if (!work || work.creatorId !== input.creatorId || work.deletedAt || work.archivedAt) {
      throw Error('A source Work is unavailable.');
    }
    return { workId, revision: work.revision };
  }));
  const policyTargets: ReviewTarget[] = [
    { type: 'creator', id: input.creatorId },
    ...sources.map(work => ({ type: 'work' as const, id: work.workId })),
    ...files.flatMap(file => [
      { type: 'asset' as const, id: file.assetId },
      ...(file.image?.custom ? [{ type: 'asset' as const, id: file.image.custom.sourceFileId }] : []),
    ]),
  ];
  await host.requireAdmission(policyTargets);
  if (host.safetyAllows && !await host.safetyAllows(policyTargets)) {
    throw Error('This content is restricted from external publishing.');
  }
  const thread = validateDiscordThreadEdit(input.thread, input.canEditThread, input.destination);
  return {
    thread,
    sources,
    proposed: {
      messages: planned.map((item, index) => ({
        messageId: targets[index], pinned: pins[index], ...item.payload,
        uploads: item.uploads.map(file => ({
          assetId: file.assetId, filename: file.image?.filename ?? file.filename,
          bytes: file.image?.sizeBytes ?? file.size, checksum: file.image?.checksumSha256 ?? file.checksum,
        })),
      })),
      thread,
      addedMessages: targets.filter(value => !value).length,
      removedMessages: input.messageIds.filter(value => !targets.includes(value)).length,
    },
  };
}
