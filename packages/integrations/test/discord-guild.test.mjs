import assert from 'node:assert/strict';
import test from 'node:test';
import { readDiscordGuildChannels, readDiscordGuildPermissions } from '../dist/index.js';

test('guild discovery filters unsupported channel types and retains forum tags', async () => {
  const channels = await readDiscordGuildChannels('guild', 'test-token', async (path, init) => {
    assert.equal(path, '/guilds/guild/channels');
    assert.equal(init.headers.authorization, 'Bot test-token');
    return Response.json([
      { id: 'forum', type: 15, name: 'Forum', available_tags: [{ id: 'tag', name: 'Tag' }] },
      { id: 'category', type: 4, name: 'Category' },
    ]);
  });
  assert.deepEqual(channels.map(({ id, available_tags }) => ({ id, available_tags })), [
    { id: 'forum', available_tags: [{ id: 'tag', name: 'Tag' }] },
  ]);
});

test('member overrides take precedence over the guild and role overwrites', async () => {
  const responses = {
    '/users/@me': { id: 'bot' },
    '/guilds/guild/members/bot': { roles: ['role'] },
    '/guilds/guild/roles': [{ id: 'guild', permissions: '0' }, { id: 'role', permissions: '1024' }],
    '/guilds/guild/channels': [{
      id: 'channel', name: 'Channel', type: 0,
      permission_overwrites: [
        { id: 'guild', type: 0, allow: '0', deny: '1024' },
        { id: 'role', type: 0, allow: '1024', deny: '0' },
        { id: 'bot', type: 1, allow: '0', deny: '1024' },
      ],
    }],
  };
  const permissions = [[1024n, 'View Channels']];
  const result = await readDiscordGuildPermissions('guild', 'test-token', permissions, permissions,
    async path => Response.json(responses[path]));
  assert.deepEqual(result.missingServerPermissions, []);
  assert.deepEqual(result.channels[0].missingPermissions, ['View Channels']);
});
