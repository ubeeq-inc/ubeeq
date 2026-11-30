import assert from 'node:assert/strict';
import test from 'node:test';
import { cleanupSharedDiscordForum, createDiscordForumCleanupTransport, loadDiscordForumCleanupDestination } from '../dist/index.js';

test('forum cleanup stops before deletion when discussion capture fails', async () => {
  const scope = { tenantId: 'tenant', creatorIdentityId: 'creator', communityDestinationId: 'destination',
    status: 'sent', updatedAt: 'previous' };
  const publication = { batches: [{ status: 'sent' }], works: [] };
  const original = { ...scope, communityDeliveryId: 'original',
    discordPublication: { ...publication, threadId: 'old' },
    forumReplacement: { deliveryId: 'replacement', fingerprint: 'review', cleanup: 'delete', state: 'reserved' },
  };
  const replacement = { ...scope, communityDeliveryId: 'replacement', replacesForumDeliveryId: 'original',
    discordPublication: { ...publication, threadId: 'new' },
  };
  let outcome;
  await cleanupSharedDiscordForum({
    getCommunityDelivery: async () => original,
    claimCommunityDelivery: async (_before, after) => { outcome = after; return true; },
  }, 'tenant', replacement, {
    retirePublications: async () => {},
    destination: async () => ({
      remoteChannelId: 'forum', remoteGuildId: 'guild',
      getThread: async id => ({ id, parent_id: 'forum', guild_id: 'guild', type: 11,
        thread_metadata: { archived: true, locked: true } }),
      capture: async () => { throw Error('Backup unavailable'); },
      deleteThread: async () => assert.fail('A Discord thread cannot be deleted without a verified backup'),
    }),
  });
  assert.equal(outcome.forumReplacement.state, 'delete_failed');
  assert.equal(outcome.forumReplacement.error, 'Backup unavailable');
});

test('forum cleanup scopes admission and rechecks deletion before the remote write', async () => {
  const old = {
    creatorIdentityId: 'creator', communityDeliveryId: 'old', communityDestinationId: 'forum',
    forumReplacement: { cleanup: 'delete' },
  };
  const destination = { creatorIdentityId: 'creator', communityDestinationId: 'forum', channelType: 15,
    provider: 'discord', deliveryMethod: 'webhook', remoteGuildId: 'guild' };
  const bot = { ...destination, communityDestinationId: 'bot', deliveryMethod: 'bot', status: 'active' };
  let checks = 0;
  const host = {
    getDestination: async () => destination,
    listCreatorDestinations: async creator => {
      assert.equal(creator, 'creator');
      assert.equal(checks, 1);
      return [bot];
    },
    admit: async (operation, targets) => {
      assert.equal(operation, 'delete_remote');
      assert.deepEqual(targets, [
        { type: 'creator', id: 'creator' },
        { type: 'publication', id: 'old' },
        { type: 'integration_connection', id: 'forum' },
      ]);
      if (++checks === 2) throw Error('Permission revoked');
    },
  };
  const cleanup = await loadDiscordForumCleanupDestination(old, host);
  assert.equal(cleanup.management, bot);
  await assert.rejects(cleanup.requireDeletion(old), /Permission revoked/);
  await assert.rejects(loadDiscordForumCleanupDestination(old, {
    ...host,
    getDestination: async () => ({ ...destination, creatorIdentityId: 'another' }),
    admit: () => assert.fail('A destination owned by another Creator must be rejected before admission'),
  }), /destination is unavailable/);
});

test('Discord cleanup uses bot authentication and adds the supplied audit reason only to deletes', async () => {
  const calls = [];
  const transport = createDiscordForumCleanupTransport(async (path, init) => {
    calls.push([path, init]);
    return { json: async () => ({ id: 'thread' }) };
  }, 'test-token', 'Discussion archived');
  assert.deepEqual(await transport.getThread('thread'), { id: 'thread' });
  await transport.patchThread('thread', { archived: true });
  assert.deepEqual(await transport.deleteThread('thread'), { id: 'thread' });
  assert.deepEqual(calls, [
    ['/channels/thread', { headers: { authorization: 'Bot test-token' } }],
    ['/channels/thread', { method: 'PATCH', headers: { authorization: 'Bot test-token', 'content-type': 'application/json' }, body: '{"archived":true}' }],
    ['/channels/thread', { method: 'DELETE', headers: { authorization: 'Bot test-token', 'x-audit-log-reason': 'Discussion archived' } }],
  ]);
});
