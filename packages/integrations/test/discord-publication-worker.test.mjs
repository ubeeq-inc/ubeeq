import assert from 'node:assert/strict';
import test from 'node:test';
import { advanceDiscordPublication } from '../dist/index.js';

test('publication worker records an interrupted send without replaying it', async () => {
  const delivery = {
    communityDeliveryId: 'delivery', communityDestinationId: 'destination', creatorIdentityId: 'creator',
    discordPublication: { title: 'Review', batches: [{ status: 'sending', files: [] }] },
    status: 'sending', attemptCount: 1, updatedAt: 'previous',
  };
  let confirmed;
  await advanceDiscordPublication(delivery, {
    getDestination: async () => ({ remoteChannelId: 'channel' }),
    claim: async (previous, next) => {
      assert.equal(previous, delivery);
      confirmed = next;
      return true;
    },
    sendBatch: () => assert.fail('An interrupted send must not be replayed'),
    enqueue: () => assert.fail('An interrupted send requires reconciliation'),
  });
  assert.equal(confirmed.status, 'failed');
  assert.equal(confirmed.errorCode, 'DELIVERY_UNCERTAIN');
  assert.equal(confirmed.discordPublication.batches[0].status, 'sending');
});
