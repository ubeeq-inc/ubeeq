// Compare the HTTP envelope against the original command processor,
// including replays, private views and a cross-runtime signed review.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash, createHmac } from "node:crypto";
import { fileURLToPath } from "node:url";
import { collectionMetadata as api } from "@ubeeq/core";
import {
  cases,
  expected,
} from "./verify-collection-metadata-commands-rust.mjs";

const cwd = fileURLToPath(new URL("../", import.meta.url));
const now = () => "2026-05-01T13:30:00.000Z";
const sha256Hex = (v) => createHash("sha256").update(v).digest("hex");
const domain = api.createMetadataDomain({
  now,
  createId: () => "observed",
  sha256Hex,
});
const clean = (x) => JSON.parse(JSON.stringify(x));
function run(input) {
  const out = JSON.parse(
    execFileSync(
      "cargo",
      [
        "run",
        "--offline",
        "--locked",
        "--quiet",
        "--manifest-path",
        "rust/packages/collection-metadata/Cargo.toml",
        "--example",
        "requests",
      ],
      {
        input: JSON.stringify(input),
        cwd,
        encoding: "utf8",
        maxBuffer: 64 * 1024 * 1024,
      },
    ),
  );
  assert.equal(out.length, input.length);
  return out;
}

const commands = cases.map((c, i) => ({
  ...c,
  mode: "command",
  header: "saved-" + i,
  body: {
    ...c.body,
    expectedRevision: c.state.revision,
    expectedNativeRevision: c.collection.metadataRevision ?? 0,
    idempotencyKey: "ignored",
  },
}));
const replays = [],
  views = [];
for (const [i, actual] of run(commands).entries()) {
  const c = commands[i],
    original = cases[i],
    // The server rejects deleted collections in its scoped lookup,
    // before the processor can report a paused relationship.
    result =
      c.collection.status === "deleted"
        ? {
            failure: {
              code: "permission_denied",
              message: "This collection is unavailable.",
            },
            reads: 0,
          }
        : structuredClone(expected[i]);
  if (!result.failure) {
    result.state.revision++;
    // New receipts add the authorized actor to the original fields.
    result.state.commands.push({
      id: c.header,
      hash: domain.metadataHash([c.operation, original.body]),
      actorId: c.actor,
      ...(result.resultId == null ? {} : { resultId: result.resultId }),
    });
    const updated = {
      ...c,
      state: result.state,
      collection: result.collection ?? c.collection,
      graph: result.graph ?? c.graph,
    };
    replays.push({
      ...updated,
      body: { ...c.body, expectedRevision: -1, expectedNativeRevision: -1 },
    });
    views.push({ ...updated, mode: "view", resultId: result.resultId });
  }
  try {
    assert.deepEqual(actual, result);
  } catch (e) {
    console.error("HTTP case", i, c.operation);
    throw e;
  }
}
for (const [i, out] of run(replays).entries()) {
  assert.deepEqual(out, {
    replay: true,
    resultId: views[i].resultId,
    reads: 0,
  });
}
for (const [i, view] of run(views).entries()) {
  const { collection: c, state, host: h, resultId } = views[i];
  const active = state.connections.filter((x) => x.lifecycle !== "DETACHED");
  const capabilities = {},
    telemetry = [],
    downstream = [];
  for (const conn of active) {
    const identity = conn.endpoint.identity;
    capabilities[conn.id] =
      h.rejectEndpoint === identity
        ? { reason: "Reconnect." }
        : (h.remote[identity]?.capabilities ?? null);
    const snap = state.snapshots.find((s) => s.id === conn.latestSnapshotId);
    const proposals = state.proposals.filter((x) => x.connectionId === conn.id);
    const executions = state.executions.filter(
      (x) => x.connectionId === conn.id,
    );
    const elapsed = (x) => Date.parse(now()) - Date.parse(x);
    telemetry.push({
      connectionId: conn.id,
      observationLagMs: snap ? elapsed(snap.observedAt) : null,
      oldestProposalAgeMs: Math.max(
        0,
        ...proposals
          .filter((p) => ["PENDING", "BLOCKED", "PARTIAL"].includes(p.state))
          .map((p) => elapsed(p.createdAt)),
      ),
      successfulExecutions: executions.filter((e) => e.state === "APPLIED")
        .length,
      failedExecutions: executions.filter((e) =>
        ["FAILED", "BLOCKED"].includes(e.state),
      ).length,
      conflicts: proposals.filter((p) => p.state === "BLOCKED").length,
      retries: executions.filter((e) => e.attempt > 1).length,
      paused: conn.lifecycle === "PAUSED",
    });
    if (conn.role === "DESTINATION" && conn.lifecycle === "ACTIVE")
      downstream.push({
        connectionId: conn.id,
        title: conn.endpoint.title,
        policy: conn.policy,
        fields: conn.fields,
        activated: conn.activated,
      });
  }
  assert.deepEqual(
    view,
    clean({
      state,
      telemetry,
      capabilities,
      coverPreviews: {},
      nativeValues: api.nativeMetadata(c),
      nativeRevision: c.metadataRevision ?? 0,
      endpoints: h.endpoints,
      downstream,
      ...(resultId == null ? {} : { resultId }),
      scope:
        "Collection title, description, and cover only. Collection contents, ordering, access, and Work publishing are managed separately.",
    }),
  );
}

