import assert from 'node:assert/strict';
import test from 'node:test';
import { renderCanonicalWorkToTumblrV1, TumblrValidationError } from '../dist/index.js';

test('canonical Tumblr rendering orders ready assets and keeps NPF metadata', () => {
  const asset = (assetId, position, status = 'ready') => ({
    assetId, kind: 'image', status, mimeType: 'image/png', identifier: assetId,
    attachment: { position, altText: assetId },
  });
  const input = {
    work: { title: ' Example ', tags: [' tag ', 'tag'] },
    assets: [asset('second', 2), asset('ignored', 0, 'pending'), asset('first', 1)],
    mode: 'full', state: 'queue', maxMediaBlocks: 2,
  };
  const result = renderCanonicalWorkToTumblrV1(input);
  assert.equal(result.content[0].text, 'Example');
  assert.deepEqual(result.content.slice(1).map(block => [block.media[0].identifier, block.alt_text]),
    [['first', 'first'], ['second', 'second']]);
  assert.deepEqual(result.tags, ['tag']);
  assert.throws(() => renderCanonicalWorkToTumblrV1({ ...input, maxMediaBlocks: 1 }), error =>
    error instanceof TumblrValidationError && error.code === 'media_limit');
});

test('Tumblr route media applies destination defaults before preparing assets', async () => {
  const { prepareTumblrWorkRouteMedia } = await import('../dist/index.js');
  const result = await prepareTumblrWorkRouteMedia({
    work: { title: 'Title', description: 'Description', tags: ['work'] },
    assets: [], mode: 'announcement', state: 'draft', maxMediaBlocks: 1,
  }, { includeTitle: false }, { includeDescription: true, appendDefaultTags: ['default'] }, async (post, selected) => {
    assert.deepEqual(post.content, [{ type: 'text', text: 'Description' }]);
    assert.deepEqual(post.tags, ['work', 'default']);
    assert.equal(selected, undefined);
    return ['prepared'];
  });
  assert.deepEqual(result.publishingImages, ['prepared']);
});

test('Tumblr blog refresh keeps the existing destination and publishing preferences after a rename', async () => {
  const { projectTumblrBlogDestination, updateTumblrBlogPreferences } = await import('../dist/index.js');
  const connector = { id: 'connector', creatorId: 'creator' };
  const previous = { id: 'existing', tumblrBlogId: 'provider-blog', identifier: 'old', workspaceEnabled: true,
    defaults: { postState: 'draft', appendDefaultTags: ['saved'] } };
  const refreshed = projectTumblrBlogDestination({ uuid: 'provider-blog', name: ' new ' }, connector, 'tenant', [previous], 'refresh');
  assert.equal(refreshed.id, 'existing');
  assert.equal(refreshed.identifier, 'new');
  assert.equal(refreshed.workspaceEnabled, true);
  const updated = updateTumblrBlogPreferences(refreshed, { defaults: { postState: 'invalid', includeTags: false } });
  assert.equal(updated.defaults.postState, 'draft');
  assert.deepEqual(updated.defaults.appendDefaultTags, ['saved']);
  assert.equal(updated.defaults.includeTags, false);
  assert.equal(projectTumblrBlogDestination({ name: 'another' }, connector, 'tenant', [], 'refresh').workspaceEnabled, false);
});

test('Tumblr submission binds image review to the prepared revision and records enqueue failure', async () => {
  const { buildPendingTumblrWorkPublication, enqueueTumblrWorkPublication, requireTumblrImageReview, tumblrImageFingerprint } =
    await import('../dist/index.js');
  const npf = { content: [], layout: [], tags: [], state: 'draft' };
  const images = [{ preparedVersion: 'v1' }];
  const revision = { revision: 1 };
  assert.throws(() => requireTumblrImageReview(revision, npf, images, undefined), /Preview/);
  const reviewed = tumblrImageFingerprint(revision, npf, images);
  requireTumblrImageReview(revision, npf, images, reviewed);
  assert.throws(() => requireTumblrImageReview({ revision: 2 }, npf, images, reviewed), /changed/);

  const pending = buildPendingTumblrWorkPublication({
    tenantId: 'tenant', creatorId: 'creator', workId: 'work', connectorId: 'connection', destinationId: 'blog', mode: 'announcement',
  }, { npf });
  assert.equal(pending.status, 'pending');
  assert.equal(await enqueueTumblrWorkPublication(pending, async () => { throw Error('queue busy'); }, async failed => {
    assert.equal(failed.id, pending.id);
    assert.equal(failed.status, 'failed');
    assert.deepEqual(failed.responseSnapshot, { errorType: 'platform', message: 'queue busy' });
  }), false);
});
