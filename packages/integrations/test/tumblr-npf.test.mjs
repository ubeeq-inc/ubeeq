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
