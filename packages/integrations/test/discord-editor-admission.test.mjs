import assert from 'node:assert/strict';
import test from 'node:test';
import { loadAdmittedDiscordEditorDelivery } from '../dist/index.js';

const delivery = {
  tenantId: 'tenant', provider: 'discord', creatorIdentityId: 'creator',
  communityDeliveryId: 'delivery', communityDestinationId: 'connection', status: 'sent',
};

test('Discord edit admission hides other tenants before checking Creator or destination access', async () => {
  await assert.rejects(loadAdmittedDiscordEditorDelivery('other-tenant', 'delivery', {
    getDelivery: async () => delivery,
    actorAllowed: () => assert.fail('Creator must belong to the requesting tenant'),
  }), { status: 404 });
});

test('Discord edit admission checks Creator, delivery and destination together', async () => {
  const destination = { creatorIdentityId: 'creator', communityDestinationId: 'connection' };
  const result = await loadAdmittedDiscordEditorDelivery('tenant', 'delivery', {
    getDelivery: async () => delivery,
    actorAllowed: async id => id === 'creator',
    getDestination: async id => id === 'connection' ? destination : undefined,
    destinationAvailable: async value => value === destination,
    requireAdmission: async targets => assert.deepEqual(targets, [
      { type: 'creator', id: 'creator' },
      { type: 'publication', id: 'delivery' },
      { type: 'integration_connection', id: 'connection' },
    ]),
  });
  assert.deepEqual(result, { row: delivery, destination });
});
