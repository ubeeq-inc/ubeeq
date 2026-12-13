import assert from 'node:assert/strict';
import test from 'node:test';
import { createDiscordEditTransport, executeReviewedDiscordEdit } from '../dist/index.js';

test('a failed create checkpoints ambiguity before sending the request', async () => {
  const operation = { completed: [], remoteMessageIds: [] };
  const progress = { attempted: false, creating: false };
  const checkpoints = [];
  const unavailable = Error('Discord response unavailable');
  await assert.rejects(executeReviewedDiscordEdit({
    canEditThread: false, canManagePins: false, channelId: 'channel', messageIds: [], remoteMessages: [],
  }, {
    draft: {}, planned: [{ payload: {}, uploads: [] }], targets: [undefined], pins: [false],
  }, operation, progress, {
    authorize: async () => {},
    checkpoint: async () => { checkpoints.push(structuredClone(operation)); },
    request: async method => {
      assert.equal(method, 'POST');
      assert.equal(checkpoints.length, 1);
      assert.equal(checkpoints[0].unknownCreate, true);
      throw unavailable;
    },
  }, JSON.stringify), unavailable);
  assert.equal(progress.attempted, true);
  assert.equal(progress.creating, true);
  assert.equal(operation.unknownCreate, true);
  assert.deepEqual(operation.remoteMessageIds, []);
});

test('webhook edits use webhook transport while pins and thread writes use their bot configuration', async () => {
  const requests = [];
  const transport = createDiscordEditTransport({
    channelId: 'thread', destination: { remoteChannelId: 'parent' }, sender: 'sender',
    webhook: { url: 'https://example.test/webhook' }, managementConfig: 'pins', threadConfig: 'threads',
  }, {
    botRequest: async (config, path, init) => { requests.push([config, path, init.method]); return Response.json({}); },
    webhookRequest: async (path, init) => { requests.push(['webhook', path, init.method]); return { id: 'message' }; },
  });
  assert.deepEqual(await transport.request('PATCH', 'message', { content: 'updated' }), { id: 'message' });
  await transport.updatePin('message', true);
  await transport.updateThread({ archived: true });
  assert.deepEqual(requests, [
    ['webhook', 'https://example.test/webhook/messages/message?wait=true&with_components=true&thread_id=thread', 'PATCH'],
    ['pins', '/channels/thread/messages/pins/message', 'PUT'],
    ['threads', '/channels/thread', 'PATCH'],
  ]);
});
