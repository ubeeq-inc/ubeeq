import assert from 'node:assert/strict';
import test from 'node:test';
import { bindDiscordPublicationDestination, dispatchDiscordAnnouncement, dispatchDiscordPublicationBatch } from '../dist/index.js';

test('first forum batch posts the reviewed message to a thread and checks the returned IDs', async () => {
  const parent = '100000000000000001';
  const thread = '100000000000000002';
  const id = '100000000000000003';
  const batch = { text: 'Reviewed message', files: [] };
  const publication = { title: 'Forum post', tags: [], batches: [batch] };
  const destination = { channelType: 15, remoteChannelId: parent };
  const result = await dispatchDiscordPublicationBatch(destination, publication, batch, [], {
    post: async (path, form) => {
      assert.equal(path, '/channels/' + parent + '/threads');
      const payload = JSON.parse(form.get('payload_json'));
      assert.equal(payload.name, 'Forum post');
      assert.equal(payload.message.content, 'Reviewed message');
      assert.deepEqual(payload.message.allowed_mentions.parse, []);
      return { id: thread, message: { id, content: 'Reviewed message' } };
    },
  });
  assert.equal(result.threadId, thread);
  assert.equal(result.messageId, id);
  await assert.rejects(dispatchDiscordPublicationBatch(destination, publication, batch, [], {
    post: async () => ({ id: parent, message: { id } }),
  }), /delivery could not be verified/);
});

test('destination binding selects forum layout and validates existing thread IDs', () => {
  const channel = '100000000000000001';
  const destination = { communityDestinationId: 'destination', remoteChannelId: channel };
  const publication = { tags: [] };
  bindDiscordPublicationDestination(publication, { ...destination, channelType: 15 }, {}, {});
  assert.equal(publication.layout, 'forum');
  assert.equal(publication.forum.channelId, channel);

  assert.throws(() => bindDiscordPublicationDestination({ tags: [] }, destination, {
    layout: 'existing_thread', threadId: channel,
  }, {}), /Enter a valid existing Discord thread ID/);
  assert.throws(() => bindDiscordPublicationDestination({ tags: [] }, destination, {
    layout: 'new_thread',
  }, {}), /requires the configured Discord bot/);
});

test('forum announcements send multipart attachments and verify the created thread', async () => {
  const destination = { channelType: 15, remoteChannelId: 'parent', remoteGuildId: 'guild' };
  const result = await dispatchDiscordAnnouncement(destination, {
    title: 'Announcement', tags: ['tag'], message: { content: 'Reviewed' },
    files: [{ bytes: new Uint8Array([1]), mime: 'image/png', filename: 'image.png' }],
  }, {
    postBot: async (path, init) => {
      assert.equal(path, '/channels/parent/threads');
      assert.deepEqual(JSON.parse(init.body.get('payload_json')), {
        name: 'Announcement', applied_tags: ['tag'], message: { content: 'Reviewed' },
      });
      assert.equal(init.body.get('files[0]').name, 'image.png');
      return { id: 'thread', message: { id: 'message' } };
    },
  });
  assert.equal(result.threadId, 'thread');
  assert.equal(result.url, 'https://discord.com/channels/guild/thread/message');
});
