import assert from 'node:assert/strict';
import test from 'node:test';
import { reconcileDiscordEdit } from '../dist/index.js';

test('reconciliation records a verified create before clearing its uncertain checkpoint', async () => {
  const id = '100000000000000001';
  const row = { updatedAt: '', editRevision: 7, editOperation: {
    state: 'uncertain', draft: {}, completed: ['message:earlier'], unknownCreate: true,
  } };
  const actions = [];
  const result = await reconcileDiscordEdit(row, [], { confirmed: true, createdMessageId: id }, {
    readMessage: async () => ({ id, content: 'reviewed', attachments: [] }),
    readPlannedMessage: async (_draft, position) => {
      assert.equal(position, 1);
      return { content: 'reviewed', attachments: [] };
    },
    recordCreatedMessage: async () => { actions.push('record'); },
    claim: async (previous, next) => {
      assert.equal(previous, row);
      assert.equal(next.editRevision, 8);
      assert.deepEqual(next.editOperation.remoteMessageIds, [id]);
      assert.equal(next.editOperation.unknownCreate, false);
      actions.push('claim');
      return true;
    },
    persist: () => { actions.push('persist'); },
  });
  assert.deepEqual(result, { ok: true });
  assert.deepEqual(actions, ['record', 'claim', 'persist']);
});
