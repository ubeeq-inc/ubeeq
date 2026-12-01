import assert from 'node:assert/strict';
import { createHmac } from 'node:crypto';
import test from 'node:test';
import { issueTumblrOAuthState, verifyTumblrOAuthState } from '../dist/index.js';

test('Tumblr OAuth state preserves the existing signed format and expires', () => {
  const scope = { userId: 'user', creatorId: 'creator', connectorId: 'connector', ownership: 'managed' };
  const secret = 'fixture-key';
  const payload = Buffer.from(JSON.stringify({ ...scope, expiresAt: 2000, nonce: 'legacy-nonce' })).toString('base64url');
  const signature = createHmac('sha256', secret).update(payload).digest('base64url');
  assert.equal(verifyTumblrOAuthState(`${payload}.${signature}`, secret, 1500).nonce, 'legacy-nonce');
  const issued = issueTumblrOAuthState(scope, secret, 1, 1000);
  assert.equal(verifyTumblrOAuthState(issued, secret, 1500).creatorId, 'creator');
  assert.throws(() => verifyTumblrOAuthState(issued, secret, 2001), /expired/);
  assert.throws(() => verifyTumblrOAuthState(issued, 'wrong-key', 1500), /invalid/);
});
