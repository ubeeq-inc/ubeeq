import assert from 'node:assert/strict';
import test from 'node:test';
import { discordMessageSnapshot, discordThreadSnapshot } from '../dist/index.js';

test('Discord message snapshots ignore expiring media signatures and preserve reviewed content', () => {
  const message = { id: 'message', channel_id: 'channel', flags: 4, content: 'reviewed',
    embeds: [{ image: { url: 'https://cdn.example.test/image?signature=old' } }],
    attachments: [{ id: 'file', filename: 'SPOILER_image.png', size: 5 }] };
  const snapshot = discordMessageSnapshot(message);
  message.embeds[0].image.url = 'https://cdn.example.test/image?signature=new';
  assert.deepEqual(discordMessageSnapshot(message), snapshot);
  assert.equal(snapshot.attachments[0].is_spoiler, true);
  assert.equal(snapshot.content, 'reviewed');
});

test('Discord thread snapshots preserve editable settings', () => {
  assert.deepEqual(discordThreadSnapshot({ id: 'thread', name: 'Thread',
    applied_tags: ['tag'], thread_metadata: { archived: true, auto_archive_duration: 60 } }), {
    id: 'thread', name: 'Thread', applied_tags: ['tag'], archived: true, locked: false, auto_archive_duration: 60,
  });
});
