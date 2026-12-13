import assert from 'node:assert/strict';
import test from 'node:test';
import { loadDiscordEditorMessages } from '../dist/index.js';

const original = '100000000000000001';
const replacement = '100000000000000002';
const channel = '100000000000000003';

test('saved review uses checkpoint order and reconstructs messages without remote reads', async () => {
  const result = await loadDiscordEditorMessages(
    { editOperation: { state: 'applying', remoteMessageIds: [replacement, original] } },
    { batches: [{ messageId: original, text: 'Saved message' }] },
    channel, true, () => assert.fail('Saved review must avoid Discord'), () => false,
  );
  assert.deepEqual(result.messageIds, [replacement, original]);
  assert.deepEqual(result.messages.map(message => message.content), ['', 'Saved message']);
  assert.ok(result.messages.every(message => message.channel_id === channel));
});

test('live review skips missing messages only when a checkpoint exists', async () => {
  const missing = Error('Discord message missing');
  const readMessage = async id => {
    if (id === original) throw missing;
    return { id };
  };
  const isMissing = error => error === missing;
  const result = await loadDiscordEditorMessages(
    { editOperation: { state: 'applying', remoteMessageIds: [original, replacement] } },
    undefined, channel, false, readMessage, isMissing,
  );
  assert.deepEqual(result.messageIds, [replacement]);
  await assert.rejects(loadDiscordEditorMessages(
    { remoteMessageId: original }, undefined, channel, false, readMessage, isMissing,
  ), missing);
});
