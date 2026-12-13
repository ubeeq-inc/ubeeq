type Batch<File> = {
  status: 'queued' | 'sending' | 'sent'; files: File[]; attempts?: number;
  messageId?: string; remoteSnapshot?: Record<string, unknown>;
};
type Snapshot<Batch> = {
  batches: Batch[]; layout?: string; threadId?: string; guildId?: string; title: string;
};
type DeliveryState<Snapshot> = {
  communityDeliveryId: string; communityDestinationId: string; creatorIdentityId: string;
  discordPublication?: Snapshot; status: string; attemptCount: number;
  nextAttemptAt?: string; updatedAt: string;
};
type Destination = { remoteChannelId: string; remoteGuildId?: string; deliveryMethod?: string };
type Thread = { id?: unknown; parent_id?: unknown; type?: unknown };
type Sent = { threadId?: string; messageId: string; remoteSnapshot: Record<string, unknown> };
const validId = (value: unknown): value is string => typeof value === 'string' && /^\d{15,22}$/.test(value);

/** Advance one persisted batch. The host supplies admission, custody, transport and its receipt transaction. */
export async function advanceDiscordPublication<
  File, Item extends Batch<File>, Publication extends Snapshot<Item>,
  Delivery extends DeliveryState<Publication>, Target extends Destination, Sender extends { discordBotToken?: string },
>(
  delivery: Delivery,
  host: {
    getDestination(id: string): Promise<Target | null | undefined>;
    claim(previous: Delivery, next: Delivery): Promise<boolean>;
    save(next: Delivery): Promise<void>;
    cleanup(delivery: Delivery): Promise<unknown>;
    admit(delivery: Delivery, destination: Target): Promise<void>;
    readFile(creatorId: string, file: File): Promise<Uint8Array>;
    sender(destination: Target): Promise<Sender>;
    getThread(sender: Sender, threadId: string | undefined): Promise<Thread>;
    createThread(sender: Sender, destination: Target, title: string): Promise<Thread>;
    invalidThread(): Error;
    sendBatch(sender: Sender, destination: Target, publication: Publication, batch: Item, bytes: Uint8Array[]): Promise<Sent>;
    providerError(error: unknown): { status: number; retryAfterSeconds?: number } | undefined;
    projectConfirmed?(delivery: Delivery, destination: Target, publication: Publication, url?: string): Promise<void>;
    enqueue(id: string, delay?: number): Promise<void>;
  },
) {
  const publication = structuredClone(delivery.discordPublication!);
  const destination = await host.getDestination(delivery.communityDestinationId);
  const index = publication.batches.findIndex(row => row.status !== 'sent');
  if (index < 0) {
    await host.cleanup(delivery);
    return;
  }
  const batch = publication.batches[index];
  if (batch.status === 'sending') {
    await host.claim(delivery, {
      ...delivery, status: 'failed', errorCode: 'DELIVERY_UNCERTAIN',
      errorMessage: 'A batch was interrupted. Check Discord before creating another publication.',
      nextAttemptAt: undefined, updatedAt: new Date().toISOString(),
    });
    return;
  }

  let claimed = false;
  let attempted = false;
  let next: Delivery = { ...delivery, discordPublication: publication };
  try {
    if (!destination) throw Error('Publishing destination is unavailable.');
    await host.admit(delivery, destination);
    const bytes: Uint8Array[] = [];
    for (const file of batch.files) bytes.push(await host.readFile(delivery.creatorIdentityId, file));
    await host.admit(delivery, destination);

    batch.status = 'sending';
    batch.attempts = (batch.attempts || 0) + 1;
    next = {
      ...next, status: 'sending', attemptCount: delivery.attemptCount + 1, errorCode: undefined,
      errorMessage: undefined, nextAttemptAt: new Date(Date.now() + 120000).toISOString(),
      updatedAt: new Date().toISOString(),
    };
    claimed = await host.claim(delivery, next);
    if (!claimed) return;

    const sender = await host.sender(destination);
    if (publication.layout === 'existing_thread' && destination.deliveryMethod !== 'webhook' && sender.discordBotToken) {
      const thread = await host.getThread(sender, publication.threadId);
      if (thread.parent_id !== destination.remoteChannelId || ![10, 11, 12].some(type => type === thread.type)) {
        throw host.invalidThread();
      }
    }
    attempted = true;
    if (publication.layout === 'new_thread' && !publication.threadId) {
      const thread = await host.createThread(sender, destination, publication.title);
      if (!validId(thread.id) || thread.parent_id !== destination.remoteChannelId) {
        throw Error('Thread creation could not be verified. Check Discord before publishing again.');
      }
      publication.threadId = thread.id;
      await host.save({ ...next, discordPublication: publication });
    }
    const sent = await host.sendBatch(sender, destination, publication, batch, bytes);
    publication.threadId = sent.threadId;
    publication.guildId = destination.remoteGuildId;
    publication.batches[index] = { ...batch, status: 'sent', messageId: sent.messageId, remoteSnapshot: sent.remoteSnapshot };
    const url = validId(publication.guildId)
      ? `https://discord.com/channels/${publication.guildId}/${publication.threadId || destination.remoteChannelId}${publication.threadId ? '' : `/${publication.batches.find(row => row.messageId)?.messageId}`}`
      : undefined;
    const done = publication.batches.every(row => row.status === 'sent');
    next = {
      ...next, discordPublication: publication, status: done ? 'sent' : 'queued',
      remoteMessageId: publication.threadId || publication.batches[0].messageId,
      remoteUrl: url, nextAttemptAt: undefined, sentAt: done ? new Date().toISOString() : undefined,
      updatedAt: new Date().toISOString(),
    };
    if (done) await host.projectConfirmed?.(next, destination, publication, url);
    await host.save(next);
  } catch (error) {
    const providerError = host.providerError(error);
    const definite = !!providerError && providerError.status < 500;
    const retry = definite && providerError.status === 429 && (batch.attempts || 0) < 6;
    const uncertain = attempted && !definite;
    publication.batches[index].status = uncertain ? 'sending' : 'queued';
    next = {
      ...next, discordPublication: publication, status: retry ? 'retry_scheduled' : 'failed',
      errorCode: uncertain ? 'DELIVERY_UNCERTAIN' : retry ? 'RATE_LIMITED' : 'PUBLICATION_BLOCKED',
      errorMessage: uncertain ? 'Delivery could not be verified. Check Discord before publishing again.'
        : error instanceof Error ? error.message : 'Discord publication failed.',
      nextAttemptAt: retry ? new Date(Date.now() + (providerError.retryAfterSeconds || 30) * 1000).toISOString() : undefined,
      updatedAt: new Date().toISOString(),
    };
    if (claimed) await host.save(next);
    else await host.claim(delivery, next);
  }

  if (next.status === 'sent') await host.cleanup(next);
  if (next.status === 'queued' || next.status === 'retry_scheduled') {
    const delay = Math.max(0, Math.ceil((Date.parse(next.nextAttemptAt || '') - Date.now()) / 1000)) || 0;
    await host.enqueue(next.communityDeliveryId, delay);
  }
}
