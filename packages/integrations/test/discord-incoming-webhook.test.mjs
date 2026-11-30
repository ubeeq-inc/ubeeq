import assert from 'node:assert/strict';
import test from 'node:test';
import { sendDiscordBotMessage, buildDiscordEditRequest, deliverDiscordWebhook, inspectIncomingDiscordWebhook, parseDiscordIncomingWebhookUrl, requestDiscordWebhook } from '../dist/index.js';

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

test('inspection verifies the webhook type, ID and target channel', async () => {
  const channel = '100000000000000002';
  const result = await inspectIncomingDiscordWebhook(url, async (target, init) => {
    assert.equal(target, url.replace('/api/', '/api/v10/'));
    assert.equal(init.method, 'GET');
    return { id, type: 1, channel_id: channel };
  });
  assert.equal(result.channelId, channel);
  await assert.rejects(inspectIncomingDiscordWebhook(url, async () => ({
    id: channel, type: 1, channel_id: channel,
  })), /Choose an incoming channel webhook/);
});

test('webhook response handling retains provider status, retry delay and code', async () => {
  class ApiError extends Error {
    constructor(status, message, retryAfter, code) {
      super(message);
      Object.assign(this, { status, retryAfter, code });
    }
  }
  await assert.rejects(requestDiscordWebhook(url, {}, async () => new Response(
    JSON.stringify({ retry_after: 2, code: 20028 }),
    { status: 429, headers: { 'retry-after': '2.5' } },
  ), ApiError), { status: 429, retryAfter: 2.5, code: 20028 });
  assert.equal(await requestDiscordWebhook(
    url, {}, async () => new Response(null, { status: 204 }), ApiError,
  ), undefined);
  await assert.rejects(requestDiscordWebhook(
    url, {}, async () => new Response('x'.repeat(1024 * 1024 + 1)), ApiError,
  ), /response could not be verified/);
});

test('edit requests scope webhook threads and preserve reviewed attachment names', async () => {
  const channel = '100000000000000002';
  const parent = '100000000000000003';
  const request = buildDiscordEditRequest({ channelId: channel, parentChannelId: parent, webhookUrl: url },
    'PATCH', id, { attachments: [{ id: 0, filename: 'reviewed.png' }] },
    [new Uint8Array([1, 2, 3])], [{ mime: 'image/png', filename: 'original.png' }]);
  assert.equal(request.path, url + '/messages/' + id + '?wait=true&with_components=true&thread_id=' + channel);
  assert.equal(request.init.body.get('files[0]').name, 'reviewed.png');
  assert.deepEqual(await request.init.body.get('files[0]').bytes(), new Uint8Array([1, 2, 3]));
  assert.deepEqual(buildDiscordEditRequest({ channelId: channel, parentChannelId: parent }, 'DELETE', id), {
    path: '/channels/' + channel + '/messages/' + id, init: { method: 'DELETE' },
  });
});

test('webhook delivery suppresses mentions and requires a verified Discord message ID', async () => {
  const result = await deliverDiscordWebhook(url, { webhookUsername: 'example' }, '@everyone', undefined, async (target, init) => {
    assert.equal(target, url.replace('/api/', '/api/v10/') + '?wait=true');
    assert.equal(init.method, 'POST');
    assert.deepEqual(JSON.parse(init.body), {
      content: '@everyone', username: 'example',
      allowed_mentions: { parse: [], users: [], roles: [], replied_user: false },
    });
    return { id };
  });
  assert.deepEqual(result, { id });
  await assert.rejects(deliverDiscordWebhook(url, {}, 'example', undefined, async () => ({
    id: 'unverified',
  })), /delivery could not be verified/);
});

test('bot messages use the authorized channel and suppress implicit mentions', async () => {
  const result = await sendDiscordBotMessage('channel/id', 'x'.repeat(2001), {
    title: 't'.repeat(257),
  }, 'test-token', async (path, init) => {
    assert.equal(path, '/channels/channel%2Fid/messages');
    assert.equal(init.headers.authorization, 'Bot test-token');
    const payload = JSON.parse(init.body);
    assert.equal(payload.content.length, 2000);
    assert.equal(payload.embeds[0].title.length, 256);
    assert.deepEqual(payload.allowed_mentions, { parse: [], users: [], roles: [], replied_user: false });
    return Response.json({ id });
  });
  assert.deepEqual(result, { id });
});
