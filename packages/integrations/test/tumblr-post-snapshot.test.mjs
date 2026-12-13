import assert from 'node:assert/strict';
import test from 'node:test';
import { buildTumblrEditReceipt, buildTumblrEditorDraft, describeTumblrEditFailure, listTumblrEditorPublications, loadTumblrEditorContext, executeReviewedTumblrEdit, prepareTumblrEditCandidate, prepareTumblrEditContent, reconcileTumblrEdit, reserveTumblrEdit, reviewTumblrEdit, primaryTumblrMedia, tumblrContentMedia, tumblrEditContentForUpload, tumblrPostSnapshot, validateTumblrEditorDraft, verifyTumblrEditReadback } from '../dist/index.js';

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

test('Tumblr editor rejects unavailable media and scheduling outside the queue', () => {
  const context = {
    publication: { workId: 'original' },
    options: [
      { work: { workId: 'original' }, assets: [{ assetId: 'old', status: 'ready', replacedByAssetId: 'new' }] },
      { work: { workId: 'chosen' }, assets: [{ assetId: 'new', status: 'ready' }] },
    ],
  };
  const input = { title: 'Title', description: '', state: 'queue', workIds: ['chosen'], selectedAssetIds: ['new'], publishOn: '2999-01-01' };
  const validators = { editUrl: () => '', editLinks: () => [], editTags: () => [] };
  assert.equal(validateTumblrEditorDraft(context, input, validators).mode, 'selected_assets');
  assert.throws(() => validateTumblrEditorDraft(context, { ...input, selectedAssetIds: ['old'] }, validators), /Select available media/);
  assert.throws(() => validateTumblrEditorDraft(context, { ...input, state: 'draft' }, validators), /future date and the Tumblr queue state/);
});

test('Tumblr edits reuse verified remote media and reject unsupported advanced media', () => {
  const saved = { identifier: 'fixture', url: 'original', assetId: 'asset', checksumSha256: 'checksum', objectKey: 'key' };
  const remoteContent = [{ type: 'image', media: [{ url: 'tumblr-copy' }] }];
  const options = {
    tags: [], sourceUrl: '', secondary: [], renderMedia: [saved], previousMedia: [saved],
    remoteContent, selectedContent: [], mediaLimit: 5, editUrl: value => value,
  };
  const generated = { content: [{ type: 'image', media: [{ identifier: 'fixture', url: 'original' }] }], layout: [] };
  const result = prepareTumblrEditContent(generated, { state: 'draft' }, options);
  assert.equal(result.content[0].media[0].url, 'tumblr-copy');
  assert.deepEqual(tumblrEditContentForUpload(result, remoteContent).content, []);
  assert.throws(() => prepareTumblrEditContent({ content: [], layout: [] }, {
    advanced: true, content: [{ type: 'image', media: [{ url: 'unreviewed' }] }], layout: [],
  }, options), /Advanced media must be retained/);
});

test('Tumblr edit readback accepts new provider media URLs and rejects retained media swaps', () => {
  const image = url => ({ type: 'image', media: [{ url }] });
  const previous = [image('retained'), image('replaced')];
  const expected = { content: [image('retained'), image('upload')], state: 'draft', tags: ['tag'] };
  const remote = tumblrPostSnapshot({ ...expected, id_string: 'post', content: [image('retained'), image('new-provider-url')] });
  assert.doesNotThrow(() => verifyTumblrEditReadback('post', expected, remote, previous, JSON.stringify));
  assert.throws(() => verifyTumblrEditReadback('post', expected, { ...remote, content: previous }, previous, JSON.stringify), /media replacement or ordering/);
  assert.throws(() => verifyTumblrEditReadback('post', expected, { ...remote, tags: [] }, previous, JSON.stringify), /requested post state/);
});

