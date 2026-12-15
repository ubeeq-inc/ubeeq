// Exercise the built runtime with the actual local transaction adapter.
// The Rust implementation receives the same intentions, never a Node writer.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createLocalAdapterSet } from '@ubeeq/adapter-local';
import { createIntakeCreator, CreatorIntakeError, persistIntakeCreator } from '../packages/runtime/dist/creator-intake.js';

import { createRetainedRepositoryCreator } from '../packages/runtime/dist/retained-repository-store.js';

const now = '2026-01-01T00:00:00.000Z';
const base = {
  instanceId: 'instance', actorId: 'actor', cellId: 'cell', region: 'local',
  handle: 'creator', displayName: 'Creator', idempotencyKey: 'unique_01-AB',
  requestFingerprint: '0123456789abcdef'.repeat(4),
};

function creator(row) {
  assert.ok(Number.isFinite(Date.parse(row.createdAt)) && Number.isFinite(Date.parse(row.updatedAt)));
  return { ...row, createdAt: now, updatedAt: now };
}
async function snapshot(repositories) {
  const people = (await repositories.creators.list({ limit: 100 })).items;
  const records = (await repositories.hostRecords.list({ limit: 100 })).items;
  assert.ok(people.length < 100 && records.length < 100);
  return {
    people: Object.fromEntries(people.map(row => [row.id, creator(row)])),
    host: Object.fromEntries(records.map(({ createdAt, updatedAt, revision, ...record }) => {
      assert.equal(revision, 1);
      assert.ok(Number.isFinite(Date.parse(createdAt)) && Number.isFinite(Date.parse(updatedAt)));
      return [record.id, record];
    })),
  };
}

async function compare(repositories, path) {
  const cases = [];
  let prepares = 0;
  async function attempt(changes = {}, edit) {
    const input = { ...base, ...changes };
    let result;
    if (edit) await repositories.creators.update(edit.id, edit.revision, edit.patch);
    try {
      const saved = await createIntakeCreator(repositories, input, (transaction, id, factory) =>
        persistIntakeCreator(repositories, {
          id, instanceId: input.instanceId, homeCellId: input.cellId, dataHomeRegion: input.region,
          dataHomeAssignedAt: now, routingRevision: 1, subjectId: input.actorId,
          handle: input.handle, displayName: input.displayName, bio: 'Original',
        }, input.actorId, transaction, factory), async () => {
          prepares++;
          return ({ record, transaction }) => repositories.creators.create(record, { transaction });
        });
      result = { creator: creator(saved) };
    } catch (error) {
      if (!(error instanceof CreatorIntakeError)) throw error;
      result = { status: error.status, code: error.code, message: error.message };
    }
    cases.push({ input, edit, result, prepares, ...await snapshot(repositories) });
    return result;
  }

  const { creator: first } = await attempt();
  await attempt();
  await attempt({}, { id: first.id, revision: 1, patch: { displayName: 'Edited', bio: 'Keep this' } });
  for (const changes of [
    { handle: 'changed' }, { displayName: 'Changed' }, { requestFingerprint: '1'.repeat(64) },
    { requestFingerprint: undefined }, { region: 'other' }, { cellId: 'other' },
    { actorId: 'different', handle: 'another' }, { instanceId: 'another', handle: 'third' },
    { idempotencyKey: 'Z'.repeat(128), handle: 'boundary' },
  ]) await attempt(changes);
  const plain = { requestFingerprint: undefined, idempotencyKey: '_', handle: 'plain' };
  await attempt(plain);
  await attempt(plain);
  await attempt({ ...plain, requestFingerprint: base.requestFingerprint });
  // Keep the literal JSON framing, escapes and UTF-8 bytes of persisted identifiers.
  for (const [index, actorId] of ['é', 'e\u0301', '雪🦉', 'line\nbreak', '"\\/', '\u2028\u2029', 'a,b', 'a'].entries()) {
    const input = { actorId, instanceId: 'world 🌎', displayName: 'My creator 🦝', handle: 'author-' + index };
    await attempt(input);
    await attempt(input);
  }
  for (const idempotencyKey of ['', 'é', 'x'.repeat(129), ' x', 'x\n', '/', 'a:b', '🤝']) {
    await attempt({ idempotencyKey });
  }
  for (const requestFingerprint of ['', 'F'.repeat(64), '1'.repeat(63), '0'.repeat(65), '1'.repeat(64) + '\n']) {
    await attempt({ requestFingerprint });
  }
  assert.ok(cases.some(c => c.result.status === 400));
  assert.ok(cases.some(c => c.result.status === 409));
  assert.equal(cases[2].result.creator.displayName, 'Edited');
  assert.equal(cases.at(-1).prepares, Object.keys(cases.at(-1).people).length);
  await writeFile(path, JSON.stringify(cases), { mode: 0o600 });
  const output = execFileSync('cargo', [
    'test', '--locked', '--offline', '--manifest-path', 'rust/packages/creator-intake/Cargo.toml',
    '--test', 'contract', 'compare_runtime_intake', '--', '--ignored', '--exact', '--nocapture',
  ], { env: { ...process.env, CREATOR_INTAKE_CASES: path }, encoding: 'utf8' });
  assert.match(output, /1 passed; 0 failed/);
  console.log('Matched ' + cases.length + ' sequential Creator intake operations and storage snapshots.');
}

