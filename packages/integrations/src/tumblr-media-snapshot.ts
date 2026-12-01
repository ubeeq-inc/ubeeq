import { createHash } from 'node:crypto';
import { isDeepStrictEqual } from 'node:util';
import type { TumblrNpfPost } from './tumblr-npf.js';

export type TumblrMediaAsset = {
  assetId: string; tenantId: string; creatorId: string; kind: string; mimeType: string;
  status: string; deletedAt?: string; replacedByAssetId?: string; checksumSha256?: string;
  sizeBytes?: number; metadata?: Record<string, unknown>; attachment: { position: number };
  storage: { mode: 'hosted'; objectKey?: string } | { mode: 'external'; externalUrl?: string };
};
export interface TumblrMediaSnapshot {
  assetId: string;
  kind: string;
  mimeType: string;
  identifier?: string;
  objectKey?: string;
  checksumSha256?: string;
  sizeBytes?: number;
  sourceFileId?: string;
  url?: string;
}
const identifierFor = (id: string) => `media_${createHash('sha256').update(id).digest('hex')}`;
export const tumblrRenderableAssets = <A extends TumblrMediaAsset>(assets: A[]) => assets.map(asset => ({ ...asset,
  ...(asset.storage.mode === 'hosted' ? { identifier: identifierFor(asset.assetId) } : { url: asset.storage.externalUrl })
}));
export const tumblrMediaBlocks = (npf: TumblrNpfPost) => npf.content.flatMap(block => block.type === 'image' ? block.media : block.type === 'video' || block.type === 'audio' ? [block.media] : []);

/** Persist locations and hashes, never temporary delivery URLs or a public-storage fallback. */
export function snapshotTumblrMedia(work: { tenantId: string; creatorId: string }, assets: TumblrMediaAsset[], npf: TumblrNpfPost, selectedAssetIds?: string[]): TumblrMediaSnapshot[] {
  const candidates = selectedAssetIds ? selectedAssetIds.map(id => assets.find(asset => asset.assetId === id)).filter((asset): asset is TumblrMediaAsset => Boolean(asset))
    : [...assets].sort((a, b) => a.attachment.position - b.attachment.position);
  const used = new Set<string>();
  return tumblrMediaBlocks(npf).map(media => {
    const asset = candidates.find(item => !used.has(item.assetId) && (media.identifier ? identifierFor(item.assetId) === media.identifier : item.storage.mode === 'external' && item.storage.externalUrl === media.url));
    if (!asset || asset.tenantId !== work.tenantId || asset.creatorId !== work.creatorId || asset.status !== 'ready' || asset.deletedAt || asset.replacedByAssetId) throw new Error('Selected Tumblr media is unavailable.');
    used.add(asset.assetId);
    const base = { assetId: asset.assetId, kind: asset.kind, mimeType: asset.mimeType };
    if (asset.storage.mode === 'external') return { ...base, url: asset.storage.externalUrl };
    if (!asset.storage.objectKey || !/^[a-f0-9]{64}$/.test(asset.checksumSha256 || '') || !Number.isSafeInteger(asset.sizeBytes) || !asset.sizeBytes || asset.sizeBytes < 0) throw new Error('Selected media needs a verified stored version before publishing.');
    return { ...base, identifier: identifierFor(asset.assetId), objectKey: asset.storage.objectKey, checksumSha256: asset.checksumSha256, sizeBytes: asset.sizeBytes,
      ...(typeof asset.metadata?.sourceFileId === 'string' ? { sourceFileId: asset.metadata.sourceFileId } : {}) };
  });
}

type TumblrMediaPublication = {
  workId: string;
  creatorId: string;
  requestSnapshot?: Record<string, unknown>;
  selectedAssetIds?: string[];
};

type SourceWork = {
  workId: string; tenantId: string; creatorId: string; status: string; revision: number;
  deletedAt?: string; archivedAt?: string;
};
type MediaSourceStore<W, A> = {
  getWork(tenantId: string, workId: string): Promise<W | null | undefined>;
  listCanonicalAssetsByWork(tenantId: string, workId: string): Promise<readonly A[]>;
  listCreatorCollections(tenantId: string, creatorId: string): Promise<readonly {
    collectionId: string; status: string; deletedAt?: string; archivedAt?: string;
  }[]>;
  listCollectionWorks(tenantId: string, collectionId: string): Promise<readonly { workId: string }[]>;
};

