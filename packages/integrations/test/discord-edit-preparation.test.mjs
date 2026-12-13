import assert from 'node:assert/strict';
import test from 'node:test';
import { findDiscordEditPreflightConflict, isDiscordEditorEditConfirmed, prepareDiscordEditorEdit, reviewDiscordEditorEdit } from '../dist/index.js';

test('forum image changes require the replacement flow before regenerating assets', async () => {
  await assert.rejects(
    prepareDiscordEditorEdit({ destination: { channelType: 15 } }, { refreshShareImages: true }, {
      refreshShareImages: () => assert.fail('Forum edits must not regenerate images'),
    }, JSON.stringify),
    /Replace the forum post to update its images/,
  );
});

test('advanced edits still recheck the original publication sources', async () => {
  const work = { workId: 'work', creatorId: 'creator', revision: 2 };
  const denied = Error('Admission denied');
  const original = { works: [{ workId: 'work', revision: 1 }], tags: ['old'] };
  await assert.rejects(
    prepareDiscordEditorEdit({
      row: { creatorIdentityId: 'creator' }, destination: { channelType: 15 }, publication: original,
    }, { advanced: true, messages: [{}], thread: { applied_tags: ['new'] } }, {
      actorAllowed: async () => true,
      getWork: async id => {
        assert.equal(id, work.workId);
        return work;
      },
      admit: async publication => {
        assert.deepEqual(publication.works, [{ workId: 'work', revision: 2 }]);
        assert.deepEqual(publication.tags, ['new']);
        throw denied;
      },
    }, JSON.stringify),
    denied,
  );
  assert.deepEqual(original.works, [{ workId: 'work', revision: 1 }]);
});

test('Discord preflight blocks remote drift and interrupted message creation', () => {
  const context = {
    row: {},
    publication: { batches: [{ remoteSnapshot: { content: 'saved' } }] },
    remote: { messages: [{ content: 'changed' }] },
  };
  assert.equal(findDiscordEditPreflightConflict(context, false, JSON.stringify), undefined);
  assert.match(findDiscordEditPreflightConflict(context, true, JSON.stringify), /differ from their saved publication/);
  assert.match(findDiscordEditPreflightConflict({
    ...context, row: { editOperation: { state: 'failed', unknownCreate: true } },
  }, false, JSON.stringify), /interrupted message creation/);
});

test('Discord edit confirmation is bound to the reviewed source and remote state', () => {
  const context = { row: { id: 'delivery' }, remote: ['saved'] };
  const prepared = { sources: ['original'], proposed: ['updated'], draft: {} };
  const review = reviewDiscordEditorEdit(context, prepared, JSON.stringify);
  const confirmation = { confirmed: true, fingerprint: review.fingerprint };
  assert.equal(isDiscordEditorEditConfirmed(review, confirmation, false), true);
  const changed = reviewDiscordEditorEdit(context, { ...prepared, sources: ['replacement'] }, JSON.stringify);
  assert.equal(isDiscordEditorEditConfirmed(changed, confirmation, false), false);
});