async function compareRetained(repositories, path) {
  const cases = [];
  const records = repositories.hostRecords;
  const fits = records.physicalRecordFits.bind(records);
  try {
    for (const [index, chunked] of [false, false, true, true].entries()) {
      // Force the alternate encoding through the real codec's sizing port.
      records.physicalRecordFits = row => fits(row) &&
        !(chunked && row.value?.encoding?.format === 'json-utf8-inline-v1');
      const id = 'retained-' + index;
      const tenant = 'test-tenant';
      const handle = 'profile-' + index;
      const request = {
        id, instanceId: base.instanceId, subjectId: base.actorId, displayName: handle,
        handle, handleHistory: [handle], homeCellId: base.cellId, dataHomeRegion: base.region,
        dataHomeAssignedAt: now, routingRevision: 1,
      };
      const seeds = index === 0 ? [] : [
        {kind:'workspace', key:'state', value:{z:false, a:[true, '🐾', null], metadata:{'51':1,'3':2, preview:1e-7}}},
        {kind:'profile-ネコ', key:'options', value:{
          tenantId:tenant,creatorId:id, 'é':index, text:index === 3 ? '🐾'.repeat(61_000) : '"\n\\',
        }},
      ];
      const stored = await repositories.transaction(tx =>
        createRetainedRepositoryCreator(repositories, request, tenant, tx, seeds));
      const {createdAt, updatedAt, revision, ...creator} = stored;
      assert.equal(revision, 1);
      assert.ok(createdAt && updatedAt);
      const {host} = await snapshot(repositories);
      const rows = Object.fromEntries(Object.entries(host).filter(([, r]) => r.scopeId === id));
      assert.equal(Object.values(rows).filter(row => row.key === 'cohort').length, 1);
      assert.equal(Object.values(rows).filter(row => row.value.physicalKind === 'retained-json-chunk').length,
        [0, 0, 2, 4][index]);
      cases.push({request, tenant, seeds, chunked, creator, rows});
    }
  } finally {
    records.physicalRecordFits = fits;
  }
  await writeFile(path, JSON.stringify(cases), {mode:0o600});
  const output = execFileSync('cargo', [
    'test', '--locked', '--offline', '--manifest-path', 'rust/packages/creator-intake/Cargo.toml',
    '--lib', 'retained::tests::compare_retained_birth', '--', '--ignored', '--exact', '--nocapture',
  ], {env:{...process.env,RETAINED_BIRTH_CASES:path},encoding:'utf8'});
  assert.match(output,/1 passed; 0 failed/);
  console.log('Matched empty, inline and chunked retained Creator inventories in ' + cases.length + ' transactions.');
}

const directory = await mkdtemp(join(tmpdir(), 'creator-intake-rust-'));
let local;
try {
  local = createLocalAdapterSet({
    databasePath: join(directory, 'data.sqlite'), dataDirectory: directory,
    cellId: 'cell', publicBaseUrl: 'http://localhost',
  });
  await compare(local.repositories, join(directory, 'cases.json'));
  await compareRetained(local.repositories, join(directory, 'retained.json'));
} finally {
  local?.database.close();
  await rm(directory, { recursive: true, force: true });
}
