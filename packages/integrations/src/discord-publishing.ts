import { discordRetryAfterSeconds } from './discord-read-requests.js';
import { resolveUserAgent, type HttpClientOptions } from './connector-credentials.js';

export interface DiscordEmbed {
  title?: string;
  description?: string;
  url?: string;
  color?: number;
  image?: { url: string };
  footer?: { text: string };
  timestamp?: string;
}

export interface DiscordMessagePayload {
  content?: string;
  embeds?: DiscordEmbed[];
}

export class DiscordWebhookClient {
  constructor(
    private readonly options?: HttpClientOptions,
    private readonly request: typeof fetch = fetch
  ) {}

  async sendWebhook(webhookUrl: string, payload: DiscordMessagePayload): Promise<{ id?: string }> {
    const url = new URL(webhookUrl);
    if (!['https:'].includes(url.protocol) || !['discord.com', 'discordapp.com'].includes(url.hostname)) {
      throw new Error('Invalid Discord webhook URL');
    }

    url.searchParams.set('wait', 'true');
    const res = await this.request(url.href, {
      method: 'POST',
      headers: {
        'Content-Type': 'application/json',
        'User-Agent': resolveUserAgent(this.options),
      },
      body: JSON.stringify(payload),
    });

    if (!res.ok) {
      throw new Error(`Discord webhook delivery failed with HTTP ${res.status}`);
    }

    const data = await res.json() as { id?: string };
    return { id: data.id };
  }
}

/** Canonicalize an incoming channel webhook before using its credential in a request. */
export function parseDiscordIncomingWebhookUrl(input: string): { url: string; id: string } {
  const parsed = new URL(input.trim());
  const match = /^\/api(?:\/v10)?\/webhooks\/(\d{15,22})\/([A-Za-z0-9_-]{30,200})$/.exec(parsed.pathname);
  if (parsed.protocol !== 'https:' || parsed.hostname !== 'discord.com' || parsed.port ||
      parsed.username || parsed.password || parsed.search || parsed.hash || !match) {
    throw new Error('Use a Discord channel webhook URL copied from Discord.');
  }
  const [, id, token] = match;
  return { url: 'https://discord.com/api/v10/webhooks/' + id + '/' + token, id };
}

export async function requestDiscordWebhook(
  url: string,
  init: RequestInit,
  transport: (url: string, init: RequestInit) => Promise<Response>,
  ApiError: new (status: number, message: string, retryAfter?: number, code?: number) => Error,
) {
  let response: Response;
  try {
    response = await transport(url, init);
  } catch {
    throw new Error('Discord webhook delivery could not be verified.');
  }
  if (response.status === 204 && response.ok) return undefined;

  const reader = response.body?.getReader();
  const decoder = new TextDecoder();
  let raw = '';
  let bytes = 0;
  if (reader) {
    try {
      while (true) {
        const chunk = await reader.read();
        if (chunk.done) break;
        bytes += chunk.value.byteLength;
        if (bytes > 1024 * 1024) {
          await reader.cancel();
          throw new Error('Discord webhook response could not be verified.');
        }
        raw += decoder.decode(chunk.value, { stream: true });
      }
      raw += decoder.decode();
    } finally {
      reader.releaseLock();
    }
  }
  let body: any;
  try {
    body = JSON.parse(raw);
  } catch {
    throw new Error('Discord webhook response could not be verified.');
  }
  if (!response.ok) {
    const retryAfter = discordRetryAfterSeconds(response, body ?? {});
    const code = Number.isSafeInteger(body?.code) ? body.code : undefined;
    throw new ApiError(response.status, 'Discord webhook request failed (' + response.status + ').', retryAfter, code);
  }
  return body;
}

export async function inspectIncomingDiscordWebhook(
  input: string, request: (url: string, init: RequestInit) => Promise<any>,
) {
  const parsed = parseDiscordIncomingWebhookUrl(input);
  const body = await request(parsed.url, { method: 'GET' });
  if (body?.type !== 1 || body.id !== parsed.id || typeof body.channel_id !== 'string' || !/^\d{15,22}$/.test(body.channel_id)) {
    throw new Error('Choose an incoming channel webhook.');
  }
  const avatarUrl = typeof body.avatar === 'string' && /^(?:a_)?[a-f0-9]{32}$/.test(body.avatar)
    ? 'https://cdn.discordapp.com/avatars/' + parsed.id + '/' + body.avatar + (body.avatar.startsWith('a_') ? '.gif' : '.png') + '?size=64'
    : undefined;
  return {
    ...parsed, avatarUrl, channelId: body.channel_id as string,
    guildId: typeof body.guild_id === 'string' ? body.guild_id : undefined,
    name: typeof body.name === 'string' ? body.name : 'Announcement webhook',
  };
}

