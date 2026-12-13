import assert from 'node:assert/strict';
import test from 'node:test';
import { loadDiscordEditorContext } from '../dist/index.js';

test('Discord editor context normalizes remote state and delegates draft shaping', async () => {
  const publication = { id: 'publication' };
  const row = { discordPublication: publication };
  const destination = { communityDestinationId: 'destination' };
  const messages = [{ id: 'message', content: 'original' }];
  const thread = { id: 'thread', name: 'Topic', thread_metadata: { locked: true } };
  const currentAssetId = assetId => assetId;
  const files = new Map();
  const draft = { title: 'Platform draft' };
  const result = await loadDiscordEditorContext(row, destination, {
    getSender: async () => 'sender',
    loadRemote: async (sender, saved) => {
      assert.equal(sender, 'sender');
      assert.equal(saved, publication);
      return { messages, thread };
    },
    loadSources: async saved => {
      assert.equal(saved, publication);
      return { works: [], files, currentAssetId };
    },
    getEventAnnouncement: () => assert.fail('A saved publication does not need an event lookup'),
    buildDraft: (...args) => {
      assert.deepEqual(args, [publication, undefined, 'destination', thread, messages, currentAssetId]);
      return draft;
    },
  });
  assert.equal(result.remote.messages[0].content, 'original');
  assert.equal(result.remote.thread.locked, true);
  assert.equal(result.files, files);
  assert.equal(result.draft, draft);
});
