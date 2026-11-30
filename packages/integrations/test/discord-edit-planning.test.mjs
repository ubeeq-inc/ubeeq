import assert from 'node:assert/strict';
import test from 'node:test';
import { planDiscordMessageEdits, validateDiscordThreadEdit } from '../dist/index.js';

test('message editing rejects foreign messages and keeps the forum starter', () => {
  const context = { advanced: true, forum: true, hasPublication: true, canManagePins: true,
    messageIds: ['starter', 'reply'], messages: [], files: new Map() };
  assert.throws(() => planDiscordMessageEdits([{ id: 'foreign' }], context), /Only messages from this publication/);
  assert.throws(() => planDiscordMessageEdits([{ id: 'reply' }], context), /Keep the forum starter/);
});

test('thread edits validate tags against the destination and normalize the title', () => {
  const tag = '100000000000000001';
  const input = { name: ' Forum thread ', applied_tags: [tag], auto_archive_duration: 1440 };
  assert.throws(() => validateDiscordThreadEdit(input, true, { channelType: 15, forumTags: [] }), /tag is unavailable/);
  const planned = validateDiscordThreadEdit(input, true, { channelType: 15, forumTags: [{ id: tag }] });
  assert.equal(planned.name, 'Forum thread');
  assert.deepEqual(planned.applied_tags, [tag]);
});
