import assert from 'node:assert/strict';
import test from 'node:test';
import { resolveTumblrSession, TumblrNpfApiClient, TumblrNpfApiError } from '../dist/index.js';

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
