import assert from 'node:assert/strict';
import test from 'node:test';
import { evaluateTumblrEligibility } from '../dist/index.js';

test('Tumblr eligibility evaluates supplied rules and gives platform restrictions precedence', () => {
  const managed = { id: 'managed', source: 'managed_connector', declaration: 'aiGenerated',
    effect: 'creator_owned_required', message: 'Use a Creator connection' };
  const platform = { id: 'platform', source: 'tumblr_api', declaration: 'graphicViolence',
    effect: 'platform_ineligible', message: 'Provider rejected this category' };
  assert.equal(evaluateTumblrEligibility({ aiGenerated: true }, 'creator_owned', [managed]).allowed, true);
  assert.equal(evaluateTumblrEligibility({ aiGenerated: true }, 'managed', [managed]).allowed, false);
  assert.deepEqual(evaluateTumblrEligibility({ aiGenerated: true, graphicViolence: true }, 'creator_owned', [managed, platform]), {
    allowed: false, eligibility: 'platform_ineligible',
    reasons: [{ ruleId: 'platform', source: 'tumblr_api', message: 'Provider rejected this category' }],
  });
  assert.equal(evaluateTumblrEligibility({ graphicViolence: true }, 'managed', []).allowed, true);
});
