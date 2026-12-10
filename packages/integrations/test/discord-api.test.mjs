import assert from 'node:assert/strict';
import test from 'node:test';
import { DiscordApiError, requestDiscordApi } from '../dist/index.js';

test('Discord API requests use the injected transport and preserve structured provider errors', async () => {
  const init = { method: 'GET' };
  await assert.rejects(requestDiscordApi('https://discord.test/api/v10/', '/users/@me', init,
    async (url, options) => {
      assert.equal(url, 'https://discord.test/api/v10/users/@me');
      assert.equal(options, init);
      return new Response(JSON.stringify({ message: 'Slow down', code: 20028, retry_after: 0.2 }), {
        status: 429,
      });
    },
  ), error => {
    assert.ok(error instanceof DiscordApiError);
    assert.equal(error.status, 429);
    assert.equal(error.code, 20028);
    assert.equal(error.message, 'Slow down');
    assert.equal(error.retryAfterSeconds, 0.2);
    return true;
  });
});