type MessageUpload = { mime: string; filename: string; image?: { mimeType?: string; filename?: string } };

export function buildDiscordEditRequest(
  context: { channelId: string; parentChannelId: string; webhookUrl?: string },
  method: string, messageId: string | undefined,
  payload?: { attachments?: readonly { id: string | number; filename?: string }[] },
  files: Uint8Array[] = [], uploads: MessageUpload[] = [],
) {
  const message = messageId ? `/messages/${messageId}` : '';
  const path = context.webhookUrl
    ? `${context.webhookUrl}${message}?wait=true&with_components=true${context.channelId !== context.parentChannelId ? `&thread_id=${context.channelId}` : ''}`
    : `/channels/${context.channelId}/messages${messageId ? `/${messageId}` : ''}`;
  let body: FormData | string | undefined;
  if (files.length) {
    if (!payload?.attachments) throw Error('Discord uploads require reviewed attachments.');
    const form = new FormData();
    form.set('payload_json', JSON.stringify(payload));
    files.forEach((bytes, index) => {
      const upload = uploads[index];
      form.set(`files[${index}]`, new Blob([bytes as BlobPart], { type: upload.image?.mimeType ?? upload.mime }),
        payload.attachments!.find(attachment => attachment.id === index)?.filename || upload.image?.filename || upload.filename);
    });
    body = form;
  } else if (payload) {
    body = JSON.stringify(payload);
  }
  const init: RequestInit = {
    method,
    ...(payload && !files.length ? { headers: { 'content-type': 'application/json' } } : {}),
    ...(body ? { body } : {}),
  };
  return { path, init };
}

type DiscordDeliveryEmbed = { title: string; description?: string; url?: string; imageUrl?: string };

function discordDeliveryPayload(content: string, embed?: DiscordDeliveryEmbed) {
  return {
    content: content.slice(0, 2000),
    ...(embed ? { embeds: [{
      title: embed.title.slice(0, 256),
      description: embed.description?.slice(0, 4096),
      url: embed.url,
      ...(embed.imageUrl ? { image: { url: embed.imageUrl } } : {}),
    }] } : {}),
    allowed_mentions: { parse: [], users: [], roles: [], replied_user: false },
  };
}

export async function sendDiscordBotMessage(
  channelId: string, content: string, embed: DiscordDeliveryEmbed | undefined,
  botToken: string | undefined, request: (path: string, init: RequestInit) => Promise<Response>,
): Promise<{ id: string }> {
  if (!botToken) throw new Error('Discord is not configured');
  const response = await request('/channels/' + encodeURIComponent(channelId) + '/messages', {
    method: 'POST',
    headers: { authorization: 'Bot ' + botToken, 'content-type': 'application/json' },
    body: JSON.stringify(discordDeliveryPayload(content, embed)),
  });
  return response.json() as Promise<{ id: string }>;
}

export async function deliverDiscordWebhook(
  webhook: string,
  destination: { webhookUsername?: string; webhookAvatarUrl?: string },
  content: string,
  embed: DiscordDeliveryEmbed | undefined,
  request: (url: string, init: RequestInit) => Promise<{ id?: unknown } | undefined>,
) {
  const { url } = parseDiscordIncomingWebhookUrl(webhook);
  const message = discordDeliveryPayload(content, embed);
  const body = await request(url + '?wait=true', {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({
      content: message.content,
      ...(destination.webhookUsername ? { username: destination.webhookUsername } : {}),
      ...(destination.webhookAvatarUrl ? { avatar_url: destination.webhookAvatarUrl } : {}),
      embeds: message.embeds,
      allowed_mentions: message.allowed_mentions,
    }),
  });
  if (typeof body?.id !== 'string' || !/^\d{15,22}$/.test(body.id)) {
    throw new Error('Discord webhook delivery could not be verified.');
  }
  return { id: body.id };
}
