import assert from 'node:assert/strict';
import test from 'node:test';
import { queueReviewedDiscordReplacement, reserveReviewedDiscordReplacement } from '../dist/index.js';

test('Discord forum replacement reserves and persists before enqueueing, with safe replay', async () => {
  const steps = [];
  const original = { communityDeliveryId: 'original', editRevision: 2, status: 'sent' };
  const deliveryId = 'replacement-id';
  const reservation = await reserveReviewedDiscordReplacement(original, { requestId: deliveryId, fingerprint: 'reviewed' },
    id => ({ reservation: { deliveryId: id, fingerprint: 'reviewed' }, needsClaim: true }), {
      getDelivery: async () => null,
      claim: async (previous, next) => {
        assert.equal(previous, original);
        assert.equal(next.editRevision, 3);
        assert.equal(next.forumReplacement.deliveryId, deliveryId);
        steps.push('reserve');
        return true;
      },
      persist: () => { steps.push('persist reservation'); },
    });
  const input = {
    deliveryId, originalId: 'original', tenantId: 'tenant', userId: 'actor',
    creatorId: 'creator', destinationId: 'connection', publication: {},
  };
  const host = {
    createEvent: async event => {
      assert.equal(event.idempotencyKey, 'discord-replacement:replacement-id');
      steps.push('event');
    },
    claimNew: async row => {
      assert.equal(row.replacesForumDeliveryId, 'original');
      steps.push('claim delivery');
      return true;
    },
    persist: () => { steps.push('persist delivery'); },
    enqueue: async id => {
      assert.equal(id, deliveryId);
      steps.push('enqueue');
    },
  };
  const delivery = await queueReviewedDiscordReplacement(reservation.existing, input, host);
  await queueReviewedDiscordReplacement(delivery, input, host);
  assert.deepEqual(steps, ['reserve', 'persist reservation', 'event', 'claim delivery', 'persist delivery', 'enqueue', 'persist delivery', 'enqueue']);
  await assert.rejects(queueReviewedDiscordReplacement({ ...delivery, replacesForumDeliveryId: 'different' }, input, host), /another publication/);
});
