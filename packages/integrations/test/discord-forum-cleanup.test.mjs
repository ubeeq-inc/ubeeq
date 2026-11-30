import assert from 'node:assert/strict';
import test from 'node:test';
import { cleanupSharedDiscordForum } from '../dist/index.js';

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
