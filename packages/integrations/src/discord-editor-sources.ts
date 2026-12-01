type SourcePublication = {
  sourceCollectionId?: string;
  works: ReadonlyArray<{ workId: string }>;
  summaryOnly?: boolean;
};

type EditorFile = {
  assetId: string;
  workId: string;
  objectKey: string;
  checksum: string;
  size: number;
  mime: string;
  filename: string;
};

type SourceWork = { workId: string; status: string; deletedAt?: string; archivedAt?: string };
type SourceAsset = {
  assetId: string;
  status: string;
  deletedAt?: string;
  replacedByAssetId?: string;
  storage: { mode: string; objectKey?: string };
  checksumSha256?: string;
  sizeBytes?: number;
  mimeType: string;
  originalFilename?: string;
};

export async function loadDiscordEditorSources<Work extends SourceWork, Asset extends SourceAsset>(
  publication: SourcePublication | undefined,
  savedOnly: boolean,
  deps: {
    listCollectionWorkIds(id: string): Promise<string[]>;
    listCreatorWorks(): Promise<Work[]>;
    getWork(id: string): Promise<Work | null | undefined>;
    listWorkAssets(id: string): Promise<Asset[]>;
  },
) {
  const savedIds = publication?.sourceCollectionId
    ? await deps.listCollectionWorkIds(publication.sourceCollectionId)
    : publication?.works.map(work => work.workId) ?? [];
  const candidates = publication?.summaryOnly ? [] : savedOnly
    ? await Promise.all(savedIds.map(id => deps.getWork(id)))
    : await deps.listCreatorWorks();
  const sourceWorks = candidates.filter((work): work is Work =>
    Boolean(work && !work.deletedAt && !work.archivedAt && !['deleted', 'archived'].includes(work.status)),
  );
  const works = await Promise.all(sourceWorks.map(async work => ({
    work, assets: await deps.listWorkAssets(work.workId),
  })));
  const files = new Map<string, EditorFile>();
  for (const { work, assets } of works) {
    for (const asset of assets) {
      const { assetId, storage, checksumSha256, sizeBytes } = asset;
      if (asset.status !== 'ready' || asset.deletedAt || asset.replacedByAssetId || storage.mode !== 'hosted' ||
          !storage.objectKey || !checksumSha256 || !sizeBytes || !(sizeBytes <= 20 * 1024 * 1024)) continue;
      files.set(assetId, {
        assetId, workId: work.workId, objectKey: storage.objectKey, checksum: checksumSha256,
        size: sizeBytes, mime: asset.mimeType,
        filename: (asset.originalFilename || `${assetId}.bin`).replace(/[^A-Za-z0-9_.-]/g, '_').slice(0, 100),
      });
    }
  }
  const currentAssetId = (assetId: string, workId: string) => {
    const assets = works.find(item => item.work.workId === workId)?.assets ?? [];
    const seen = new Set<string>();
    let current = assetId;
    while (!seen.has(current)) {
      seen.add(current);
      const next = assets.find(asset => asset.assetId === current)?.replacedByAssetId;
      if (!next) return current;
      current = next;
    }
    throw Error('The published image replacement history is inconsistent.');
  };
  return { works, files, currentAssetId };
}
