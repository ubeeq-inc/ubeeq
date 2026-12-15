// Contracts only. No upload, credentials, billing or remote storage.
import { strict as assert } from "node:assert";
import { execFileSync } from "node:child_process";
import {
  SourceFileUploads,
  sourceFileOriginalObjectKey,
} from "../packages/runtime/dist/source-file-uploads.js";
import { ownedEvidenceHash as hash } from "../packages/runtime/dist/owned-object-writes.js";
import {
  createSourceUploadCleanupWorker,
  RepositoryRetainedSourceFiles,
  sourceCleanupRecords,
} from "../packages/runtime/dist/retained-source-files.js";
import { ownedVersionFingerprint } from "../packages/storage/dist/owned-version-removal.js";

const scope = {
  instanceId: "fixture",
  tenantId: "tenant",
  creatorId: "creator",
  cellId: "c",
  region: "local",
};
const home = {
  instanceId: "fixture",
  homeCellId: "c",
  dataHomeRegion: "local",
  scopeId: "creator",
  revision: 1,
};
const namespace = "runtime-source-file-upload";
const now = 120_000,
  stamp = (ms) => new Date(ms).toISOString();
const target = "bucket";
const cursorId =
  "source-upload-repair-" + hash(["fixture", "c", "tenant", "creator"]);
const cursor = (after) => ({
  ...home,
  id: cursorId,
  key: "repair-cursor",
  namespace: namespace + "-repair",
  value: { schemaVersion: 1, after },
});
const make = (fileId, phase) => {
  const object = {
    bucket: target,
    key: sourceFileOriginalObjectKey({ ...scope, fileId }),
    contentType: "image/png",
    byteLength: 32768,
    checksum: "1".repeat(64),
    scope: "private",
  };
  const id =
    "source-upload-" + hash(["fixture", "c", "tenant", "creator", fileId]);
  const actorId = "actor-🌱";
  const value = {
    schemaVersion: 1,
    fileId,
    phase,
    actorId,
    object,
    creatorId: scope.creatorId,
    createdAt: stamp(0),
    expiresAt: stamp(now + 500),
    reservation: "reserved",
    requestHash: hash([fileId, scope.creatorId, actorId, object]),
  };
  if (phase !== "prepared")
    value.provider = {
      object: { ...object },
      uploadId: "fixture-id",
      expiresAt: value.expiresAt,
      parts: [{ expiresAt: value.expiresAt }],
    };
  if (phase === "closing") value.closingAt = stamp(1);
  if (phase === "completed" || phase === "retained") {
    value.completedObject = {
      ...object,
      versionId: "version",
      writtenAt: stamp(10),
    };
    value.usageIntentId = "usage-" + id;
  }
  if (phase === "sealed") {
    value.seal = {
      state: "sealed",
      proofId: "2".repeat(64),
      closedAt: stamp(10),
    };
    value.closureIntentId = "closure-" + id;
  }
  return { ...home, namespace, key: fileId, id, value };
};
function removal(row, accounted) {
  const { completedObject: object, provider: upload } = row.value;
  const request = { object, upload, cellId: "c", creatorId: "creator" };
  const targetFingerprint = ownedVersionFingerprint(request);
  row.value.removal = {
    schemaVersion: 1,
    requestedAt: stamp(21),
    request,
    targetFingerprint,
    cancellation: { requestedAt: stamp(20), requestedByUserId: "editor" },
  };
  if (accounted)
    Object.assign(row.value.removal, {
      accountedAt: stamp(31),
      proof: {
        schemaVersion: 1,
        state: "absent",
        targetFingerprint,
        observedAt: stamp(30),
        proofId: "3".repeat(64),
        fence: {
          kind: "local-upload-seal",
          uploadId: "fixture-id",
          closedAt: stamp(24),
          proofId: "2".repeat(64),
        },
      },
    });
  return row;
}
const file = (fileId, attempts, at) => ({
  fileId,
  creatorId: "creator",
  revision: 3,
  uploadState: "cancelled",
  downloadable: false,
  cancellation: {
    requestedAt: stamp(at),
    requestedByUserId: "editor",
    cleanupAttempts: attempts,
    cleanupError: "prior",
  },
});
const input = [];
const rows = [
  "prepared",
  "issued",
  "closing",
  "sealed",
  "retained",
  "completed",
].map((phase, i) => make("file-" + i, phase));
const expired = make("expired", "prepared");
expired.value.expiresAt = stamp(now);
rows.push(
  expired,
  removal(make("cancelled", "retained"), false),
  removal(make("gone", "completed"), true),
);
for (const row of rows) input.push({ kind: "journal", row });
const pending = rows
  .filter((r) => ["sealed", "completed"].includes(r.value.phase))
  .map((r) => ({
    ...home,
    id: r.value.usageIntentId ?? r.value.closureIntentId,
    value: {
      state: "pending",
      input: { idempotencyKey: "source-original:" + r.id },
    },
  }));
for (const limit of [1, 2, 5, 25, 100])
  for (const after of [undefined, "", ...rows.map((r) => r.id)]) {
    input.push({
      kind: "repair",
      limit,
      rows: [
        ...rows,
        ...pending,
        ...(after === undefined ? [] : [cursor(after)]),
      ],
    });
  }
