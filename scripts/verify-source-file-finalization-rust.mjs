// Exercise the installed retention path, including its real usage outbox and
// source mutation validator. All repository records and storage are synthetic.
import { strict as assert } from "node:assert";
import { execFileSync } from "node:child_process";
import {
  SourceFileUploads,
  sourceFileOriginalObjectKey,
} from "../packages/runtime/dist/source-file-uploads.js";
import { ownedEvidenceHash as hash } from "../packages/runtime/dist/owned-object-writes.js";
import { validateSourceFileMutation } from "../packages/runtime/dist/retained-source-files.js";
import { UsageSettlementOutbox } from "../packages/runtime/dist/usage-settlement-outbox.js";

const scope = {
  instanceId: "fixture",
  tenantId: "tenant",
  creatorId: "creator",
  cellId: "c",
  region: "local",
};
const iso = (ms) => new Date(ms).toISOString();
const home = {
  instanceId: "fixture",
  homeCellId: "c",
  dataHomeRegion: "local",
  dataHomeAssignedAt: iso(0),
  routingRevision: 1,
  revision: 1,
};
const actorId = "actor-🌱",
  fileId = "file",
  bucket = "bucket";
const creator = { ...home, id: scope.creatorId, subjectId: actorId };
const object = {
  bucket,
  key: sourceFileOriginalObjectKey({ ...scope, fileId }),
  contentType: "text/plain",
  byteLength: 5,
  checksum: "a".repeat(64),
  scope: "private",
};
const id =
  "source-upload-" + hash(["fixture", "c", "tenant", "creator", fileId]);
const expiresAt = iso(5000);
const row = {
  ...home,
  scopeId: "creator",
  key: fileId,
  namespace: "runtime-source-file-upload",
  id,
  createdAt: iso(0),
  value: {
    schemaVersion: 1,
    fileId,
    creatorId: "creator",
    actorId,
    createdAt: iso(0),
    expiresAt,
    object,
    requestHash: hash([fileId, "creator", actorId, object]),
    phase: "retained",
    reservation: "reserved",
    provider: { uploadId: "opaque", object, expiresAt },
    completedObject: {
      ...object,
      versionId: "immutable",
      writtenAt: iso(1234),
    },
  },
};
const outbox = new UsageSettlementOutbox(
  {
    hostRecords: {
      get: async () => undefined,
      create: async (r) => ({ ...r, revision: 1 }),
    },
  },
  {},
  "fixture",
  "c",
);
const intent = await outbox.enqueue(
  {
    creatorId: "creator",
    operation: "upload.original",
    idempotencyKey: "source-original:" + id,
    storageBytesDelta: 5,
    observedAt: iso(1234),
  },
  row,
  {},
);
row.value.usageIntentId = intent.id;
const file = {
  tenantId: "tenant",
  fileId,
  creatorId: "creator",
  mimeType: object.contentType,
  sizeBytes: 5,
  storageKey: object.key,
  revision: 2,
  uploadState: "pending",
  metadata: { prior: "kept" },
  downloadable: false,
};
const prepared = {
  checksumSha256: object.checksum,
  sizeBytes: 5,
  metadata: { prior: "kept", width: 1, processed: true, nullable: null },
};
const owner = { actorUserId: actorId, isAdmin: false, expectedOwner: creator };
const admin = {
  actorUserId: actorId,
  isAdmin: true,
  expectedRole: {
    userId: actorId,
    role: "admin",
    revision: 2,
    updatedAt: iso(1),
    updatedByUserId: "operator",
  },
};
const member = (role) => ({
  actorUserId: actorId,
  isAdmin: false,
  expectedMember: { creatorId: "creator", userId: actorId, role, revision: 3 },
});
async function node(input, expectedError) {
  let index = 0,
    changed,
    checks = 0;
  const current = () => input.reads[index];
  let state = structuredClone(input.row);
  const tx = {};
  const hostRecords = {
    get: async (key) =>
      structuredClone(
        key === state.id
          ? state
          : key === input.intent.id
            ? input.intent
            : undefined,
      ),
    checkRevision: async (key, revision, options) => {
      assert.equal(key, input.intent.id);
      assert.equal(revision, input.intent.revision);
      assert.equal(options.transaction, tx);
      checks++;
    },
    update: async (key, revision, change, options) => {
      assert.equal(options.transaction, tx);
      assert.equal(key, state.id);
      assert.equal(revision, state.revision);
      state = { ...state, ...change, revision: revision + 1 };
      return structuredClone(state);
    },
  };
  const unused = async () => assert.fail("unexpected physical command");
  const uploads = new SourceFileUploads({
    bucket,
    now: () => new Date(120000),
    repositories: { hostRecords, transaction: (fn) => fn(tx) },
    files: {
      scope,
      transaction: () => tx,
      asActor: (actor, fn) => {
        assert.equal(actor, actorId);
        return fn();
      },
      captureSourceAccess: async (actor) => {
        assert.equal(actor, actorId);
        return current().access;
      },
      getSourceFileById: async (key) => {
        assert.equal(key, fileId);
        return structuredClone(current().file);
      },
      commitSourceFile: async (change) => {
        assert.deepEqual(change.expected, current().file);
        assert.equal(changed, undefined);
        validateSourceFileMutation(change);
        changed = change;
      },
    },
    quota: {
      closeStorageReservation: unused,
      checkCurrentAdmission: async () => ({
        allowed: !current().settled && !current().denied,
      }),
      checkCurrentPolicy: async () => ({ allowed: !current().denied }),
      recordUsageSettlement: async () => {},
    },
    uploads: { seal: unused, recoverCompletion: unused },
    prepareCompletion: async (snapshot, receipt, context) => {
      assert.equal(context.actorId, actorId);
      assert.deepEqual(snapshot, current().file);
      assert.deepEqual(receipt, input.row.value.completedObject);
      index = 1;
      return structuredClone(input.prepared);
    },
  });
  const finish = () =>
    uploads.finish(input.row, input.row.value.completedObject, false);
  if (expectedError) await assert.rejects(finish, { code: expectedError });
  else await finish();
  assert.equal(state.value.usageIntentId, input.intent.id);
  assert.deepEqual(
    state.value.completedObject,
    input.row.value.completedObject,
  );
  assert.equal(state.value.phase, changed ? "completed" : "retained");
  if (!changed) return null;
  assert.equal(checks, Number(current().settled));
  return { file: changed.file, audit: changed.audit, phase: state.value.phase };
}
const inputs = [],
  expected = [],
  names = [];
