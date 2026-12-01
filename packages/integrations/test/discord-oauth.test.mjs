import assert from 'node:assert/strict';
import test from 'node:test';
import { buildDiscordGuildAuthorizeUrl, exchangeDiscordOAuthCode, readDiscordOAuthUser } from '../dist/index.js';

const config = { discordClientId: 'client', discordClientSecret: 'test-secret', discordOAuthRedirectUri: 'https://example.test/callback' };

test('Discord authorization targets a guild and preserves host-selected permissions and state', () => {
  const url = new URL(buildDiscordGuildAuthorizeUrl(config, 'state+token', 16));
  assert.equal(url.origin, 'https://discord.com');
  assert.equal(url.searchParams.get('integration_type'), '0');
  assert.equal(url.searchParams.get('permissions'), '16');
  assert.equal(url.searchParams.get('state'), 'state+token');
  assert.equal(url.searchParams.has('client_secret'), false);
});

test('Discord OAuth exchanges the code and verifies a personal account through injected transport', async () => {
  await exchangeDiscordOAuthCode(config, 'code', async (path, init) => {
    assert.equal(path, '/oauth2/token');
    assert.equal(init.body.get('redirect_uri'), config.discordOAuthRedirectUri);
    assert.equal(init.body.get('code'), 'code');
    return Response.json({ access_token: 'token' });
  });
  await assert.rejects(readDiscordOAuthUser('token', async (path, init) => {
    assert.equal(path, '/users/@me');
    assert.equal(init.headers.authorization, 'Bearer token');
    return Response.json({ id: '100000000000000001', bot: true });
  }), /did not verify a personal account/);
});
