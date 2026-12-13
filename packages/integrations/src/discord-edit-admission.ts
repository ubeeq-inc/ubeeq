type Target = { type: 'creator' | 'work' | 'asset' | 'publication' | 'integration_connection'; id: string };

export async function recheckDiscordEditAdmission(
  input: {
    creatorId: string; deliveryId: string; destinationId: string; destination: unknown;
    sources: readonly { workId: string; revision: number }[];
    shareImageAssetIds?: () => string[];
  },
  host: {
    actorAllowed(): Promise<boolean>;
    destinationAvailable(): Promise<boolean>;
    currentDestination(): Promise<unknown>;
    getWork(workId: string): Promise<{ revision: number; deletedAt?: string; archivedAt?: string } | null | undefined>;
    requireAdmission(targets: Target[]): Promise<unknown>;
    safetyAllows?(targets: Target[]): Promise<boolean>;
    prepare(): Promise<unknown>;
  },
  fingerprint: (value: unknown) => string,
) {
  if (!await host.actorAllowed() || !await host.destinationAvailable()) throw Error('Publishing access changed during the edit.');
  if (fingerprint(await host.currentDestination()) !== fingerprint(input.destination)) {
    throw Error('The Discord connection changed during editing. Reload and review.');
  }
  for (const source of input.sources) {
    const work = await host.getWork(source.workId);
    if (!work || work.revision !== source.revision || work.deletedAt || work.archivedAt) {
      throw Error('Source metadata changed after review.');
    }
  }
  const creator = { type: 'creator' as const, id: input.creatorId };
  if (input.shareImageAssetIds) {
    const targets: Target[] = [
      creator,
      ...input.sources.map(work => ({ type: 'work' as const, id: work.workId })),
      ...input.shareImageAssetIds().map(id => ({ type: 'asset' as const, id })),
    ];
    await host.requireAdmission(targets);
    if (host.safetyAllows && !await host.safetyAllows(targets)) {
      throw Error('A source image is no longer eligible for publishing.');
    }
  } else {
    await host.prepare();
  }
  await host.requireAdmission([
    creator, { type: 'publication', id: input.deliveryId }, { type: 'integration_connection', id: input.destinationId },
  ]);
}

export function authorizeReviewedDiscordEdit(
  context: {
    row: { creatorIdentityId: string; communityDeliveryId: string };
    destination: { communityDestinationId: string };
  },
  prepared: {
    sources: Parameters<typeof recheckDiscordEditAdmission>[0]['sources'];
    draft: { refreshShareImages?: boolean };
    planned: readonly { uploads: readonly { assetId: string }[] }[];
  },
  host: Parameters<typeof recheckDiscordEditAdmission>[1],
  fingerprint: (value: unknown) => string,
) {
  return recheckDiscordEditAdmission({
    creatorId: context.row.creatorIdentityId,
    deliveryId: context.row.communityDeliveryId,
    destinationId: context.destination.communityDestinationId,
    destination: context.destination,
    sources: prepared.sources,
    shareImageAssetIds: prepared.draft.refreshShareImages === true
      ? () => prepared.planned.flatMap(item => item.uploads.map(file => file.assetId))
      : undefined,
  }, host, fingerprint);
}

type Delivery = {
  tenantId: string;
  provider: string;
  creatorIdentityId: string;
  communityDeliveryId: string;
  communityDestinationId: string;
  status: string;
  remoteLifecycle?: { state: string };
};

type Destination = { creatorIdentityId: string; communityDestinationId: string };
type EditorTarget = Target & { type: 'creator' | 'publication' | 'integration_connection' };

export async function loadAdmittedDiscordEditorDelivery<Row extends Delivery, Connection extends Destination>(
  tenantId: string,
  deliveryId: string,
  deps: {
    getDelivery(id: string): Promise<Row | null | undefined>;
    getDestination(id: string): Promise<Connection | null | undefined>;
    actorAllowed(creatorId: string): Promise<boolean>;
    destinationAvailable(destination: Connection): Promise<boolean>;
    requireAdmission(targets: EditorTarget[]): Promise<unknown>;
  },
) {
  const row = await deps.getDelivery(deliveryId);
  if (!row || row.tenantId !== tenantId || row.provider !== 'discord' || !await deps.actorAllowed(row.creatorIdentityId)) {
    throw Object.assign(Error('Discord publication not found.'), { status: 404 });
  }
  if (row.remoteLifecycle?.state === 'removing' || row.remoteLifecycle?.state === 'removed') {
    throw Object.assign(Error('This publication is being removed or has already been removed.'), { status: 409 });
  }
  if (row.status !== 'sent') throw Error('Wait for delivery before editing this Discord publication.');

  const destination = await deps.getDestination(row.communityDestinationId);
  if (!destination || destination.creatorIdentityId !== row.creatorIdentityId || !await deps.destinationAvailable(destination)) {
    throw Error('The Discord destination is unavailable.');
  }

  await deps.requireAdmission([
    { type: 'creator', id: row.creatorIdentityId },
    { type: 'publication', id: row.communityDeliveryId },
    { type: 'integration_connection', id: destination.communityDestinationId },
  ]);
  return { row, destination };
}