const identity =
  "platform:" + domain.metadataHash(["example", "remote", "gallery"]);
const endpoint = {
  identity,
  kind: "platform",
  platform: "example",
  title: "Exhibit",
  accountId: "account",
  remoteAccountId: "remote",
  remoteCollectionId: "gallery",
};
const capabilities = {
  revision: "v1",
  automatic: true,
  fields: Object.fromEntries(
    ["title", "description", "cover"].map((f) => [
      f,
      { readable: true, writable: false, clearable: false },
    ]),
  ),
};
const values = {
  title: "Café & Plants",
  description: "Plain <text>\nNext line",
  cover: null,
};
const fields = api.cellsFromValues(values);
const host = {
  case: 9,
  galleryId: "selected",
  gallery: endpoint,
  endpoints: [endpoint],
  remote: { [identity]: { fields, capabilities, version: "etag" } },
};
const secret = "example-only-for-local-tests";
const signature = (payload) =>
  createHmac("sha256", secret).update(payload).digest("base64url");
const [preview] = run([
  {
    mode: "preview",
    host,
    actor: "editor",
    body: { accountId: "account", galleryId: "selected" },
  },
]);
const [payload, mac] = preview.reviewToken.split(".");
assert.equal(mac, signature(payload));
const snap = api
  .createMetadataDomain({ sha256Hex, now, createId: () => "fixed-9-1" })
  .metadataSnapshot(identity, fields, "etag");
