import assert from 'node:assert/strict';
import test from 'node:test';
import { buildDiscordEditMessageDrafts, retainDiscordPublishedImages } from '../dist/index.js';

test('reviewed edits retain the previously published image and its attachment metadata', () => {
  const original = { assetId: 'old', workId: 'work', mime: 'image/png', checksum: 'original' };
  const previous = { batches: [{ text: 'old', files: [original], remoteSnapshot: { attachments: [{ id: 'remote' }] } }] };
  const edited = { batches: [{ text: 'new', files: [{ ...original, assetId: 'new', checksum: 'replacement' }] }] };
  retainDiscordPublishedImages(edited, previous, () => [{ assetId: 'old', replacedByAssetId: 'new' }]);
  assert.equal(edited.batches[0].files[0], original);
  const drafts = buildDiscordEditMessageDrafts(edited, previous, [{
    attachments: [{ id: 'remote', filename: 'SPOILER_image.png', description: 'Alt text' }],
  }], false);
  assert.deepEqual(drafts[0].attachments, [{ id: 'remote', description: 'Alt text', is_spoiler: true }]);
});
