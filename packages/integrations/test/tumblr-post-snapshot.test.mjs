import assert from 'node:assert/strict';
import test from 'node:test';
import { tumblrPostSnapshot } from '../dist/index.js';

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
