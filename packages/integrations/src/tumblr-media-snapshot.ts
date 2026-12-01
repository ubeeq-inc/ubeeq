import { createHash } from 'node:crypto';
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
