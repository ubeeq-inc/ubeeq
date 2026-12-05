import assert from 'node:assert/strict';
import test from 'node:test';
import { prepareDiscordEditReview, planDiscordMessageEdits, validateDiscordThreadEdit } from '../dist/index.js';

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

test('edit reviews bind the source revision and the actual uploaded rendition', async () => {
  const upload = { assetId: 'asset', workId: 'work', filename: 'original.png', size: 100, checksum: 'original',
    image: { filename: 'reviewed.png', sizeBytes: 10, checksumSha256: 'reviewed', custom: { sourceFileId: 'custom' } } };
  const result = await prepareDiscordEditReview({
    targets: ['message'], pins: [false], planned: [{ payload: { content: 'Reviewed' }, uploads: [upload] }],
  }, {
    creatorId: 'creator', sourceWorkIds: ['work'], messageIds: ['message'], destination: {},
  }, {
    getWork: async () => ({ creatorId: 'creator', revision: 7 }),
    requireAdmission: async targets => assert.deepEqual(targets.map(target => target.id), ['creator', 'work', 'asset', 'custom']),
  });
  assert.deepEqual(result.sources, [{ workId: 'work', revision: 7 }]);
  assert.deepEqual(result.proposed.messages[0].uploads, [
    { assetId: 'asset', filename: 'reviewed.png', bytes: 10, checksum: 'reviewed' },
  ]);
});
