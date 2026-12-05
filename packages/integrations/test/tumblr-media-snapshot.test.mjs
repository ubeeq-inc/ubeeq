import assert from 'node:assert/strict';
import test from 'node:test';
import { snapshotTumblrMedia, tumblrRenderableAssets, tumblrPublicationSources, validateSharedTumblrMediaSnapshot } from '../dist/index.js';

test('Tumblr media snapshots bind the rendered upload to the owned stored bytes', () => {
  const scope = { tenantId: 'tenant', creatorId: 'creator' };
  const asset = { ...scope, assetId: 'asset', kind: 'image', mimeType: 'image/png', status: 'ready',
    checksumSha256: 'a'.repeat(64), sizeBytes: 8, storage: { mode: 'hosted', objectKey: 'fixture/key' },
    attachment: { position: 0 } };
  const [{ identifier }] = tumblrRenderableAssets([asset]);
  const post = { content: [{ type: 'image', media: [{ identifier }] }] };
  assert.deepEqual(snapshotTumblrMedia(scope, [asset], post), [{
    assetId: 'asset', kind: 'image', mimeType: 'image/png', identifier, objectKey: 'fixture/key',
    checksumSha256: asset.checksumSha256, sizeBytes: 8,
  }]);
  assert.throws(() => snapshotTumblrMedia({ ...scope, creatorId: 'other' }, [asset], post), /unavailable/);
  assert.throws(() => snapshotTumblrMedia(scope, [{ ...asset, checksumSha256: undefined }], post), /verified stored version/);
});

test('Tumblr rejects stale gallery sources before loading their assets', async () => {
  const row = { workId: 'work', creatorId: 'creator', requestSnapshot: { sourceWorks: [{ workId: 'work', revision: 1 }] } };
  await assert.rejects(tumblrPublicationSources({
    getWork: async () => ({ workId: 'work', tenantId: 'tenant', creatorId: 'creator', status: 'active', revision: 2 }),
    listCanonicalAssetsByWork: () => assert.fail('Stale revision must not load media'),
  }, { tenantId: 'tenant' }, row), /source Work changed/);
});

test('Tumblr upload validation counts prepared bytes before reading private storage', async () => {
  const scope = { tenantId: 'tenant', creatorId: 'creator' };
  const asset = { ...scope, assetId: 'asset', kind: 'image', mimeType: 'image/png', status: 'ready',
    checksumSha256: 'b'.repeat(64), sizeBytes: 2, storage: { mode: 'hosted', objectKey: 'private/asset' },
    attachment: { position: 0 } };
  const npf = { content: [{ type: 'image', media: [{ identifier: tumblrRenderableAssets([asset])[0].identifier }] }] };
  const media = snapshotTumblrMedia(scope, [asset], npf);
  const row = { workId: 'work', creatorId: 'creator', requestSnapshot: { npf, media, publishingImages: [{ assetId: 'asset', sizeBytes: 10 }] } };
  await assert.rejects(validateSharedTumblrMediaSnapshot(row, scope, [asset], 5,
    () => assert.fail('Over-limit images must not reach storage')), /byte limit/);
  assert.deepEqual(await validateSharedTumblrMediaSnapshot(row, scope, [asset], 10,
    async item => assert.equal(item.objectKey, 'private/asset')), media);
});
