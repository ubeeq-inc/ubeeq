import assert from 'node:assert/strict';
import test from 'node:test';
import { classifyTumblrDeliveryFailure, tumblrDeliveryRecord, tumblrPublishRetryDelay, resolveTumblrPublishingGrant, resolveTumblrSession, TumblrNpfApiClient, TumblrNpfApiError } from '../dist/index.js';

test('Tumblr NPF updates preserve post IDs and propagate retry instructions', async () => {
  const client = new TumblrNpfApiClient({ clientId: 'fixture', clientSecret: 'fixture', redirectUri: 'https://example.test' },
    'https://api.example.test', async (url, init) => {
      assert.equal(url, 'https://api.example.test/v2/blog/test%2Fblog/posts/9007199254740993');
      assert.equal(init.method, 'PUT');
      assert.equal(init.redirect, 'error');
      assert.equal(init.headers.authorization, 'Bearer fixture');
      assert.equal(JSON.parse(init.body).tags, 'one,two');
      return Response.json({ meta: { msg: 'Retry later' } }, { status: 429, headers: { 'retry-after': '12' } });
    });
  await assert.rejects(client.updatePost('test/blog', '9007199254740993', {
    content: [], layout: [], state: 'draft', tags: ['one', 'two'],
  }, 'fixture'), error => error instanceof TumblrNpfApiError && error.retryable && error.retryAfterSeconds === 12);
});

test('Tumblr session rechecks the grant under the host refresh lock', async () => {
  const stale = { status: 'connected', grant: { accessToken: 'old', refreshToken: 'refresh', scopes: ['write'], expiresAt: '2000-01-01' } };
  const rotated = { status: 'connected', grant: { accessToken: 'current', scopes: ['write'] } };
  let current = stale;
  const result = await resolveTumblrSession({
    loadConnector: async () => current,
    createClient: () => ({ refreshAccessToken: () => assert.fail('Another worker already rotated the token') }),
    readGrant: connector => connector.grant,
    withRefresh: async (connector, refresh) => {
      assert.equal(connector, stale);
      current = rotated;
      return refresh(current);
    },
    persistGrant: () => assert.fail('The already-rotated grant must not be persisted again'),
  });
  assert.equal(result.connector, rotated);
  assert.equal(result.grant.accessToken, 'current');
});

test('Tumblr publishing uses the current grant under the lock and persists a rotation before returning it', async () => {
  const expired = { accessToken: 'old', scopes: ['write'], expiresAt: '2000-01-01' };
  const reloaded = { ...expired, refreshToken: 'current-token' };
  let stored;
  const host = {
    readGrant: connector => connector,
    withRefresh: (_connector, refresh) => refresh(reloaded),
    rotate: async token => {
      assert.equal(token, 'current-token');
      return { accessToken: 'rotated', scopes: [] };
    },
    persistGrant: async (connector, grant) => {
      assert.equal(connector, reloaded);
      stored = grant;
    },
  };
  assert.equal(await resolveTumblrPublishingGrant(expired, host), stored);
  assert.equal(stored.refreshToken, 'current-token');
  assert.deepEqual(stored.scopes, ['write']);
  assert.equal(await resolveTumblrPublishingGrant(expired, {
    ...host,
    withRefresh: (_connector, refresh) => refresh(stored),
    rotate: () => assert.fail('An already-rotated grant must be reused'),
  }), stored);
});

test('Tumblr delivery keeps ambiguous creates out of retries and preserves exact receipt IDs', () => {
  const lostResponse = new TypeError('network');
  assert.deepEqual(classifyTumblrDeliveryFailure(lostResponse, undefined, true), {
    uncertain: true, retryable: false, errorType: 'delivery_uncertain',
  });
  const rateLimited = new TumblrNpfApiError('rate limited', 429, 30);
  assert.deepEqual(classifyTumblrDeliveryFailure(rateLimited, rateLimited, true), {
    uncertain: false, retryable: true, errorType: 'rate_limit',
  });
  assert.equal(tumblrPublishRetryDelay(10, 3, rateLimited.retryAfterSeconds), 30);
  assert.equal(tumblrPublishRetryDelay(10, 3), 40);
  const receipt = tumblrDeliveryRecord({ id_string: '9007199254740993', id: 9007199254740992 }, 'draft');
  assert.equal(receipt.tumblrPostId, '9007199254740993');
  assert.equal(receipt.tumblrReviewUrl, 'https://www.tumblr.com/edit/9007199254740993');
});
