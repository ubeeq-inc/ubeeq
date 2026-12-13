type DiscordSourceStore = {
  listCreatorCollections(tenantId: string, creatorId: string): Promise<readonly { collectionId: string }[]>;
  listCollectionWorks(tenantId: string, collectionId: string): Promise<{ workId: string; position: number }[]>;
  getWork(tenantId: string, workId: string): Promise<unknown>;
  listCanonicalAssetsByWork(tenantId: string, workId: string): Promise<readonly {
    assetId: string; checksumSha256?: string; status: string; deletedAt?: string; replacedByAssetId?: string;
  }[]>;
};
type DiscordSourceDelivery = {
  creatorIdentityId: string;
  status: string;
  discordPublication?: {
    sourceCollectionId?: string;
    works: readonly { workId: string }[];
    batches: readonly { files: readonly {
      workId: string; assetId: string; mime: string; checksum: string; collectionCover?: unknown;
    }[] }[];
  };
};

export async function discordSourceSignature(
  store: DiscordSourceStore,
  config: { tenantId: string },
  row: DiscordSourceDelivery,
  fingerprint: (value: unknown) => string,
) {
  const { tenantId } = config;
  const publication = row.discordPublication!;
  const collection = publication.sourceCollectionId
    ? (await store.listCreatorCollections(tenantId, row.creatorIdentityId))
      .find(item => item.collectionId === publication.sourceCollectionId)
    : undefined;
  const ids = collection
    ? (await store.listCollectionWorks(tenantId, collection.collectionId))
      .sort((a, b) => a.position - b.position).map(item => item.workId)
    : publication.works.map(item => item.workId);
  const works = await Promise.all(ids.map(async workId => ({
    work: await store.getWork(tenantId, workId),
    assets: (await store.listCanonicalAssetsByWork(tenantId, workId))
      .filter(asset => !asset.deletedAt && !asset.replacedByAssetId)
      .map(asset => [asset.assetId, asset.checksumSha256, asset.status]).sort(),
  })));
  return fingerprint({ collection, works });
}

/** Text-only edits can advance Work revisions while retaining the old image bytes. */
export async function discordImagesChanged(store: DiscordSourceStore, config: { tenantId: string }, row: DiscordSourceDelivery) {
  if (row.status !== 'sent') return false;
  const sources = new Map<string, Awaited<ReturnType<DiscordSourceStore['listCanonicalAssetsByWork']>>>();
  for (const file of row.discordPublication?.batches.flatMap(batch => batch.files) ?? []) {
    if (file.collectionCover || !file.mime.startsWith('image/')) continue;
    let assets = sources.get(file.workId);
    if (!assets) {
      assets = await store.listCanonicalAssetsByWork(config.tenantId, file.workId);
      sources.set(file.workId, assets);
    }
    const source = assets.find(asset => asset.assetId === file.assetId);
    if (!source || source.replacedByAssetId || source.deletedAt || source.checksumSha256 !== file.checksum) return true;
  }
  return false;
}
