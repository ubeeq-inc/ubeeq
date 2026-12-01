import assert from 'node:assert/strict';
import test from 'node:test';
import { advanceTumblrPublication, TumblrNpfApiError } from '../dist/index.js';

test('Tumblr worker persists retryable failures before enqueueing and never retries an ambiguous create', async () => {
  for (const ambiguous of [false, true]) {
    const publication = {
      id: 'publication', status: 'pending', creatorId: 'creator', connectorId: 'connector', destinationId: 'destination',
      requestSnapshot: { npf: { content: [{ type: 'text', text: 'post' }], state: 'draft', tags: [] } },
    };
    const events = [];
    await advanceTumblrPublication(publication.id, {
      tumblrHourlyRequestLimit: 1, tumblrDailyRequestLimit: 1, tumblrRetryBaseDelaySeconds: 5, tumblrPublishMaxAttempts: 2,
    }, {
      getPublication: async () => publication,
      claimPublication: async (_previous, next) => {
        assert.equal(next.status, 'publishing');
        events.push('claim');
        return true;
      },
      getConnector: async () => ({ id: 'connector', status: 'connected', creatorId: 'creator', ownership: 'creator_owned' }),
      getDestination: async () => ({ id: 'destination', creatorId: 'creator', connectorId: 'connector', identifier: 'blog' }),
      policyRules: () => [],
      allowsApplication: () => true,
      getApplication: () => ({ clientId: 'fixture' }),
      consumeQuota: async () => true,
      getGrant: async () => ({ accessToken: 'fixture' }),
      createPost: async () => {
        events.push('create');
        throw ambiguous ? new TypeError('lost response') : new TumblrNpfApiError('rate limit', 429, 12);
      },
      putPublication: async next => {
        assert.equal(next.status, ambiguous ? 'failed' : 'pending');
        assert.equal(next.responseSnapshot.errorType, ambiguous ? 'delivery_uncertain' : 'rate_limit');
        events.push('save');
      },
    }, {
      enqueue: async (_id, delay) => {
        assert.equal(delay, 12);
        events.push('enqueue');
      },
    }, {
      prepareMedia: async () => ({ files: [], dispose: async () => { events.push('dispose'); } }),
    });
    assert.deepEqual(events, ambiguous ? ['claim', 'create', 'save', 'dispose'] : ['claim', 'create', 'save', 'enqueue', 'dispose']);
  }
});
