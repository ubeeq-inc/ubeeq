import assert from 'node:assert/strict';
import test from 'node:test';
import { indexDiscordEditReceipt, retireSupersededDiscordPublications } from '../dist/index.js';

test('Discord edit indexing preserves previous evidence and marks detached works removed', async () => {
  const existing = {
    active: { createdAt: 'original', sync: { remoteCursor: 'cursor' }, providerData: { evidence: 'preserved' } },
    detached: { status: 'live', providerData: { evidence: 'retained' } },
  };
  const writes = [];
  const warning = await indexDiscordEditReceipt({
    getPublication: async (tenantId, id) => {
      assert.equal(tenantId, 'tenant');
      return existing[id.replace('discord:delivery:', '')] ?? null;
    },
    upsertPublication: async publication => { writes.push(publication); },
  }, {
    tenantId: 'tenant', creatorId: 'creator', deliveryId: 'delivery', destinationId: 'destination',
    previousPublication: { works: [{ workId: 'active', revision: 1 }, { workId: 'detached', revision: 1 }] },
    receipt: {
      discordPublication: { mode: 'collection', threadId: 'thread', works: [{ workId: 'active', revision: 2 }] },
      createdAt: 'received', updatedAt: 'updated',
    },
    messages: [{ id: 'message' }],
  });

  assert.equal(warning, undefined);
  assert.equal(writes.length, 2);
  assert.equal(writes[0].remoteId, 'thread');
  assert.equal(writes[0].createdAt, 'original');
  assert.equal(writes[0].sync.remoteCursor, 'cursor');
  assert.equal(writes[0].sync.localRevision, 2);
  assert.deepEqual(writes[0].providerData, {
    evidence: 'preserved', mode: 'collection', communityDeliveryId: 'delivery', batchMessageIds: ['message'],
  });
  assert.deepEqual(writes[1], { status: 'removed', updatedAt: 'updated', providerData: { evidence: 'retained' } });
});

test('Discord forum retirement preserves provider data and skips entries already removed', async () => {
  const records = new Map([
    ['discord:old:live', { publicationId: 'discord:old:live', status: 'live', providerData: { receipt: 'existing' } }],
    ['discord:old:removed', { publicationId: 'discord:old:removed', status: 'removed' }],
  ]);
  const writes = [];
  const store = {
    getPublication: async (tenantId, id) => {
      assert.equal(tenantId, 'tenant');
      return records.get(id) ?? null;
    },
    upsertPublication: async publication => {
      writes.push(publication);
      records.set(publication.publicationId, publication);
    },
  };
  const original = { communityDeliveryId: 'old', discordPublication: {
    works: ['live', 'removed', 'missing'].map(workId => ({ workId })),
  } };

  await retireSupersededDiscordPublications(store, 'tenant', original, 'replacement');
  await retireSupersededDiscordPublications(store, 'tenant', original, 'replacement');

  assert.equal(writes.length, 1);
  assert.equal(writes[0].status, 'removed');
  assert.deepEqual(writes[0].providerData, { receipt: 'existing', supersededBy: 'replacement' });
});
