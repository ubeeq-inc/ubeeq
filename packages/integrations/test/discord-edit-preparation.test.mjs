import assert from 'node:assert/strict';
import test from 'node:test';
import { prepareDiscordEditorEdit } from '../dist/index.js';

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
