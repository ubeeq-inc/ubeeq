import assert from 'node:assert/strict';
import test from 'node:test';
import { buildDiscordEditReceipt, saveDiscordEditReceipt } from '../dist/index.js';

test('Discord edit receipts preserve kept attachments and index new uploads in message order', () => {
  const previous = {
    works: [],
    batches: [{ text: 'old', files: ['old file'], remoteSnapshot: { attachments: [{ id: 'kept' }] } }],
  };
  const receipt = buildDiscordEditReceipt({ editRevision: 4 }, previous, {
    draft: { title: 'new' },
    sources: [{ workId: 'work', revision: 2 }],
    planned: [{
      payload: { content: 'new', attachments: [{ id: 'kept' }, { id: 0 }] },
      uploads: ['new file'],
    }],
  }, [{ id: 'message' }]);
  assert.equal(previous.batches[0].text, 'old');
  assert.deepEqual(receipt.discordPublication.batches[0].files, ['old file', 'new file']);
  assert.deepEqual(receipt.discordPublication.works, [{ workId: 'work', revision: 2 }]);
  assert.equal(receipt.remoteMessageId, 'message');
  assert.equal(receipt.editRevision, 5);
});

test('Discord receipt reports a lost claim before persisting after a remote write', async () => {
  await assert.rejects(saveDiscordEditReceipt({ updatedAt: 'prior' }, {}, {
    claim: async () => false,
    persist: () => assert.fail('A failed claim must not persist'),
  }), /local confirmation needs reconciliation/);
});
