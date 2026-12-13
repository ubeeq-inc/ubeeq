import assert from 'node:assert/strict';
import test from 'node:test';
import { reserveDiscordEdit } from '../dist/index.js';

test('Discord edit reservations persist before writes and advance the conditional checkpoint', async () => {
  let current = { updatedAt: 'previous', editRevision: 3 };
  let persisted = 0;
  const reservation = await reserveDiscordEdit(current, {}, ['original'], {
    claim: async (previous, next) => {
      assert.equal(previous, current);
      current = next;
      return true;
    },
    persist: () => { persisted++; },
  });
  assert.equal(persisted, 1);
  assert.equal(current.editRevision, 4);
  reservation.operation.remoteMessageIds.push('created');
  assert.deepEqual(current.editOperation.remoteMessageIds, ['original']);
  await reservation.checkpoint(reservation.operation);
  assert.equal(persisted, 2);
  assert.equal(reservation.saved, current);
  assert.equal(current.editRevision, 5);
  assert.deepEqual(current.editOperation.remoteMessageIds, ['original', 'created']);
});

test('losing a Discord edit reservation returns before persisting', async () => {
  assert.equal(await reserveDiscordEdit({ updatedAt: 'previous' }, {}, [], {
    claim: async () => false,
    persist: () => assert.fail('A lost reservation cannot be persisted'),
  }), undefined);
});
