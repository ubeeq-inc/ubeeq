import assert from 'node:assert/strict';
import test from 'node:test';
import { loadDiscordEditorSources } from '../dist/index.js';

test('saved Discord collections use current membership and resolve replaced attachments', async () => {
  const current = {
    assetId: 'current',
    status: 'ready',
    storage: { mode: 'hosted', objectKey: 'objects/current' },
    checksumSha256: 'checksum',
    sizeBytes: 123,
    mimeType: 'image/png',
    originalFilename: 'new image.png',
  };
  const sources = await loadDiscordEditorSources({
    sourceCollectionId: 'collection',
    works: [{ workId: 'previous-work' }],
  }, true, {
    listCollectionWorkIds: async id => {
      assert.equal(id, 'collection');
      return ['current-work'];
    },
    listCreatorWorks: () => assert.fail('Saved edits must stay within the saved collection'),
    getWork: async workId => ({ workId, status: 'published' }),
    listWorkAssets: async id => {
      assert.equal(id, 'current-work');
      return [{ ...current, assetId: 'old', replacedByAssetId: 'current' }, current];
    },
  });

  assert.deepEqual([...sources.files.keys()], ['current']);
  assert.equal(sources.files.get('current').filename, 'new_image.png');
  assert.equal(sources.currentAssetId('old', 'current-work'), 'current');
});
