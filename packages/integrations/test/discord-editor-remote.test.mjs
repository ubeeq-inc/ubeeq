import assert from 'node:assert/strict';
import test from 'node:test';
import { findDiscordManagementDestination, loadDiscordEditorRemote } from '../dist/index.js';

const channel = '100000000000000001';
const message = '100000000000000002';
const parent = '100000000000000003';
const row = { remoteMessageId: message, remoteChannelId: channel, remoteThreadId: channel };
const destination = { remoteChannelId: parent, remoteGuildId: 'guild' };

test('Discord editor checks message authorship before reading the thread', async () => {
  await assert.rejects(loadDiscordEditorRemote(row, undefined, destination, {}, false, {
    getWebhook: () => undefined,
    isMissing: () => false,
    botGet: async (_config, path) => {
      if (path === '/users/@me') return { id: 'bot' };
      assert.equal(path, '/channels/' + channel + '/messages/' + message);
      return { id: message, channel_id: channel, author: { id: 'other-bot' } };
    },
  }), /This connection did not author/);
});

test('Discord editor scopes webhook messages to the thread and rejects a mismatched parent', async () => {
  await assert.rejects(loadDiscordEditorRemote(row, undefined, destination, {}, false, {
    getWebhook: () => ({ url: 'https://example.test/webhook', id: 'hook' }),
    getManagementConfig: async () => ({ bot: 'manager' }),
    isMissing: () => false,
    webhookGet: async url => {
      assert.equal(url, 'https://example.test/webhook/messages/' + message + '?thread_id=' + channel);
      return { id: message, channel_id: channel, webhook_id: 'hook' };
    },
    botGet: async (config, path) => {
      assert.equal(config.bot, 'manager');
      assert.equal(path, '/channels/' + channel);
      return { id: channel, parent_id: 'other-parent', guild_id: 'guild' };
    },
  }), /The thread no longer belongs/);
});

test('Discord management selects an active same-guild bot from the Creator destinations', () => {
  const bot = { provider: 'discord', deliveryMethod: 'bot', remoteGuildId: 'guild', status: 'active' };
  const wrongDestinations = [
    { ...bot, provider: 'other' },
    { ...bot, deliveryMethod: 'webhook' },
    { ...bot, remoteGuildId: 'other' },
    { ...bot, status: 'disabled' },
  ];
  assert.equal(findDiscordManagementDestination(wrongDestinations, 'guild'), undefined);
  assert.equal(findDiscordManagementDestination([...wrongDestinations, bot], 'guild'), bot);
});