for (const entries of [
  [],
  rows,
  [{ ...rows[1], scopeId: "other" }],
  [{ ...cursor(""), homeCellId: "foreign" }],
]) {
  input.push({ kind: "repair", limit: 1, rows: entries });
}
for (const change of [
  (r) => (r.id += "x"),
  (r) => (r.revision = 2),
  (r) => (r.key = "different"),
  (r) => (r.homeCellId = "other"),
  (r) => (r.dataHomeRegion = "other"),
  (r) => (r.value.actorId = "foreign"),
  (r) => (r.value.provider.uploadId = ""),
  (r) => (r.value.object.scope = "public"),
  (r) => (r.value.completedObject.versionId = ""),
  (r) => r.value.completedObject.byteLength++,
  (r) => (r.value.provider.parts[0].expiresAt = stamp(100)),
  (r) => (r.value.expiresAt = "invalid"),
  (r) => (r.value.object.key += "x"),
  (r) => (r.value.removal.targetFingerprint = "changed"),
  (r) => (r.value.removal.proof.targetFingerprint = "foreign"),
  (r) => (r.value.removal.proof.fence.closedAt = stamp(500)),
  (r) => (r.value.removal.proof.fence.uploadId = "other"),
  (r) => delete r.value.removal.proof,
]) {
  const row = removal(make("mutated", "retained"), true);
  change(row);
  input.push({ kind: "journal", row });
}
for (const attempts of [0, 1, 2, 5, 9, 10, 11, 12, 15, 40])
  for (const fail of [false, true]) {
    const files = [
      file("B", attempts, 1),
      file("a", attempts, 1),
      file("not-due", attempts, now + 1),
      { ...file("ready", attempts, 0), uploadState: "ready" },
      file("z", attempts, now),
    ];
    for (const limit of [1, 50])
      input.push({ kind: "cleanup", files, through: stamp(now), limit, fail });
  }

async function original(test) {
  if (test.kind === "cleanup") {
    const observed = [];
    const store = {
      listSourceFilesByCreatorId: async () => structuredClone(test.files),
      listSourceCleanupJobs:
        RepositoryRetainedSourceFiles.prototype.listSourceCleanupJobs,
      scope,
      async getSourceFileById(id) {
        return test.files.find((f) => f.fileId === id);
      },
      async commitSourceCleanup(change) {
        const result = sourceCleanupRecords(change);
        delete result.audit.auditId;
        observed.push(JSON.parse(JSON.stringify(result)));
      },
    };
    const worker = createSourceUploadCleanupWorker(
      store,
      async () => {
        if (test.fail) throw new Error("private detail");
      },
      () => new Date(now),
    );
    if (test.limit === 1) await worker.runNextJob();
    else await worker.tick();
    return observed;
  }
  const selected = [];
  let after = null;
  const records = {
    async get(id) {
      return test.rows?.find((row) => row.id === id);
    },
    async list({ cursor = "0" }) {
      const start = Number(cursor),
        items = test.rows.slice(start, start + 3);
      return {
        items,
        nextCursor:
          start + 3 < test.rows.length ? String(start + 3) : undefined,
      };
    },
    async create(row) {
      assert.equal(row.id, cursorId);
      after = row.value.after;
    },
    async update(id, revision, change) {
      assert.equal(id, cursorId);
      assert.equal(revision, 1);
      after = change.value.after;
    },
  };
  const unused = () =>
    assert.fail("No provider call in a local decision fixture.");
  const runtime = new SourceFileUploads({
    repositories: { hostRecords: records },
    uploads: { recoverCompletion: unused, seal: unused },
    quota: { closeStorageReservation: unused },
    files: { scope },
    bucket: target,
    prepareCompletion: unused,
    now: () => new Date(now),
  });
  if (test.kind === "journal") {
    const value = runtime.value(test.row);
    return { file: value.fileId, usage: runtime.usageKey(test.row) };
  }
  runtime.recover = async (id) => selected.push([id, false]);
  runtime.purgeCancelled = async (id) => selected.push([id, true]);
  const count = await runtime.repair(test.limit);
  assert.equal(count, selected.length);
  return { selected, after, cursor: cursorId };
}

const expected = [];
for (const test of input) {
  test.now = now;
  try {
    expected.push(await original(test));
  } catch (error) {
    if (
      error.code === "ERR_ASSERTION" ||
      !/original|upload|removal|fence|receipt|absence/i.test(error.message)
    )
      throw error;
    expected.push({ rejected: true });
  }
}
assert.ok(expected.some((x) => x.rejected));
assert.ok(expected.some((x) => x.selected?.length > 4));
const result = JSON.parse(
  execFileSync(
    "cargo",
    [
      "run",
      "--quiet",
      "--locked",
      "--offline",
      "--manifest-path",
      "rust/packages/source-uploads/Cargo.toml",
      "--example",
      "decisions",
    ],
    { input: JSON.stringify(input), encoding: "utf8" },
  ),
);
assert.equal(result.length, input.length);
for (const [i, want] of expected.entries())
  assert.deepEqual(result[i], want, input[i].kind + " case " + i);
console.log(
  input.length + " original-upload decisions matched the current runtime.",
);
