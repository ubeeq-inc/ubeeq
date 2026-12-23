// Compare complete plans to the public command service before any I/O.
// The transaction below supplies synthetic server records, including existing
// receipts. The public record guard checks every publication update.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import {
  inheritedPublicationImageSelection as inherited,
  PublicationImageError,
} from "@ubeeq/core";
import {
  PublicationCommandService,
  assertManagedPublicationWrite,
  copyClaimKeys,
} from "@ubeeq/persistence";

const scope = { instanceId: "instance", creatorId: "creator", workId: "work" };
const home = {
  homeCellId: "cell",
  dataHomeRegion: "region",
  dataHomeAssignedAt: "2026-01-01T00:00:00.000Z",
  routingRevision: 4,
};
const account = {
  providerNamespace: "gallery.example",
  remoteAccountId: "principal",
};
const work = { id: "work", ...home, ...scope, status: "ready", revision: 9 };
const publication = {
  id: "publication",
  ...home,
  ...scope,
  status: "draft",
  destination: "gallery",
  revision: 7,
  preserved: { version: 3 },
};
const change = {
  ...scope,
  publicationId: publication.id,
  requestId: "change",
  expectedConfigurationRevision: 0,
  selection: inherited(),
};
const target = {
  ...scope,
  publicationId: publication.id,
  requestId: "adopt",
  expectedWorkRevision: 9,
  expectedPublicationRevision: 7,
  connectionId: "connection",
  account,
  targetKey: "target",
  intent: {
    a: ["1", "2"],
    12: "first",
    3: "second",
    "🌿": "seed",
    "\ue000": "leaf",
  },
};
const prepared = {
  ...publication,
  connectionId: target.connectionId,
  account,
  preparationVersion: 1,
  currentTargetKey: "old",
};
const move = {
  ...scope,
  publicationId: publication.id,
  requestId: "move",
  expectedPublicationRevision: 7,
  targetKey: "target",
  intent: target.intent,
};
const copy = {
  ...publication,
  copy: {
    account,
    slotId: "slot",
    creationRequestId: "new",
    purpose: "COLLECTION_FULL",
    context: { collectionId: "collection" },
  },
};
const remoteBinding = {
  providerNamespace: account.providerNamespace,
  remoteId: "remote",
  ownershipBoundary: "global",
  objectType: "image",
};
const variant = (value) => ({
  ...inherited(),
  variant: { mode: "override", value },
});
const actions = {
  configure: "saveImageSelection",
  adopt: "adoptOperationalPublication",
  move: "retargetOperationalPublication",
  adapt: "adaptLegacyDraft",
};
const cases = [];
const index = (claims) => Object.fromEntries(claims.map((c) => [c.id, c]));
const order = (a, b) => (a.id < b.id ? -1 : a.id === b.id ? 0 : 1);
const fail = (code, message) => {
  throw new PublicationImageError(code, message);
};
async function original(f) {
  const claims = [],
    audits = [];
  let next = null;
  const read = (row) => ({
    get: async (id) => (id === row.id ? structuredClone(row) : undefined),
    checkRevision: async (id, revision) => {
      assert.equal(id, row.id);
      assert.equal(revision, row.revision);
    },
  });
  const repositories = {
    transaction: async (fn) => fn({}),
    works: read(f.work),
    publications: {
      ...read(f.publication),
      update: async (id, revision, patch) => {
        assert.equal(id, f.publication.id);
        assert.equal(revision, f.publication.revision);
        assert.equal(next, null);
        next = { ...f.publication, ...patch, revision: revision + 1 };
        assertManagedPublicationWrite(f.publication, next);
        return next;
      },
    },
    claims: {
      get: async (id) => f.claims[id],
      create: async (row) => {
        assert(!f.claims[row.id] && !claims.some((c) => c.id === row.id));
        claims.push(row);
        return row;
      },
    },
    auditEvents: {
      create: async (row) => {
        audits.push(row);
        return row;
      },
    },
    operations: { get: async (id) => f.operations[id] },
  };
  const policy = {
    authorize: async () => {
      if (f.denied) fail("publication_not_found", "Publication not found.");
    },
    validateWatermark: (value) => {
      const text = value?.text?.trim();
      if (!text) fail("invalid_request", "Invalid image selection.");
      return { text };
    },
    validateSelection: async () => {
      if (f.missingSource)
        fail("publication_image_unavailable", "Image unavailable.");
    },
    validateLegacyAdaptation: async () => {
      if (f.hold)
        fail("publication_reconciliation_required", "Reconcile first.");
    },
  };
  const service = new PublicationCommandService(repositories, policy);
  try {
    const result = await service[f.action](f.input);
    const keys = f.publication.copy
      ? copyClaimKeys({ ...f.publication, tenantId: scope.instanceId })
      : null;
    assert(audits.length <= 1);
    return {
      workRevision: f.work.revision,
      publicationRevision: f.publication.revision,
      update: next,
      claims: claims.sort(order),
      audit: audits[0] ?? null,
      replayed: result.replayed ?? !!f.replay,
      appliedRevision: result.appliedRevision ?? null,
      copyKeys: keys ? [keys.request, keys.slot] : null,
    };
  } catch (e) {
    if (!(e instanceof PublicationImageError)) throw e;
    return { code: e.code, message: e.message };
  }
}
async function compare(action, p, input, extras = {}) {
  const f = {
    action: actions[action],
    publication: p,
    work,
    cell: home.homeCellId,
    input,
    claims: {},
    operations: {},
    ...extras,
  };
  const expected = JSON.parse(JSON.stringify(await original(f)));
  cases.push({ f, expected });
  return expected;
}
for (const name of [
  "original",
  "thumbnail",
  "share",
  "share-alternate",
  "reduced",
  "watermarked-original",
]) {
  for (const watermark of [
    { mode: "inherit" },
    { mode: "override", value: { text: "  sample  ", ignored: "removed" } },
  ]) {
    for (const context of [
      { mode: "inherit" },
      { mode: "collection", collectionId: "source" },
    ]) {
      const input = {
        ...change,
        selection: { ...variant(name), watermark, context },
      };
      const first = await compare("configure", prepared, input);
      assert.equal(first.appliedRevision, 1);
      const claims = index(first.claims);
      const repeat = await compare("configure", first.update, input, {
        claims,
      });
      assert.equal(repeat.replayed, true);
      await compare("configure", first.update, input, { claims, denied: true });
      await compare(
        "configure",
        first.update,
        { ...input, expectedConfigurationRevision: 1 },
        { claims },
      );
      await compare("configure", first.update, {
        ...input,
        requestId: "different",
      });
      await compare("configure", first.update, {
        ...input,
        expectedConfigurationRevision: 1,
        requestId: "different",
      });
    }
  }
}
for (const expectedConfigurationRevision of [
  null,
  undefined,
  0,
  -1,
  1,
  0.5,
  Number.MAX_SAFE_INTEGER + 1,
  "0",
]) {
  await compare("configure", publication, {
    ...change,
    expectedConfigurationRevision,
  });
}
for (const requestId of [
  "",
  "a ".repeat(99),
  "🌍".repeat(100),
  "🌍".repeat(101),
  "a\u0000b",
  null,
])
  await compare("configure", publication, { ...change, requestId });
