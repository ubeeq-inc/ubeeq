import assert from 'node:assert/strict';
import test from 'node:test';
import { createDiscordDiscussionReader, loadDiscordDiscussionBackup } from '../dist/index.js';

test('Discord discussion lookup requires access and a reciprocal replacement in the same scope', async () => {
  const scope = { tenantId: 'tenant', creatorIdentityId: 'creator', communityDestinationId: 'destination' };
  const backup = { storageReceipt: 'private' };
  const replacement = {
    ...scope, communityDeliveryId: 'new', replacesForumDeliveryId: 'old',
  };
  const original = {
    ...scope, communityDeliveryId: 'old',
    forumReplacement: { deliveryId: 'new', discussionBackup: backup },
  };
  const host = {
    getDelivery: async id => id === 'new' ? replacement : original,
    actorAllowed: async creator => creator === 'creator',
  };
  assert.deepEqual(await loadDiscordDiscussionBackup('tenant', 'new', host), { original, backup });
  await assert.rejects(loadDiscordDiscussionBackup('tenant', 'new', {
    actorAllowed: async () => false,
    getDelivery: async id => {
      assert.equal(id, 'new', 'A denied actor must never read the original delivery');
      return replacement;
    },
  }), { status: 404 });
  await assert.rejects(loadDiscordDiscussionBackup('tenant', 'new', {
    ...host,
    getDelivery: async id => id === 'new' ? replacement : { ...original, communityDestinationId: 'other' },
  }), /No saved discussion/);
  await assert.rejects(loadDiscordDiscussionBackup('tenant', 'new', {
    ...host,
    getDelivery: async id => id === 'new' ? replacement : {
      ...original, forumReplacement: { ...original.forumReplacement, deliveryId: 'other' },
    },
  }), /No saved discussion/);
});

test('Discord discussion reads use the selected bot and return the provider JSON', async () => {
  const reader = createDiscordDiscussionReader(async (route, init) => {
    assert.equal(route, '/users/@me');
    assert.deepEqual(init, { headers: { authorization: 'Bot fixture-token' } });
    return { json: async () => ({ bot: true }) };
  }, 'fixture-token');
  assert.deepEqual(await reader('/users/@me'), { bot: true });
});
