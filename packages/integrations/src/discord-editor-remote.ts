type DiscordEditorPublication = {
  threadId?: string;
  title?: string;
  tags?: readonly string[];
  batches: readonly {
    messageId?: string;
    text?: string;
    remoteSnapshot?: { content?: string; attachments?: readonly unknown[] };
  }[];
};

export async function loadDiscordEditorMessages<Message extends { id: string }>(
  row: {
    remoteMessageId?: string;
    editOperation?: { state: string; remoteMessageIds?: readonly string[] };
  },
  publication: DiscordEditorPublication | undefined,
  channelId: string,
  savedOnly: boolean,
  readMessage: (id: string) => Promise<Message>,
  isMissing: (error: unknown) => boolean,
) {
  const operation = row.editOperation;
  const ids = operation?.state !== 'complete' && operation?.remoteMessageIds
    ? operation.remoteMessageIds
    : publication ? publication.batches.map(batch => batch.messageId) : [row.remoteMessageId];
  if (!ids.length || ids.some(value => typeof value !== 'string' || !/^\d{15,22}$/.test(value)) || new Set(ids).size !== ids.length) {
    throw Error('The delivery has invalid message identifiers.');
  }

  const messages = [];
  for (const messageId of ids as readonly string[]) {
    if (savedOnly) {
      const batch = publication?.batches.find(batch => batch.messageId === messageId);
      messages.push({
        ...batch?.remoteSnapshot,
        id: messageId,
        channel_id: channelId,
        content: batch?.remoteSnapshot?.content ?? batch?.text ?? '',
        attachments: batch?.remoteSnapshot?.attachments ?? [],
      });
    } else {
      try {
        messages.push(await readMessage(messageId));
      } catch (error) {
        if (!operation || !isMissing(error)) throw error;
      }
    }
  }

  if (!messages.length) throw Error('No messages remain in this publication. Create a new publication.');
  return { messages, messageIds: messages.map(message => message.id) };
}

const isDiscordId = (value: unknown): value is string => typeof value === 'string' && /^\d{15,22}$/.test(value);

export async function loadDiscordEditorRemote<Config>(
  row: {
    remoteChannelId?: string;
    remoteThreadId?: string;
    remoteMessageId?: string;
    editOperation?: { state: string; remoteMessageIds?: readonly string[] };
  },
  publication: DiscordEditorPublication | undefined,
  destination: { remoteChannelId?: string; remoteGuildId?: string },
  sender: Config,
  savedOnly: boolean,
  deps: {
    getWebhook(): { url: string; id: string } | undefined;
    getManagementConfig(): Promise<Config | undefined>;
    botGet(config: Config, path: string): Promise<any>;
    webhookGet(url: string): Promise<any>;
    isMissing(error: unknown): boolean;
  },
) {
  const channelId = publication?.threadId || row.remoteChannelId || destination.remoteChannelId;
  if (!isDiscordId(channelId)) throw Error('The delivery has no valid Discord channel identifier.');

  const webhook = deps.getWebhook();
  const self = webhook || savedOnly ? null : await deps.botGet(sender, '/users/@me');
  const readMessage = async (messageId: string) => {
    if (!isDiscordId(messageId)) throw Error('Invalid remote message identifier.');
    const threadQuery = channelId !== destination.remoteChannelId ? `?thread_id=${channelId}` : '';
    const body = webhook
      ? await deps.webhookGet(`${webhook.url}/messages/${messageId}${threadQuery}`)
      : await deps.botGet(sender, `/channels/${channelId}/messages/${messageId}`);
    const authorMatches = webhook ? body.webhook_id === webhook.id : body.author?.id === self?.id;
    if (body.id !== messageId || body.channel_id !== channelId || !authorMatches) {
      throw Error('This connection did not author the selected Discord message. Reconnect the original bot or webhook.');
    }
    return body;
  };
  const managementConfig = webhook ? await deps.getManagementConfig() : sender;
  const messages = await loadDiscordEditorMessages(row, publication, channelId, savedOnly, readMessage, deps.isMissing);

  let threadConfig: Config | undefined;
  let thread: any;
  if (publication?.threadId || row.remoteThreadId) {
    threadConfig = webhook ? await deps.getManagementConfig() : sender;
    if (savedOnly) {
      thread = {
        id: channelId, parent_id: destination.remoteChannelId, guild_id: destination.remoteGuildId,
        name: publication?.title, applied_tags: publication?.tags ?? [],
        thread_metadata: { archived: false, locked: false, auto_archive_duration: 1440 },
      };
    } else if (threadConfig) {
      thread = await deps.botGet(threadConfig, `/channels/${channelId}`);
      if (thread.id !== channelId || thread.parent_id !== destination.remoteChannelId ||
          (destination.remoteGuildId && thread.guild_id !== destination.remoteGuildId)) {
        throw Error('The thread no longer belongs to the selected destination.');
      }
    }
  }
  return { channelId, webhook, readMessage, ...messages, managementConfig, threadConfig, thread };
}

/** Candidates come from the host's Creator-scoped destination list. */
export function findDiscordManagementDestination<Destination extends {
  provider: string;
  deliveryMethod?: string;
  remoteGuildId?: string;
  status: string;
}>(destinations: readonly Destination[], guildId: string | undefined) {
  return destinations.find(destination =>
    destination.provider === 'discord' && destination.deliveryMethod !== 'webhook' &&
    destination.remoteGuildId === guildId && destination.status === 'active',
  );
}