async function check(
  name,
  access,
  settled,
  accepted,
  mutate = () => {},
  error,
) {
  const input = structuredClone({
    creator,
    row,
    intent,
    prepared,
    reads: [0, 1].map(() => ({ file: structuredClone(file), access, settled })),
  });
  if (settled) input.intent.value.state = "settled";
  mutate(input);
  const result = await node(input, error);
  assert.equal(Boolean(result), accepted, name);
  names.push(name);
  inputs.push(input);
  expected.push(result);
}
for (const settled of [false, true]) {
  for (const [role, access] of Object.entries({
    owner,
    admin,
    ...Object.fromEntries(
      ["owner", "admin", "editor", "manager"].map((r) => [
        "member-" + r,
        member(r),
      ]),
    ),
  })) {
    await check(role, access, settled, true);
  }
  await check(
    "actor became admin",
    owner,
    settled,
    true,
    (i) => (i.reads[1].access = admin),
  );
  await check("no metadata", owner, settled, true, (i) => {
    for (const o of i.reads) delete o.file.metadata;
    delete i.prepared.metadata;
  });
  await check("already ready", owner, settled, true, (i) => {
    for (const o of i.reads)
      Object.assign(o.file, {
        uploadState: "ready",
        checksumSha256: object.checksum,
      });
  });
  for (const when of [0, 1]) {
    await check(
      "policy denied at " + when,
      owner,
      settled,
      false,
      (i) => (i.reads[when].denied = true),
    );
    await check(
      "cancelled at " + when,
      owner,
      settled,
      false,
      (i) => (i.reads[when].file.uploadState = "cancelled"),
    );
  }
  for (const patch of [
    { sizeBytes: 10 },
    { checksumSha256: "b".repeat(64) },
    { injected: true },
    { metadata: { nested: {} } },
  ]) {
    await check(
      "invalid preparation",
      owner,
      settled,
      false,
      (i) => Object.assign(i.prepared, patch),
      "original_finalization_conflict",
    );
  }
  await check(
    "lost metadata",
    owner,
    settled,
    false,
    (i) => delete i.prepared.metadata.prior,
    "original_metadata_conflict",
  );
}
await check("payment during preparation", owner, false, true, (i) => {
  i.reads[1].settled = true;
  i.intent.value.state = "settled";
});
await check(
  "unacknowledged payment",
  owner,
  true,
  false,
  (i) => (i.intent.value.state = "pending"),
);
const actual = JSON.parse(
  execFileSync(
    "cargo",
    [
      "+1.100.0",
      "run",
      "--offline",
      "--locked",
      "--quiet",
      "--manifest-path",
      "rust/packages/source-uploads/Cargo.toml",
      "--example",
      "finalization",
    ],
    {
      input: JSON.stringify(inputs),
      encoding: "utf8",
      maxBuffer: 4 * 1024 * 1024,
    },
  ),
);
assert.equal(actual.length, inputs.length);
for (const [index, result] of actual.entries())
  assert.deepEqual(result, expected[index], names[index] + " #" + index);
console.log(
  inputs.length +
    " retained SourceFile finalizations matched Node, including audit and receipt identity.",
);