for (const selection of [
  null,
  {},
  variant("bogus"),
  { ...inherited(), extra: true },
  { ...inherited(), watermark: { mode: "override", value: { text: " " } } },
]) {
  await compare("configure", publication, { ...change, selection });
}
await compare(
  "configure",
  { ...prepared, unresolvedImageContext: { sourceCollectionId: "old" } },
  change,
);
await compare("configure", prepared, change, { missingSource: true });
await compare(
  "configure",
  { ...prepared, configurationRevision: Number.MAX_SAFE_INTEGER },
  {
    ...change,
    selection: variant("share"),
    expectedConfigurationRevision: Number.MAX_SAFE_INTEGER,
  },
);
await compare("configure", prepared, change, {
  work: { ...work, status: "archived" },
});
await compare("configure", prepared, change, {
  work: { ...work, creatorId: "unrelated" },
});

for (const [action, p, input] of [
  ["adopt", publication, target],
  [
    "adopt",
    {
      ...publication,
      remoteId: "remote",
      status: "live",
      imageSelection: variant("reduced"),
      configurationRevision: 3,
    },
    { ...target, remoteBinding },
  ],
  ["adapt", copy, target],
  ["move", prepared, move],
]) {
  const result = await compare(action, p, input);
  assert.equal(result.update.revision, 8);
  assert(result.audit);
  const claims = index(result.claims);
  await compare(action, result.update, input, { claims, replay: true });
  await compare(
    action,
    result.update,
    { ...input, targetKey: "different" },
    { claims },
  );
  await compare(action, p, input, { denied: true });
  await compare(action, p, input, { hold: true });
  await compare(action, p, { ...input, expectedPublicationRevision: 6 });
  const targetClaim = result.claims.find((c) => c.kind === "target");
  await compare(action, p, input, {
    claims: index([{ ...targetClaim, publicationId: "another" }]),
  });
  if (action !== "move") {
    await compare(action, p, input, { missingSource: true });
    await compare(action, p, { ...input, expectedWorkRevision: 13 });
  }
  if (input.remoteBinding) {
    const remote = result.claims.find((c) => c.kind === "remote");
    await compare(action, p, input, {
      claims: index([{ ...remote, publicationId: "another" }]),
    });
  }
}
await compare("adopt", copy, target);
await compare("adopt", { ...publication, remoteId: "remote" }, target);
await compare("adopt", { ...publication, activeOperationId: "active" }, target);
await compare("adopt", publication, { ...target, remoteBinding });
await compare("adapt", { ...copy, status: "live" }, target);
await compare("adapt", copy, {
  ...target,
  account: { ...account, remoteAccountId: "different" },
});
await compare("move", publication, move);
for (const state of [
  "CONFIRMED",
  "CANCELLED",
  "FAILED",
  "PREPARED",
  "IN_FLIGHT",
  "AMBIGUOUS",
]) {
  const operation = {
    ...scope,
    ...home,
    id: "active",
    operation: { operationId: "active", publicationId: "publication", state },
  };
  await compare("move", { ...prepared, activeOperationId: "active" }, move, {
    operations: { active: operation },
  });
}
const raw = execFileSync(
  "cargo",
  [
    "run",
    "--quiet",
    "--offline",
    "--locked",
    "--manifest-path",
    "rust/packages/publication-images/Cargo.toml",
    "--example",
    "commands",
  ],
  {
    input: JSON.stringify(cases.map((row) => row.f)),
    encoding: "utf8",
    maxBuffer: 16 * 1024 * 1024,
  },
);
const results = raw
  .trim()
  .split("\n")
  .map((line) => JSON.parse(line));
assert.equal(results.length, cases.length);
for (const [i, { expected, f }] of cases.entries()) {
  try {
    assert.deepEqual(results[i], expected);
  } catch (error) {
    console.error("Case", i + 1, f.action);
    throw error;
  }
}
const success = results.filter((r) => !r.code).length;
console.log(
  "Compared",
  results.length,
  "publication command results including",
  success,
  "successful plans and",
  results.length - success,
  "rejections.",
);
