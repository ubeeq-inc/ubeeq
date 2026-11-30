import assert from 'node:assert/strict';
import test from 'node:test';
import { buildDiscordEditorDraft, getDiscordEditorCapabilities, prepareDiscordEditorView } from '../dist/index.js';

test('forum edits require thread management for replacement and block inline image replacement', () => {
  const context = { publication: {}, destination: { channelType: 15 }, row: { editOperation: { state: 'failed', unknownCreate: true } } };
  assert.deepEqual(getDiscordEditorCapabilities(context, true), {
    forumPublication: true, forumReplaceable: false, canReplaceImages: false,
    busy: true, threadEditable: false, pinEditable: false,
  });
  assert.equal(getDiscordEditorCapabilities({ ...context, threadConfig: {} }, true).forumReplaceable, true);
  assert.equal(getDiscordEditorCapabilities({ ...context, destination: { channelType: 0 } }, true).canReplaceImages, true);
});

test('Discord editor refreshes stale single-work titles and uses the explicit image refresh when requested', async () => {
  const context = {
    publication: { works: [{ workId: 'work', metadataRevision: 'old' }] },
    works: [{ work: { workId: 'work' } }],
    draft: { title: 'Saved' },
  };
  const host = {
    getEffectiveWork: async () => ({ title: 'Current', tags: [], destinationMetadataRevision: 'new' }),
    refreshDraft: async () => ({ draft: { title: 'Refreshed images' } }),
  };
  await prepareDiscordEditorView(context, false, host);
  assert.equal(context.draft.title, 'Current');
  await prepareDiscordEditorView(context, true, host);
  assert.equal(context.draft.title, 'Refreshed images');
});

test('Discord editor draft uses current attachments and clears one-shot refresh settings', () => {
  const publication = {
    title: 'Saved', mode: 'collection', tags: [], works: [{ workId: 'work' }],
    editIntent: { description: 'Saved description', refreshShareImages: true, imageSizing: 'crop' },
    batches: [{ files: [
      { assetId: 'previous', workId: 'work' },
      { assetId: 'current', workId: 'work' },
      { assetId: 'cover', workId: 'work', collectionCover: {} },
    ] }],
  };
  const messages = [{ id: 'message', flags: 4, attachments: [{ id: 'attachment', filename: 'SPOILER_cat.png' }] }];
  const draft = buildDiscordEditorDraft(publication, undefined, 'destination', undefined, messages, () => 'current', 'Open');
  assert.deepEqual(draft.assetIds, ['current']);
  assert.equal(draft.description, 'Saved description');
  assert.equal(draft.primaryLabel, 'Open');
  assert.equal(draft.refreshShareImages, undefined);
  assert.equal(draft.imageSizing, 'inherit');
  assert.equal(draft.messages[0].suppressEmbeds, true);
  assert.equal(draft.messages[0].attachments[0].is_spoiler, true);
});
