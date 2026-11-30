import { discordMessageSnapshot } from './discord-snapshots.js';

type Batch = {
  text: string;
  files: readonly { filename: string; mime: string; image?: { filename?: string; mimeType?: string } }[];
};
type BatchPublication = {
  threadId?: string;
  sourceForumDeliveryId?: string;
  link?: string;
  secondaryLinks?: readonly { label: string; url: string }[];
  title: string;
  tags: readonly string[];
  batches: readonly Batch[];
};
type BatchDestination = {
  remoteChannelId: string;
  channelType?: number;
  deliveryMethod?: 'bot' | 'webhook';
  webhookUsername?: string;
  webhookAvatarUrl?: string;
};
type Embed = { title?: string; description?: string; url?: string; image?: { url: string }; color?: number };
type DispatchTransport = {
  webhookUrl(): string;
  post(path: string, form: FormData): Promise<{ id?: unknown; channel_id?: unknown; message?: { id?: unknown } }>;
};
const validId = (value: unknown): value is string => typeof value === 'string' && /^\d{15,22}$/.test(value);

export async function dispatchDiscordPublicationBatch(
  destination: BatchDestination, publication: BatchPublication, batch: Batch,
  bytes: Uint8Array[], transport: DispatchTransport, testEmbeds?: Embed[],
) {
  const forum = destination.channelType === 15;
  const first = forum && !publication.threadId;
  const webhook = destination.deliveryMethod === 'webhook';
  const links = [
    ...(publication.link ? [{
      label: publication.sourceForumDeliveryId ? 'View collection on Discord' : 'View full content',
      url: publication.link,
    }] : []),
    ...(publication.secondaryLinks || []),
  ];
  const components = batch === publication.batches[0] && links.length
    ? [{ type: 1, components: links.map(link => ({ type: 2, style: 5, label: link.label, url: link.url })) }]
    : undefined;
  const message = {
    ...(components ? { components } : {}),
    content: batch.text || undefined,
    allowed_mentions: { parse: [], users: [], roles: [], replied_user: false },
    attachments: batch.files.map((file, id) => ({ id, filename: file.image?.filename ?? file.filename })),
    ...(testEmbeds ? { embeds: testEmbeds } : {}),
  };

  let path: string;
  let payload: object;
  if (webhook) {
    payload = {
      ...message,
      ...(first ? { thread_name: publication.title, applied_tags: publication.tags } : {}),
      ...(destination.webhookUsername ? { username: destination.webhookUsername } : {}),
      ...(destination.webhookAvatarUrl ? { avatar_url: destination.webhookAvatarUrl } : {}),
    };
    path = `${transport.webhookUrl()}?wait=true${components ? '&with_components=true' : ''}${publication.threadId ? `&thread_id=${publication.threadId}` : ''}`;
  } else {
    path = first ? `/channels/${destination.remoteChannelId}/threads`
      : `/channels/${publication.threadId || destination.remoteChannelId}/messages`;
    payload = first ? { name: publication.title, applied_tags: publication.tags, message } : message;
  }
  const form = new FormData();
  form.set('payload_json', JSON.stringify(payload));
  bytes.forEach((data, id) => {
    const file = batch.files[id];
    form.set(`files[${id}]`, new Blob([data as BlobPart], {
      type: file.image?.mimeType ?? file.mime,
    }), file.image?.filename ?? file.filename);
  });

  const body = await transport.post(path, form);
  const channelId = webhook || !first ? body.channel_id : body.id;
  const messageId = !webhook && first ? body.message?.id : body.id;
  if (!validId(channelId) || !validId(messageId) ||
      (first ? channelId === destination.remoteChannelId : channelId !== (publication.threadId || destination.remoteChannelId))) {
    throw Error('Discord delivery could not be verified. Check Discord before publishing again.');
  }
  const threadId = forum || publication.threadId ? channelId : undefined;
  const remote = !webhook && first ? body.message : body;
  return { threadId, messageId, remoteSnapshot: discordMessageSnapshot(remote) };
}

type LayoutPublication = {
  sourceForumDeliveryId?: string;
  forum?: { destinationId: string; channelId: string; deliveryMethod: 'bot' | 'webhook'; channelType?: number };
  layout?: 'forum' | 'channel' | 'existing_thread' | 'new_thread';
  tags: readonly string[];
  threadId?: string;
};
type LayoutDestination = {
  communityDestinationId: string; remoteChannelId: string; channelType?: number; deliveryMethod?: 'bot' | 'webhook';
};

export function bindDiscordPublicationDestination(publication: LayoutPublication, destination: LayoutDestination, input: { layout?: LayoutPublication['layout']; threadId?: unknown }, config: { discordBotToken?: string }) {
  const type=destination.channelType??0;
  if(publication.sourceForumDeliveryId&&(type===15||(input.layout&&input.layout!=='channel')))throw Error('Choose a text or announcement channel for the four-image preview.');
  publication.forum={destinationId:destination.communityDestinationId,channelId:destination.remoteChannelId,deliveryMethod:destination.deliveryMethod||'bot',channelType:type};
  publication.layout=type===15?'forum':input.layout||'channel';
  if(!['forum','channel','existing_thread','new_thread'].includes(publication.layout!))throw Error('Choose a supported publishing layout.');
  if(type!==15&&publication.layout==='forum')throw Error('Choose a forum destination for forum posts.');
  if(type!==15&&publication.tags.length)throw Error('Forum tags only apply to forum destinations.');
  if(publication.layout==='existing_thread') {
    if(!validId(input.threadId)||input.threadId===destination.remoteChannelId)throw Error('Enter a valid existing Discord thread ID.');
    publication.threadId=input.threadId;
  }
  if(publication.layout==='new_thread'&&(type!==0||!config.discordBotToken))throw Error('Creating a text-channel thread requires the configured Discord bot. You can publish directly or choose an existing thread.');
}