test('Tumblr edit execution checks the baseline before writing and marks ambiguous writes', async () => {
  const baseline = { id_string: 'post', state: 'draft', tags: [], content: [] };
  const expected = { state: 'published', tags: [], content: [] };
  const steps = [];
  let current = baseline;
  const input = {
    postId: 'post', expected, previousContent: [],
    reviewedRemoteHash: JSON.stringify(tumblrPostSnapshot(baseline)),
  };
  const host = {
    authorize: async () => { steps.push('admit'); return true; },
    read: async () => { steps.push('read'); return current; },
    markAttempted: () => { steps.push('attempt'); },
    write: async post => {
      steps.push('write');
      assert.equal(steps.at(-2), 'attempt');
      current = { ...baseline, ...post };
    },
  };
  await assert.rejects(executeReviewedTumblrEdit({ ...input, reviewedRemoteHash: 'stale' }, host, JSON.stringify), /changed after review/);
  assert.deepEqual(steps.splice(0), ['admit', 'read']);
  assert.equal((await executeReviewedTumblrEdit(input, host, JSON.stringify)).state, 'published');
  assert.deepEqual(steps, ['admit', 'read', 'attempt', 'write', 'read']);
});

test('Tumblr reconciliation protects active edits and records observed state conditionally', async () => {
  const remote = tumblrPostSnapshot({ id_string: 'post' });
  const active = { editOperation: { state: 'applying', startedAt: new Date().toISOString() } };
  assert.equal((await reconcileTumblrEdit(active, remote, true, () => assert.fail('Active edit'))).status, 409);
  const stale = { editRevision: 3, editOperation: { state: 'applying', startedAt: '2000-01-01' }, responseSnapshot: { evidence: 'retain' } };
  assert.equal((await reconcileTumblrEdit(stale, remote, true, async () => false)).status, 409);
  assert.deepEqual(await reconcileTumblrEdit(stale, remote, true, async (before, after) => {
    assert.equal(before, stale);
    assert.equal(after.editRevision, 4);
    assert.equal(after.editOperation.state, 'failed');
    assert.deepEqual(after.responseSnapshot, { evidence: 'retain', remote });
    return true;
  }), { reconciled: true });
});

test('Tumblr edit receipts preserve prior response evidence and distinguish uncertain writes', () => {
  const saved = { editRevision: 2, status: 'draft' };
  const operation = { id: 'edit', completed: [] };
  const remote = tumblrPostSnapshot({ id_string: 'post', state: 'queued' });
  const post = { state: 'queue', content: [] };
  const next = buildTumblrEditReceipt(saved, {
    workId: 'work', mode: 'announcement', requestSnapshot: { evidence: 'request' },
  }, operation, post, remote, { evidence: 'response' });
  assert.equal(next.status, 'queued');
  assert.equal(next.editRevision, 3);
  assert.deepEqual(next.editOperation.completed, ['post']);
  assert.deepEqual(next.requestSnapshot, { evidence: 'request', npf: post });
  assert.deepEqual(next.responseSnapshot, { evidence: 'response', remote });
  assert.equal(describeTumblrEditFailure(saved, operation, 'blocked', false).next.editOperation.state, 'failed');
  const uncertain = describeTumblrEditFailure(saved, operation, 'timeout', true);
  assert.equal(uncertain.status, 502);
  assert.equal(uncertain.next.editOperation.state, 'uncertain');
  assert.equal(uncertain.next.editOperation.message, 'timeout');
});

test('Tumblr reviews bind rendered media and reservations require a successful conditional save', async () => {
  const row = { editRevision: 3, updatedAt: 'previous' };
  const draft = { title: 'new' };
  const review = media => reviewTumblrEdit(row, { renderMedia: [media] }, {}, {}, draft, JSON.stringify);
  assert.notEqual(review('first').fingerprint, review('second').fingerprint);
  assert.equal(await reserveTumblrEdit(row, draft, async () => false), undefined);
  const reservation = await reserveTumblrEdit(row, draft, async (before, next) => {
    assert.equal(before, row);
    assert.equal(next.editRevision, 4);
    assert.equal(next.editOperation.state, 'applying');
    return true;
  });
  assert.deepEqual(reservation.saved.editOperation, reservation.operation);
  assert.notEqual(reservation.saved.editOperation, reservation.operation);
});

