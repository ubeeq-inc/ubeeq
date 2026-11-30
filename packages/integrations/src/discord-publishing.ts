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
