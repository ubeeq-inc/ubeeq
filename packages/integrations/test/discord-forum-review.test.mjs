import assert from 'node:assert/strict';
import test from 'node:test';
import { prepareDiscordForumReview } from '../dist/index.js';

test('an image-only forum replacement preserves the reviewed text and source revision baseline', async () => {
  const file = { assetId: 'asset', workId: 'work', checksum: 'old' };
  const previous = {
    mode: 'collection', title: 'Old title', tags: [], works: [{ workId: 'work', revision: 2 }],
    sourceCollectionRevision: 1, threadId: 'old-thread', batches: [{ text: 'Old text', files: [file], status: 'sent' }],
  };
  const updatedFile = { ...file, checksum: 'new' };
  const result = await prepareDiscordForumReview({
    row: { remoteUrl: 'previous' }, publication: previous, draft: {}, remote: { threadId: 'old-thread' },
    channelType: 15, canReplace: true,
  }, 'replace', { refreshShareImages: true, deletePreviousPost: true }, {
    sourceSignature: async () => 'signature',
    snapshot: async draft => {
      assert.equal(draft.refreshShareImages, false);
      return { ...previous, title: 'Unreviewed title', works: [{ workId: 'work', revision: 3 }] };
    },
    refreshShareFiles: async () => new Map([['asset', updatedFile]]),
    getAsset: () => ({ checksumSha256: 'new' }),
    bind: (publication, draft) => {
      assert.equal(publication.threadId, undefined);
      assert.equal(draft.layout, 'forum');
    },
    admit: async publication => assert.equal(publication.title, 'Old title'),
    describeAction: action => `local copy for ${action}`,
  }, JSON.stringify);

  assert.equal(result.proposed.action, 'local copy for delete');
  assert.equal(result.publication.retainedSourceCollectionRevision, 1);
  assert.deepEqual(result.publication.retainedSourceWorks, previous.works);
  assert.deepEqual(result.publication.batches, [{ text: 'Old text', files: [updatedFile], status: 'queued' }]);
  assert.equal(previous.threadId, 'old-thread');
});