test('Tumblr editor context checks Creator access and provider identity before loading assets', async () => {
  const publication = { workId: 'work', creatorId: 'creator', destinationId: 'destination', connectorId: 'connector',
    tumblrPostId: 'post', status: 'draft' };
  const reference = { publicationId: 'publication', workId: 'work' };
  const host = {
    getPublication: async () => publication,
    actorAllowed: async id => id === 'creator',
    getDestination: async () => ({ creatorId: 'creator', connectorId: 'connector', identifier: 'blog' }),
    getSession: async () => ({
      connector: { creatorId: 'creator' }, grant: { scopes: ['write'], accessToken: 'fixture' },
      client: { getPost: async () => ({ id_string: 'post' }) },
    }),
    listWorks: async () => [{ workId: 'work', status: 'active' }, { workId: 'old', status: 'archived' }],
    listAssets: async id => { assert.equal(id, 'work'); return ['asset']; },
  };
  const context = await loadTumblrEditorContext(reference, host);
  assert.equal(context.remote.id, 'post');
  assert.deepEqual(context.options.map(option => option.assets), [['asset']]);
  await assert.rejects(loadTumblrEditorContext(reference, {
    ...host, actorAllowed: async () => false,
    getDestination: () => assert.fail('Denied callers must not load destination credentials'),
  }), { status: 404 });
  await assert.rejects(loadTumblrEditorContext(reference, {
    ...host,
    getSession: async () => ({
      connector: { creatorId: 'creator' }, grant: { scopes: ['read'], accessToken: 'fixture' },
      client: { getPost: () => assert.fail('Read-only sessions must not load the editor') },
    }),
  }), /permission to edit posts/);
});

test('Tumblr listings require Creator access and filter by connection, destination and delivery state', async () => {
  const row = { creatorId: 'creator', connectorId: 'connector', destinationId: 'destination', tumblrPostId: 'post', status: 'draft' };
  const input = { creatorId: 'creator', connectorId: 'connector', destinationId: 'destination' };
  const host = {
    actorAllowed: async () => true,
    listWorks: async () => [{ workId: 'work' }],
    listPublications: async () => [row, { ...row, creatorId: 'other' }, { ...row, connectorId: 'other' },
      { ...row, destinationId: 'other' }, { ...row, status: 'failed' }, { ...row, tumblrPostId: '' }],
  };
  assert.deepEqual((await listTumblrEditorPublications(input, host)).publications, [row]);
  assert.equal(await listTumblrEditorPublications(input, {
    ...host, actorAllowed: async () => false, listWorks: () => assert.fail('Access must precede listing'),
  }), undefined);
});

test('Tumblr edit candidate checks policy before media work and admits the final snapshot', async () => {
  const publication = { requestSnapshot: { sourceCollectionId: 'old', destinationMetadataRevision: 'old' } };
  const post = { content: [{ type: 'image', media: [{ url: 'retained' }] }] };
  const input = { userId: 'actor', mode: 'selected_assets', sources: [{ workId: 'work', revision: 3 }], renderMedia: [] };
  const draft = { title: 'edit', description: '', selectedAssetIds: ['asset'] };
  const host = {
    policyAllows: () => true,
    prepareImages: async candidate => { assert.deepEqual(candidate.content, []); return ['image receipt']; },
    snapshotMedia: () => [],
    getEffectiveMetadata: async () => ({ title: 'edit', destinationMetadataRevision: 'current' }),
    admit: async candidate => {
      assert.equal(candidate.requestSnapshot.sourceCollectionId, undefined);
      assert.equal(candidate.requestSnapshot.destinationMetadataRevision, 'current');
      assert.deepEqual(candidate.requestSnapshot.publishingImages, ['image receipt']);
      return true;
    },
  };
  const prepared = await prepareTumblrEditCandidate(publication, draft, post, post.content, input, host);
  assert.equal(prepared.npf, post);
  assert.deepEqual(prepared.sourceWorkIds, ['work']);
  await assert.rejects(prepareTumblrEditCandidate(publication, draft, post, [], input, {
    ...host, policyAllows: () => false, prepareImages: () => assert.fail('Policy must precede media preparation'),
  }), /content policy/);
});
