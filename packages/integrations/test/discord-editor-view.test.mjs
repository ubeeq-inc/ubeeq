import assert from 'node:assert/strict';
import test from 'node:test';
import { getDiscordEditorCapabilities, prepareDiscordEditorView } from '../dist/index.js';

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
