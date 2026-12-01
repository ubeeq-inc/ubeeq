import assert from 'node:assert/strict';
import test from 'node:test';
import { snapshotTumblrMedia, tumblrRenderableAssets } from '../dist/index.js';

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
