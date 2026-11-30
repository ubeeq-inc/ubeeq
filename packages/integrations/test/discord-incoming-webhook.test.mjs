import assert from 'node:assert/strict';
import test from 'node:test';
import { parseDiscordIncomingWebhookUrl } from '../dist/index.js';

const id = '100000000000000001';
const token = 'a'.repeat(40);
const url = 'https://discord.com/api/webhooks/' + id + '/' + token;

test('canonicalizes the incoming webhook to the Discord v10 endpoint', () => {
  assert.deepEqual(parseDiscordIncomingWebhookUrl(' ' + url + ' '), {
    id, url: url.replace('/api/', '/api/v10/'),
  });
});

test('rejects unexpected hosts, URL credentials, and webhook suffixes', () => {
  for (const invalid of [
    url.replace('discord.com', 'discord.com.example.test'),
    url.replace('discord.com', 'user@discord.com'),
    url + '?wait=true',
    url + '/messages/' + id,
  ]) assert.throws(() => parseDiscordIncomingWebhookUrl(invalid), /Discord channel webhook/);
});
