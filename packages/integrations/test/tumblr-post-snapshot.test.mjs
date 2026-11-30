import assert from 'node:assert/strict';
import test from 'node:test';
import { buildTumblrEditorDraft, primaryTumblrMedia, tumblrContentMedia, tumblrPostSnapshot } from '../dist/index.js';

test('Tumblr snapshots preserve the string identifier and normalize scheduled posts for review', () => {
  assert.deepEqual(tumblrPostSnapshot({
    id: 9007199254740992,
    id_string: '9007199254740993',
    state: 'queued',
    queued_state: 'scheduled',
    scheduled_publish_time: '2027-01-01T00:00:00Z',
    notes: 42,
  }), {
    id: '9007199254740993', content: [], layout: [], tags: [], state: 'queue',
    publish_on: '2027-01-01T00:00:00Z', source_url: '', slug: '', date: undefined,
    interactability_reblog: 'everyone',
  });
});

test('Tumblr edit drafts prefer saved render media and use the provider schedule', () => {
  const content = [
    { type: 'text', subtype: 'heading1', text: 'Title' },
    { type: 'image', media: [{ url: 'first' }, { url: 'alternate' }] },
    { type: 'video', media: { url: 'video' } },
  ];
  const snapshot = tumblrPostSnapshot({ content, publish_on: 1, state: 'queued' });
  const draft = buildTumblrEditorDraft(snapshot, {
    workId: 'original', status: 'queued', requestSnapshot: {
      sourceWorks: [{ workId: 'saved' }],
      renderMedia: [{ assetId: 'rendered' }], media: [{ assetId: 'old' }],
      editIntent: { state: 'draft', title: 'Reviewed title' },
    },
  });
  assert.equal(draft.title, 'Reviewed title');
  assert.equal(draft.state, 'queue');
  assert.equal(draft.publishOn, '1970-01-01T00:00:01.000Z');
  assert.deepEqual(draft.workIds, ['saved']);
  assert.deepEqual(draft.selectedAssetIds, ['rendered']);
  assert.deepEqual(primaryTumblrMedia(content).map(item => item.url), ['first', 'video']);
  assert.deepEqual(tumblrContentMedia(content).map(item => item.url), ['first', 'alternate', 'video']);
});
