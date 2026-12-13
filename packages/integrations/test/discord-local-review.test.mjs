import assert from 'node:assert/strict';
import test from 'node:test';
import { prepareDiscordLocalReview, resolveDiscordLocalReviewAction } from '../dist/index.js';

test('Discord local review reports structured changes and binds the selected action to the review', async () => {
  const ctx = {
    publication: {
      title: 'Old', sourceCollectionId: 'collection', sourceCollectionRevision: 1,
      works: [{ workId: 'old', revision: 1 }], batches: [],
    },
    row: { communityDeliveryId: 'delivery' },
    destination: { channelType: 15 },
    draft: {},
    works: [],
  };
  const review = await prepareDiscordLocalReview(ctx, { choice: 'replace', cleanup: 'delete' }, {
    sourceSignature: async () => 'source',
    getCollection: async () => ({ collectionId: 'collection', title: 'New', revision: 2 }),
    getCollectionWorkIds: async () => ['new'],
  }, JSON.stringify);

  assert.deepEqual(review.changes, [
    { kind: 'works', count: 1 },
    { kind: 'membership', added: 1, removed: 1 },
    { kind: 'title', previous: 'Old', current: 'New' },
    { kind: 'metadata' },
  ]);
  assert.deepEqual(review.draft.workIds, ['new']);
  assert.equal(review.draft.deletePreviousPost, true);
  assert.deepEqual(resolveDiscordLocalReviewAction(review, true, review.fingerprint), { action: 'forum' });
  assert.match(resolveDiscordLocalReviewAction(review, true, 'stale').error, /Review this Discord action again/);
});
