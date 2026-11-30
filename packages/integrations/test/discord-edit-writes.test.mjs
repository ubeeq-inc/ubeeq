import assert from 'node:assert/strict';
import test from 'node:test';
import { executeReviewedDiscordEdit } from '../dist/index.js';

test('a failed create checkpoints ambiguity before sending the request', async () => {
  const operation = { completed: [], remoteMessageIds: [] };
  const progress = { attempted: false, creating: false };
  const checkpoints = [];
  const unavailable = Error('Discord response unavailable');
  await assert.rejects(executeReviewedDiscordEdit({
    canEditThread: false, canManagePins: false, channelId: 'channel', messageIds: [], remoteMessages: [],
  }, {
    draft: {}, planned: [{ payload: {}, uploads: [] }], targets: [undefined], pins: [false],
  }, operation, progress, {
    authorize: async () => {},
    checkpoint: async () => { checkpoints.push(structuredClone(operation)); },
    request: async method => {
      assert.equal(method, 'POST');
      assert.equal(checkpoints.length, 1);
      assert.equal(checkpoints[0].unknownCreate, true);
      throw unavailable;
    },
  }, JSON.stringify), unavailable);
  assert.equal(progress.attempted, true);
  assert.equal(progress.creating, true);
  assert.equal(operation.unknownCreate, true);
  assert.deepEqual(operation.remoteMessageIds, []);
});
