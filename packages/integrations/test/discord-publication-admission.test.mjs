import assert from 'node:assert/strict';
import test from 'node:test';
import { checkDiscordPublicationAdmission } from '../dist/index.js';

test('Discord publication admission checks the creator, connection, works and source assets', async () => {
  const subject = { tenantId: 'tenant', creatorIdentityId: 'creator', userId: 'actor' };
  const destination = { communityInstallationId: 'installation', communityDestinationId: 'destination',
    discordBotConnectionId: 'bot', remoteChannelId: 'channel', creatorIdentityId: 'creator', provider: 'discord' };
  const publication = { mode: 'collection', tags: [], works: [{ workId: 'work', revision: 1 }],
    batches: [{ files: [{ assetId: 'asset', image: { custom: { sourceFileId: 'source' } } }] }] };
  await checkDiscordPublicationAdmission(subject, publication, destination, {
    actorAllowed: async () => true,
    destinationAvailable: async () => true,
    getWork: async () => ({ creatorId: 'creator', revision: 1, status: 'ready' }),
    evaluate: async targets => {
      assert.deepEqual(targets, [
        { type: 'creator', id: 'creator' },
        { type: 'integration_connection', id: 'installation' },
        { type: 'integration_connection', id: 'bot' },
        { type: 'integration_connection', id: 'destination' },
        { type: 'work', id: 'work' },
        { type: 'asset', id: 'asset' },
        { type: 'asset', id: 'source' },
      ]);
      return { allowed: true };
    },
  });
});