assert.deepEqual(preview, {
  endpoint,
  snapshot: snap,
  capabilities,
  reviewToken: preview.reviewToken,
});
const reviewed = {
  actor: "editor",
  creatorId: "author",
  endpoint,
  snapshot: snap,
  expiresAt: Date.parse(now()) + 240000,
  purpose: "collection-metadata-import-v1",
  tenantId: "space",
  cellId: "home",
  galleryId: "selected",
};
assert.deepEqual(JSON.parse(Buffer.from(payload, "base64url")), reviewed);
const nodePayload = Buffer.from(JSON.stringify(reviewed)).toString("base64url");
const nodeToken = nodePayload + "." + signature(nodePayload);
const imports = [];
for (const fields of [
  ["title"],
  ["description"],
  ["title", "description", "cover"],
  ["cover", "description", "description"],
]) {
  for (const keepManaged of [true, false]) {
    for (const policy of ["ON_REQUEST", "AUTOMATIC", undefined]) {
      const body = {
        reviewToken: imports.length % 2 ? preview.reviewToken : nodeToken,
        fields,
        keepManaged,
        policy,
      };
      if (!keepManaged) body.title = "  A better title! ";
      imports.push(
        clean({
          mode: "import",
          body,
          host: { ...host, case: 10 },
          actor: "editor",
          header: "import-" + imports.length,
          state: api.emptyMetadataState(),
          graph: api.emptyMetadataGraph(),
        }),
      );
    }
  }
}
const saved = run(imports);
const repeat = [];
for (const [index, out] of saved.entries()) {
  const { body, header } = imports[index];
  const id = domain
    .metadataHash(["space", "author", "metadata-import", header])
    .slice(0, 32);
  const title = body.title?.trim() ?? values.title;
  const keys = api.selectedFields(body.fields);
  const patch = { title };
  if (keys.includes("description"))
    patch.description = api.plainCollectionDescriptionToRichText(
      values.description,
    );
  if (keys.includes("cover")) patch.cover = null;
  const collection = domain.applyNativeMetadata(
    {
      collectionId: id,
      tenantId: "space",
      creatorId: "author",
      type: "collection",
      title,
      slug:
        (title
          .toLowerCase()
          .replace(/[^a-z0-9]+/g, "-")
          .replace(/^-|-$/g, "") || "collection") +
        "-" +
        id.slice(0, 8),
      slugHistory: [],
      status: "draft",
      managementState: "active",
      publicationHistoryAt: now(),
      visibility: "private",
      revision: 0,
      metadataRevision: 0,
      createdAt: now(),
      updatedAt: now(),
    },
    patch,
  );
  const fresh = { ...snap, id: "fixed-10-1" };
  const connection = {
    id: "fixed-10-2",
    endpoint,
    role: body.keepManaged ? "SOURCE" : "RELATED",
    revision: 1,
    lifecycle: "ACTIVE",
    fields: body.keepManaged ? keys : [],
    overrides: {},
    baseline: {},
    actorId: "editor",
    createdAt: now(),
    latestSnapshotId: fresh.id,
    activated: body.keepManaged,
    rejected: {},
  };
  if (body.keepManaged) {
    connection.policy = body.policy ?? "APPROVAL_REQUIRED";
    for (const key of keys)
      connection.baseline[key] = {
        snapshotId: fresh.id,
        hash: fresh.hashes[key],
        value: values[key],
      };
  }
  const state = {
    ...api.emptyMetadataState(),
    revision: 1,
    initialized: true,
    legacyMigrated: true,
    snapshots: [snap, fresh],
    connections: [connection],
    provenance: [
      {
        id: "fixed-10-3",
        endpoint,
        importedAt: now(),
        fields: keys,
        snapshotId: snap.id,
        actorId: "editor",
      },
    ],
    commands: [
      { id: header, hash: domain.metadataHash(body), actorId: "editor" },
    ],
    audit: [
      {
        id: "fixed-10-4",
        actorId: "editor",
        event: "metadata.imported",
        at: now(),
        connectionId: connection.id,
        nativeRevision: 1,
      },
    ],
  };
  const graph = api.reserveMetadataRoute(
    api.emptyMetadataGraph(),
    id,
    connection,
    "space",
  );
  assert.deepEqual(
    out,
    clean({
      collection,
      state,
      graph,
      expectedGraphRevision: 0,
      resultId: null,
      actors: ["editor"],
      reads: 1,
    }),
  );
  repeat.push({
    ...imports[index],
    host: {
      ...host,
      now: "2026-05-01T14:30:00.000Z",
      rejectEndpoint: identity,
    },
    collection,
    state,
    graph,
  });
}
for (const out of run(repeat))
  assert.deepEqual(out, { replay: true, resultId: null, reads: 0 });
console.log(
  "Matched",
  commands.length,
  "requests,",
  views.length,
  "views and command replays,",
  imports.length,
  "private imports and expired-preview replays. Both runtimes verified signed reviews.",
);
