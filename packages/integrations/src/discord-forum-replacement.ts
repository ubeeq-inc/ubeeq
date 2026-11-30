import { randomUUID } from 'node:crypto';

type Reservation = { deliveryId: string; fingerprint: string };
type ReplacementRow = { replacesForumDeliveryId?: string; status: string };
type ReplacementEvent<Publication> = {
  communityEventId: string; tenantId: string; userId: string; creatorIdentityId: string;
  type: 'discord_publication'; idempotencyKey: string; payload: { publication: Publication }; createdAt: string;
};
type NewReplacement<Publication> = {
  communityDeliveryId: string; tenantId: string; userId: string; creatorIdentityId: string; communityEventId: string;
  communityDestinationId: string; provider: 'discord'; discordPublication: Publication;
  replacesForumDeliveryId: string; status: 'queued'; attemptCount: number; createdAt: string; updatedAt: string;
};

export function resolveDiscordReplacementId(reservation: Reservation | undefined, requestId: unknown, fingerprint: string) {
  const id = reservation?.deliveryId ?? requestId;
  if (typeof id !== 'string' || !/^[-A-Za-z0-9]{10,80}$/.test(id)) {
    throw Error('Provide a unique replacement request identifier.');
  }
  if (reservation && reservation.fingerprint !== fingerprint) {
    throw Error('A different replacement was already reserved. Resume it from publishing history.');
  }
  return id;
}

export function assertDiscordReplacementOwner(row: ReplacementRow | null | undefined, originalId: string) {
  if (row && row.replacesForumDeliveryId !== originalId) throw Error('This request belongs to another publication.');
}

/** Called after the host has persisted the replacement reservation. */
export async function queueReviewedDiscordReplacement<Row extends ReplacementRow, Publication>(
  existing: Row | null | undefined,
  input: {
    deliveryId: string; originalId: string; tenantId: string; userId: string; creatorId: string; destinationId: string;
    publication: Publication;
  },
  host: {
    createEvent(event: ReplacementEvent<Publication>): Promise<unknown>;
    claimNew(delivery: NewReplacement<Publication>): Promise<boolean>;
    persist(): Promise<void> | void;
    enqueue(id: string): Promise<void>;
  },
) {
  const { deliveryId, originalId, tenantId, userId, creatorId, destinationId, publication } = input;
  assertDiscordReplacementOwner(existing, originalId);
  let replacement: Row | NewReplacement<Publication> | null | undefined = existing;
  if (!replacement) {
    const now = new Date().toISOString();
    const eventId = randomUUID();
    await host.createEvent({
      communityEventId: eventId, tenantId, userId, creatorIdentityId: creatorId,
      type: 'discord_publication', idempotencyKey: `discord-replacement:${deliveryId}`, payload: { publication }, createdAt: now,
    });
    const next: NewReplacement<Publication> = {
      communityDeliveryId: deliveryId, tenantId, userId, creatorIdentityId: creatorId, communityEventId: eventId,
      communityDestinationId: destinationId, provider: 'discord', discordPublication: publication, replacesForumDeliveryId: originalId,
      status: 'queued', attemptCount: 0, createdAt: now, updatedAt: now,
    };
    if (!await host.claimNew(next)) throw Error('This request identifier is already in use.');
    replacement = next;
  }
  await host.persist();
  if (['queued', 'retry_scheduled'].includes(replacement.status)) await host.enqueue(deliveryId);
  return replacement;
}

type VersionedDelivery = { editRevision?: number; updatedAt: string };

export function claimDiscordForumReviewChange<Row extends VersionedDelivery, Change extends object>(
  row: Row,
  change: Change,
  claim: (previous: Row, next: Row & Change) => Promise<boolean>,
) {
  return claim(row, { ...row, ...change, editRevision: (row.editRevision ?? 0) + 1, updatedAt: new Date().toISOString() });
}

export function acceptDiscordForumDrift<Row extends VersionedDelivery>(
  row: Row,
  signature: string,
  actorId: string,
  claim: (previous: Row, next: Row & { acceptedDiscordDrift: { signature: string; acceptedAt: string; actorId: string } }) => Promise<boolean>,
) {
  return claimDiscordForumReviewChange(row, {
    acceptedDiscordDrift: { signature, actorId, acceptedAt: new Date().toISOString() },
  }, claim);
}

export async function reserveReviewedDiscordReplacement<Row extends VersionedDelivery & ReplacementRow & {
  communityDeliveryId: string;
  forumReplacement?: Reservation;
}, Replacement extends Reservation>(
  original: Row,
  input: { requestId: unknown; fingerprint: string },
  prepareReservation: (deliveryId: string) => { reservation: Replacement; needsClaim: boolean },
  host: {
    getDelivery(id: string): Promise<Row | null | undefined>;
    claim(previous: Row, next: Row & { forumReplacement: Replacement }): Promise<boolean>;
    persist(): void | Promise<void>;
  },
) {
  const deliveryId = resolveDiscordReplacementId(original.forumReplacement, input.requestId, input.fingerprint);
  const existing = await host.getDelivery(deliveryId);
  assertDiscordReplacementOwner(existing, original.communityDeliveryId);
  const { reservation, needsClaim } = prepareReservation(deliveryId);
  if (needsClaim && !await claimDiscordForumReviewChange(original, { forumReplacement: reservation }, host.claim)) {
    return undefined;
  }
  await host.persist();
  return { deliveryId, existing, reservation };
}
