// Exercise the original upload service and real accounting outboxes with
// synthetic file, storage and transaction adapters.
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

const copy = structuredClone;
const start = (overrides = {}) => ({
  actor: actorId,
  now: 0,
  duration: 5000,
  checksum: object.checksum,
  seal: { state: "sealed", proofId: "sealed", closedAt: iso(5100) },
  ...overrides,
});
const cancel = (overrides = {}) =>
  start({ action: "cancel", revision: 2, now: 1000, ...overrides });
const completed = copy(row);
completed.value.phase = "completed";
const replay = {
  row: completed,
  file: { ...file, revision: 3, uploadState: "ready" },
};
const cases = [];
function add(name, steps, base = {}, rust = false) {
  cases.push({ name, rust, scope, creator, file, bucket, ...base, steps });
}
add("issue and replay", [start(), start({ now: 200 })]);
add("checksum conflict", [start(), start({ checksum: "b".repeat(64) })]);
add("missing digest", [start({ checksum: "" })]);
add("invalid digest", [start({ checksum: "A".repeat(64) })]);
add("legacy source key", [start()], {
  file: { ...file, storageKey: "legacy" },
});
add("already ready", [start()], { file: replay.file });
add("source mismatch", [start()], { file: { ...file, sizeBytes: 6 }, row });
add("membership", [start({ access: member("editor") })]);
add("administrator", [start({ access: admin })]);
add("initiating actor only", [
  start(),
  start({ actor: "other", access: { actorUserId: "other", isAdmin: true } }),
]);
add("quota refusal", [start({ deny: "reserve" }), start()]);
add("admission refusal", [start({ deny: "admission" }), start()]);
add("expired at equality", [
  start(),
  start({ now: 5000 }),
  start({ now: 5100 }),
]);
add("retained", [start()], { row });
add("completed", [start({ now: 8000 })], replay);
add("cancel twice", [
  start(),
  cancel(),
  cancel({ revision: 3, now: 6000 }),
  start(),
]);
add("cancel by authorized editor", [
  start(),
  cancel({
    actor: "editor",
    access: {
      actorUserId: "editor",
      isAdmin: false,
      expectedMember: {
        creatorId: "creator",
        userId: "editor",
        role: "editor",
        active: true,
      },
    },
  }),
]);
add("cancel as admin", [start(), cancel({ access: admin })]);
add("pending usage", [
  start(),
  cancel({ pending: true }),
  cancel({ now: 7000 }),
]);
add("stale cancellation", [start(), cancel({ revision: 1 })]);
add("late cancellation", [cancel()], replay);
add("missing journal", [cancel()]);
add("never issued cancellation", [cancel()], {
  row: {
    ...row,
    value: Object.fromEntries(
      Object.entries({
        ...row.value,
        phase: "prepared",
        reservation: "pending",
      }).filter(
        ([key]) =>
          !["provider", "completedObject", "usageIntentId"].includes(key),
      ),
    ),
  },
});
add("minimum lifetime", [start({ duration: 1 })]);
add("maximum lifetime", [start({ duration: 900000 })]);
// A separately tagged set probes guard and acknowledgement behavior that
// requires direct control of the Rust adapter. Never count these as Node matches.
add("lost issue response", [start({ lostIssue: true }), start()], {}, true);
add("revoke during issue", [start({ revokeAtIssue: true })], {}, true);
add("revoke before response", [start({ revokeAtConfirm: true })], {}, true);
add("forged part expiry", [start({ badPart: true })], {}, true);
add(
  "wrong home cell",
  [start()],
  { creator: { ...creator, homeCellId: "other" } },
  true,
);
add(
  "different tenant",
  [start()],
  { file: { ...file, tenantId: "other" } },
  true,
);
add(
  "revoked member",
  [
    start({
      access: {
        ...member("editor"),
        expectedMember: { ...member("editor").expectedMember, active: false },
      },
    }),
  ],
  {},
  true,
);
add("conflicts recover", [start({ conflicts: 4 })], {}, true);
add("conflicts stop", [start({ conflicts: 5 })], {}, true);
add("duration invalid", [start({ duration: 900001 })], {}, true);
add(
  "physical race",
  [start(), cancel({ winner: row.value.completedObject })],
);
add(
  "revoked at seal",
  [start(), cancel({ winner: row.value.completedObject, revokeAtSeal: true })],
  {},
  true,
);

