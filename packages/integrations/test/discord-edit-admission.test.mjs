import assert from 'node:assert/strict';
import test from 'node:test';
import { authorizeReviewedDiscordEdit } from '../dist/index.js';

const destination = { communityDestinationId: 'destination', channel: 'channel' };
const context = { row: { creatorIdentityId: 'creator', communityDeliveryId: 'delivery' }, destination };
const prepared = { sources: [{ workId: 'work', revision: 2 }], draft: { refreshShareImages: true },
  planned: [{ uploads: [{ assetId: 'asset' }] }] };

test('Discord reauthorization stops edits when the reviewed destination has changed', async () => {
  await assert.rejects(authorizeReviewedDiscordEdit(context, prepared, {
    actorAllowed: async () => true,
    destinationAvailable: async () => true,
    currentDestination: async () => ({ ...destination, channel: 'different channel' }),
    getWork: () => assert.fail('A changed destination must stop the edit before further checks'),
  }, JSON.stringify), /Discord connection changed/);
});

test('Discord image refresh rechecks the reviewed assets and delivery scope', async () => {
  const targets = [];
  await authorizeReviewedDiscordEdit(context, prepared, {
    actorAllowed: async () => true,
    destinationAvailable: async () => true,
    currentDestination: async () => destination,
    getWork: async () => ({ revision: 2 }),
    requireAdmission: async scope => { targets.push(scope.map(target => target.id)); },
    safetyAllows: async () => true,
    prepare: () => assert.fail('An image refresh uses its reviewed asset identities'),
  }, JSON.stringify);
  assert.deepEqual(targets, [['creator', 'work', 'asset'], ['creator', 'delivery', 'destination']]);
});