/** Gallery snapshots retain every source Work so delivery can recheck all of them. */
export async function tumblrPublicationSources<W extends SourceWork, A extends { assetId: string }>(store: MediaSourceStore<W, A>, config: { tenantId: string }, publication: TumblrMediaPublication) {
  const sources = publication.requestSnapshot?.sourceWorks as Array<{ workId: string; revision: number }> | undefined;
  if (sources !== undefined && (!Array.isArray(sources) || !sources.length || sources.length > 100 || sources.some(row => !row || typeof row.workId !== 'string' || !Number.isSafeInteger(row.revision)) || new Set(sources.map(row => row.workId)).size !== sources.length || sources[0].workId !== publication.workId)) throw Error('Invalid gallery sources.');
  const works = await Promise.all((sources || [{ workId: publication.workId }]).map(row => store.getWork(config.tenantId, row.workId)));
  if (works.some((work, index) => !work || work.tenantId !== config.tenantId || work.creatorId !== publication.creatorId || work.deletedAt || work.archivedAt || ['deleted', 'archived'].includes(work.status) || (sources && work.revision !== sources[index].revision))) throw Error('A source Work changed or is unavailable. Prepare a new gallery.');
  const activeWorks = works as W[];
  const collectionId = publication.requestSnapshot?.sourceCollectionId;
  if (collectionId !== undefined) {
    if (typeof collectionId !== 'string') throw Error('Invalid source Collection.');
    const collection = (await store.listCreatorCollections(config.tenantId, publication.creatorId)).find(row => row.collectionId === collectionId && !row.deletedAt && !row.archivedAt && !['deleted', 'archived'].includes(row.status));
    const members = await store.listCollectionWorks(config.tenantId, collectionId);
    if (!collection || activeWorks.some(work => !members.some(member => member.workId === work.workId))) throw Error('The source Collection changed or is unavailable.');
  }
  const attached = (await Promise.all(activeWorks.map(work => store.listCanonicalAssetsByWork(config.tenantId, work.workId)))).flat();
  const assets = [...new Map(attached.map(asset => [asset.assetId, asset])).values()];
  return { works: activeWorks, assets };
}


export async function prepareSharedTumblrImages<
  A extends TumblrMediaAsset,
  M extends string,
  I extends { mimeType: string; width?: number; height?: number }
>(
  work: Pick<SourceWork, 'tenantId' | 'creatorId'>,
  assets: A[],
  npf: TumblrNpfPost,
  selectedAssetIds: string[] | undefined,
  customImages: Record<string, string>,
  mode: M,
  prepare: (asset: A, mode: M | 'auto' | 'custom', customSourceFileId?: string) => Promise<I>
): Promise<Array<I & { assetId: string }>> {
  const manifest = snapshotTumblrMedia(work, assets, npf, selectedAssetIds);
  const images: Array<I & { assetId: string }> = [];
  for (const item of manifest) {
    if (!item.objectKey || !item.mimeType.startsWith('image/')) continue;
    const asset = assets.find(row => row.assetId === item.assetId)!;
    const customSourceFileId = customImages[asset.assetId];
    const prepared = await prepare(asset, customSourceFileId ? 'custom' : mode === 'custom' ? 'auto' : mode, customSourceFileId);
    images.push({ assetId: item.assetId, ...prepared });
    for (const media of tumblrMediaBlocks(npf)) {
      if (media.identifier !== item.identifier) continue;
      media.type = prepared.mimeType;
      if (prepared.width && prepared.height) {
        Object.assign(media, { width: prepared.width, height: prepared.height });
      }
    }
  }
  if (Object.keys(customImages).some(id => !images.some(image => image.assetId === id))) {
    throw Error('Custom versions must replace images selected for this post.');
  }
  return images;
}

export async function validateSharedTumblrMediaSnapshot(
  publication: TumblrMediaPublication,
  work: Pick<SourceWork, 'tenantId' | 'creatorId'>,
  assets: TumblrMediaAsset[],
  maxBytes: number,
  validatePrivateLocation: (item: TumblrMediaSnapshot & { objectKey: string }) => Promise<void>
): Promise<TumblrMediaSnapshot[]> {
  const npf = publication.requestSnapshot?.npf as TumblrNpfPost;
  if (!npf || !Array.isArray(npf.content)) throw new Error('Stored Tumblr request is invalid.');
  const current = snapshotTumblrMedia(work, assets, npf, publication.selectedAssetIds);
  const stored = publication.requestSnapshot?.media || [];
  if (!isDeepStrictEqual(stored, current)) throw new Error('Selected media changed. Prepare a new publication.');
  if (current.some(item => item.objectKey) && (!Number.isSafeInteger(maxBytes) || maxBytes <= 0)) throw new Error('A finite upload byte limit is required.');
  let bytes = 0;
  for (const item of current) {
    if (!item.objectKey) continue;
    const prepared = (publication.requestSnapshot?.publishingImages as Array<{ assetId: string; sizeBytes: number }> | undefined)?.find(image => image.assetId === item.assetId);
    bytes += prepared?.sizeBytes ?? item.sizeBytes!;
    if (bytes > maxBytes) throw new Error('Tumblr upload exceeds the configured byte limit.');
    await validatePrivateLocation({ ...item, objectKey: item.objectKey });
  }
  return current;
}
