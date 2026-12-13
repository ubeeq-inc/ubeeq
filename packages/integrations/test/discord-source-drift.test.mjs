import assert from 'node:assert/strict';
import test from 'node:test';
import { discordImagesChanged, discordSourceSignature } from '../dist/index.js';

test('Discord source signatures follow current collection order and omit superseded assets', async () => {
  const config = { tenantId: 'tenant' };
  const row = { creatorIdentityId: 'creator', status: 'sent', discordPublication: {
    sourceCollectionId: 'collection', works: [], batches: [{ files: [
      { workId: 'first', assetId: 'removed', mime: 'image/png', checksum: 'old' },
    ] }],
  } };
  const collection = { collectionId: 'collection', title: 'Current title' };
  const store = {
    listCreatorCollections: async () => [collection],
    listCollectionWorks: async () => [{ workId: 'second', position: 2 }, { workId: 'first', position: 1 }],
    getWork: async (_tenant, workId) => ({ workId }),
    listCanonicalAssetsByWork: async () => [
      { assetId: 'removed', checksumSha256: 'old', replacedByAssetId: 'current' },
      { assetId: 'current', checksumSha256: 'new', status: 'ready' },
    ],
  };

  const signature = JSON.parse(await discordSourceSignature(store, config, row, JSON.stringify));
  assert.deepEqual(signature.collection, collection);
  assert.deepEqual(signature.works.map(item => item.work.workId), ['first', 'second']);
  assert.deepEqual(signature.works[0].assets, [['current', 'new', 'ready']]);
  assert.equal(await discordImagesChanged(store, config, row), true);
  assert.equal(await discordImagesChanged(store, config, { ...row, status: 'queued' }), false);
});