async function compare(input) {
  const docs = new Map();
  if (input.row) docs.set(input.row.id, copy(input.row));
  if (input.row?.value.usageIntentId) docs.set(intent.id, copy(intent));
  let step,
    source = copy(input.file),
    active = false;
  const events = [],
    calls = [],
    results = [];
  const transaction = async (fn) => {
    assert(!active);
    active = true;
    try {
      return await fn({});
    } finally {
      active = false;
    }
  };
  const records = {
    get: async (key) => copy(docs.get(key)),
    create: async (value) => {
      assert(active);
      assert(!docs.has(value.id));
      const document = {
        ...copy(value),
        revision: 1,
        createdAt: iso(step.now),
        updatedAt: iso(step.now),
      };
      docs.set(value.id, document);
      return copy(document);
    },
    update: async (key, rev, change) => {
      // The reservation latch also uses an isolated optimistic update.
      const old = docs.get(key);
      assert.equal(old.revision, rev);
      const document = {
        ...old,
        ...copy(change),
        revision: rev + 1,
        updatedAt: iso(step.now),
      };
      docs.set(key, document);
      return copy(document);
    },
  };
  const trace = (name, value) => {
    assert(!active);
    calls.push([name, copy(value)]);
  };
  const service = new SourceFileUploads({
    bucket,
    now: () => new Date(step.now),
    expiresInMilliseconds: input.steps[0].duration,
    repositories: {
      hostRecords: records,
      creators: { get: async () => copy(input.creator) },
      transaction,
    },
    files: {
      scope,
      transaction: () => (active ? {} : undefined),
      asActor: async (actor, fn) => {
        assert.equal(actor, step.actor);
        return transaction(fn);
      },
      captureSourceAccess: async (actor) => {
        assert.equal(actor, step.actor);
        return copy(step.access ?? owner);
      },
      getSourceFileById: async (key) => {
        assert.equal(key, fileId);
        return copy(source);
      },
      commitSourceFile: async (change) => {
        assert(active);
        validateSourceFileMutation(change);
        assert.deepEqual(change.expected, source);
        events.push(copy(change.audit));
        source = copy(change.file);
      },
    },
    quota: {
      checkAndReserveQuota: async (request) => {
        trace("reserve", request);
        return { allowed: step.deny !== "reserve" };
      },
      checkCurrentAdmission: async (request) => {
        assert.equal(request.idempotencyKey, "source-original:" + id);
        return {
          allowed: step.deny !== "admission",
          reasonCode: "policy_denied",
        };
      },
      closeStorageReservation: async () => {
        if (step.pending) throw new Error("retry");
      },
      recordUsageSettlement: async () => {},
    },
    uploads: {
      initiate: async (req) => {
        trace("issue", req);
        return {
          uploadId: "opaque",
          object: copy(req.object),
          expiresAt: req.expiresAt,
          parts: [{ partNumber: 1, expiresAt: req.expiresAt }],
        };
      },
      seal: async (req) => {
        trace("seal", req);
        return step.winner
          ? { state: "completed", object: copy(step.winner) }
          : copy(step.seal);
      },
      recoverCompletion: async () => assert.fail("unexpected recovery"),
    },
    prepareCompletion: async () => assert.fail("unexpected completion"),
  });
  for (step of input.steps) {
    let reply;
    try {
      const identity = { fileId, actorId: step.actor };
      reply =
        step.action === "cancel"
          ? await service.cancel({
              ...identity,
              expectedRevision: step.revision,
            })
          : await service.initiate({
              ...identity,
              checksumSha256: step.checksum,
            });
    } catch (e) {
      if (!e.code || !e.status) throw e;
      reply = { status: e.status, code: e.code };
    }
    results.push(
      copy({
        reply,
        file: source,
        journal: docs.get(id)?.value ?? null,
        events,
        calls: calls.splice(0),
      }),
    );
  }
  return results;
}
const inputs = cases;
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
      "upload-admission",
    ],
    {
      input: JSON.stringify(inputs),
      encoding: "utf8",
      maxBuffer: 4 * 1024 * 1024,
    },
  ),
);

assert.equal(actual.length, cases.length);
const paired = cases.filter((c) => !c.rust);
for (const [i, c] of cases.entries()) {
  if (c.rust) continue;
  const expected = await compare(c);
  assert.deepEqual(actual[i], expected, c.name);
}
const steps = (name) => actual[cases.findIndex((c) => c.name === name)];
const [lost, recovered] = steps("lost issue response");
assert.equal(lost.reply.error, "Uncertain");
assert.equal(lost.journal.phase, "issued");
assert.deepEqual(lost.journal.provider, recovered.reply.upload);
assert(!recovered.calls.some(([k]) => k === "issue"));
for (const name of [
  "wrong home cell",
  "different tenant",
  "revoked member",
  "revoke during issue",
  "revoke before response",
]) {
  const [{ reply }] = steps(name);
  assert.deepEqual(reply, { error: "Scope" }, name);
}
assert(!steps("revoke during issue")[0].journal.provider);
assert.equal(steps("revoke before response")[0].journal.phase, "issued");
assert.equal(steps("forged part expiry")[0].reply.error, "InvalidRecord");
assert.equal(steps("duration invalid")[0].reply.error, "InvalidRecord");
assert.equal(steps("conflicts recover")[0].reply.state, "issued");
assert.equal(steps("conflicts stop")[0].reply.error, "Conflict");
const winner = steps("physical race")[1];
assert.equal(winner.file.uploadState, "cancelled");
assert.equal(winner.journal.phase, "retained");
assert.deepEqual(winner.journal.completedObject, row.value.completedObject);
assert.equal(winner.journal.usageIntentId, intent.id);
assert.deepEqual(winner.reply.object, row.value.completedObject);
assert.deepEqual(winner.reply.file, winner.file);
assert.equal(winner.reply.state, "retained");
const revoked = steps("revoked at seal")[1];
assert.deepEqual(revoked.reply, { error: "Scope" });
assert.deepEqual(revoked.journal.completedObject, row.value.completedObject);
assert.equal(revoked.journal.usageIntentId, intent.id);
console.log(
  paired.length +
    " upload commands and replays matched Node. " +
    (cases.length - paired.length) +
    " Rust guard and recovery scenarios passed.",
);
