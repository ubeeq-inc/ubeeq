// Compare responses, adapter proposals and denials. All inputs are local.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  CreatorCollectionService,
  CollectionDestinationError,
  validateCollectionMapping,
  planCollectionDestination,
} from "../packages/core/dist/index.js";

const tenantId = "t",
  creatorId = "c",
  collectionId = "book";
const now = "2026-04-02T03:04:05.000Z";
const row = {
  tenantId,
  creatorId,
  collectionId,
  title: "First",
  slug: "first",
  slugHistory: ["earlier", "first"],
  status: "draft",
  updatedAt: now,
  extension: { version: 1 },
};
const work = (workId) => ({ tenantId, creatorId, workId, status: "published" });
const scope = { tenantId, creatorId };
const item = {
  ...row,
  slug: "second",
  slugHistory: ["injected"],
  title: "Second",
};
const asset = {
  tenantId,
  creatorId,
  assetId: "cover",
  status: "active",
  storage: { scope: "private" },
};
const cases = [];
function check(op, extra = {}) {
  cases.push({
    op,
    now,
    allowed: true,
    atomic: false,
    catalog: [],
    before: row,
    next: op === "create" ? row : item,
    works: [work("a"), work("b")],
    requested: ["a", "b"],
    priorIds: ["previous"],
    ...extra,
  });
}
for (const op of ["list", "get", "create", "update", "remove", "replace"]) {
  check(op);
  check(op, { allowed: false });
}
for (const before of [
  null,
  { ...row, tenantId: "other" },
  { ...row, collectionId: "other" },
  { ...row, creatorId: "other" },
]) {
  check("get", { before });
}
for (const deleted of [false, true]) {
  check("list", {
    deleted,
    catalog: [
      row,
      { ...row, collectionId: "other", status: "deleted" },
      { ...row, collectionId: "third", status: "archived" },
      { ...row, tenantId: "other" },
      { ...row, creatorId: "other" },
    ],
  });
}
for (const op of ["create", "update"]) {
  const base = op === "create" ? row : item;
  const covered = { ...base, coverAssetId: "cover" };
  check(op, { next: covered });
  for (const candidate of [
    null,
    asset,
    { ...asset, assetId: "other" },
    { ...asset, tenantId: "other" },
    { ...asset, creatorId: "other" },
    { ...asset, status: "deleted" },
    { ...asset, storage: { scope: "public" } },
  ]) {
    check(op, { next: covered, asset: candidate, canValidate: true });
  }
  for (const atomic of [false, true]) {
    for (const collision of [
      "first",
      "second",
      "earlier",
      "injected",
      "unrelated",
    ]) {
      const different = {
        ...row,
        collectionId: "other",
        slug: "third",
        slugHistory: [collision],
      };
      for (const state of [
        {},
        { creatorId: "elsewhere" },
        { tenantId: "elsewhere" },
        { status: "deleted" },
        { status: "archived" },
        { collectionId },
      ])
        check(op, { atomic, catalog: [{ ...different, ...state }] });
    }
    check(op, {
      atomic,
      next: { ...base, status: "deleted" },
      catalog: [{ ...row, collectionId: "other" }],
    });
  }
}
check("update", { next: { ...item, creatorId: "elsewhere" } });
check("update", {
  before: { ...row, slugHistory: ["old", "earlier", "old"] },
  next: { ...item, slug: "old" },
});
for (const requested of [
  [],
  ["", "  ", "\t"],
  ["b", "a", "b", " a ", ""],
  ["\ufeffa", "b\u00a0"],
  ["a", "missing"],
  ["b", "\u0085a"],
])
  check("replace", { requested });
for (const patch of [
  { creatorId: "elsewhere" },
  { tenantId: "elsewhere" },
  { status: "deleted" },
  { status: "draft" },
  { status: "archived" },
]) {
  check("replace", { works: [work("a"), { ...work("b"), ...patch }] });
}
check("replace", { before: { ...row, status: "deleted" } });

async function original(c) {
  const writes = [];
  const store = {
    supportsAtomicCollectionSlugs: c.atomic,
    supportsCollectionCoverValidation: c.canValidate,
    async getProcessingAsset() {
      return c.asset;
    },
    async getCreatorCollection() {
      return c.before;
    },
    async listCreatorCollections() {
      return c.catalog;
    },
    async listCollectionWorks() {
      return c.priorIds.map((workId) => ({ workId }));
    },
    async getWork(_, key) {
      return c.works.find((w) => w.workId === key);
    },
    async createCreatorCollection(next) {
      writes.push(next);
    },
    async updateCreatorCollection(next) {
      writes.push(next);
    },
    async replaceCollectionWorks(t, key, next) {
      assert.equal(t, tenantId);
      assert.equal(key, collectionId);
      writes.push(next);
    },
  };
  const service = new CreatorCollectionService(
    store,
    async (selected) =>
      c.allowed &&
      selected.tenantId === tenantId &&
      selected.creatorId === creatorId,
    () => now,
  );
  try {
    const calls = {
      list: () => service.list(scope, { includeDeleted: c.deleted }),
      get: () => service.get(tenantId, collectionId),
      create: () => service.create(c.next),
      update: () => service.update(c.next),
      remove: () => service.remove(tenantId, collectionId),
      replace: () => service.replaceWorks(tenantId, collectionId, c.requested),
    };
    return { response: (await calls[c.op]()) ?? null, writes };
  } catch (e) {
    if (!e.code) throw e;
    assert.equal(writes.length, 0);
    return { code: e.code, message: e.message, writes };
  }
}
const driver = spawnSync(
  "cargo",
  [
    "run",
    "--quiet",
    "--locked",
    "--offline",
    "--manifest-path",
    "rust/packages/creator-collections/Cargo.toml",
    "--example",
    "compare",
  ],
  {
    input: JSON.stringify(cases),
    encoding: "utf8",
    maxBuffer: 4 * 1024 * 1024,
  },
);
assert.equal(driver.status, 0, driver.stderr);
const actual = JSON.parse(driver.stdout);
assert.equal(actual.length, cases.length);
let denied = 0;
for (const [i, test] of cases.entries()) {
  const expected = await original(test);
  if (expected.code) denied++;
  assert.deepEqual(actual[i], expected, test.op + " comparison " + i);
}
console.log(
  "Compared",
  cases.length,
  "Creator collection decisions including",
  denied,
  "denials and invalid commands.",
);

// Use the same collection membership as the caller and preserve the
// reference validator's precedence when several conflicts coexist.
function compareMappings() {
  const proposal = {
    id: "one",
    collectionId,
    accountId: "account",
    remoteGalleryId: "gallery",
    authority: "native",
    execution: "manual",
    role: "full",
    audience: "readers",
    scope: "released",
    selections: [{ workId: "a" }],
    fieldRules: [{ field: "order", authority: "native" }],
    representation: "existing",
    reconciliation: "exact",
    removalPolicy: "review",
    enabled: true,
    revision: 1,
    generation: 1,
  };
  const cases = [];
  const other = {
    ...proposal,
    id: "other",
    remoteGalleryId: "different",
    authority: "platform",
  };
  const owned = { ...proposal, id: "another", collectionId: "another" };
  const add = (changes, competing = []) =>
    cases.push({
      mapping: { ...proposal, ...changes },
      competing,
      members: ["a", "b"],
    });
  for (const authority of ["platform", "manual", "native"]) {
    for (const role of ["full", "preview", "followers", "custom"]) {
      for (const scope of ["selected", "released"]) {
        add({ authority, role, scope }, [proposal]);
        add({ authority, role, scope, enabled: false }, [other, owned]);
      }
    }
    add({ authority }, [owned, other]);
    add({ authority }, [other, owned]);
    add({ authority }, [other]);
    add({ authority, fieldRules: [] }, [other]);
    add({ authority }, [{ ...other, enabled: false }]);
    add({ authority }, [{ ...other, collectionId: "another" }]);
    add({ authority, fieldRules: [] }, [{ ...owned, accountId: "second" }]);
  }
  for (const field of [
    "id",
    "accountId",
    "collectionId",
    "remoteGalleryId",
    "representation",
    "audience",
  ])
    add({ [field]: "" });
  for (const field of [
    "role",
    "authority",
    "execution",
    "scope",
    "removalPolicy",
    "reconciliation",
    "enabled",
  ])
    add({ [field]: "invalid" });
  for (const field of ["generation", "revision"])
    for (const number of [
      -1,
      0,
      1.5,
      Number.MAX_SAFE_INTEGER,
      Number.MAX_SAFE_INTEGER + 1,
      "1",
    ])
      add({ [field]: number });
  for (const workIds of [[], ["b", "a"], ["a", "a"], ["outside"]]) {
    const selections = workIds.map((workId) => ({ workId }));
    add({ selections });
    add({ selections, enabled: false });
    add({ selections }, [owned]);
  }
  for (const field of ["cover", "order", "title", "description", "unknown"]) {
    for (const authority of ["native", "platform", "manual"]) {
      const rule = { field, authority };
      add({ fieldRules: [rule] });
      add({ fieldRules: [rule, rule] }, [owned]);
    }
  }
  add({
    execution: "automatic",
    reconciliation: "custom",
    removalPolicy: "propagate",
  });
  const run = spawnSync(
    "cargo",
    [
      "run",
      "--quiet",
      "--locked",
      "--offline",
      "--manifest-path",
      "rust/packages/creator-collections/Cargo.toml",
      "--example",
      "mapping",
    ],
    { input: JSON.stringify(cases), encoding: "utf8" },
  );
  assert.equal(run.status, 0, run.stderr);
  const result = JSON.parse(run.stdout);
  assert.equal(result.length, cases.length);
  for (const [i, { mapping, competing, members }] of cases.entries()) {
    let decision = null;
    try {
      validateCollectionMapping(mapping, competing, members);
    } catch (error) {
      assert.ok(error instanceof CollectionDestinationError);
      decision = { code: error.code, message: error.message };
    }
    assert.deepEqual(result[i], decision, "mapping comparison " + i);
  }
  console.log("Compared", cases.length, "collection mapping decisions.");
  comparePlans(proposal);
}

// Exercise all membership authorities using the same input as the public
// planner. Compare array order, exclusion reasons, expiry and exactness.
function comparePlans(base) {
  const rows = [];
  const capabilities = {
    revision: 3,
    listMembership: true,
    completeMembership: true,
    addMembership: true,
    removeMembership: true,
    membershipMayChangeAccess: false,
    freshnessMs: 300000,
  };
  const inputs = {
    membership: 1,
    metadata: 2,
    release: 3,
    access: 4,
    mapping: base.revision,
    generation: base.generation,
    capability: capabilities.revision,
  };
  const members = [
    { workId: "a", released: true, publicationId: "version-a" },
    { workId: "b", released: true, publicationId: "version-b" },
    { workId: "c", released: true },
    { workId: "d", released: false, publicationId: "draft" },
    { workId: "e", released: true, exclusion: "Other context" },
    { workId: "f", released: true, publicationId: "version-a" },
  ];
  const observation = {
    id: "observed",
    mappingId: base.id,
    publicationIds: ["x", "version-a", "x", "y"],
    resolvedWorks: [
      { publicationId: "x", workId: "fresh" },
      { publicationId: "version-a", workId: "a" },
      { publicationId: "y", workId: "fresh" },
    ],
    complete: true,
    observedAt: now,
    source: "api",
    evidence: [],
  };
  const add = (overrides = {}) =>
    rows.push({
      id: "plan",
      mapping: base,
      inputs,
      capabilities,
      members,
      now,
      observation,
      ...overrides,
    });
  const time = (ms) => new Date(Date.parse(now) + ms).toISOString();
  for (const authority of ["manual", "native", "platform"]) {
    for (const scope of ["selected", "released"]) {
      for (const reconciliation of ["exact", "custom"]) {
        const mapping = {
          ...base,
          authority,
          scope,
          reconciliation,
          selections: [
            { workId: "a", publicationId: "replacement" },
            { workId: "c", publicationId: "added" },
            { workId: "gone" },
          ],
        };
        for (const patch of [
          {},
          { complete: false },
          { source: "manual" },
          { observedAt: time(-300000) },
          { observedAt: time(-300001) },
          { observedAt: time(1) },
          { observedAt: "2026-04-02T05:04:04.012+02:00" },
          { resolvedWorks: [] },
          { publicationIds: [], resolvedWorks: [] },
        ]) {
          for (const policy of [
            {},
            { listMembership: false },
            {
              completeMembership: false,
              addMembership: false,
              removeMembership: false,
              membershipMayChangeAccess: true,
            },
          ]) {
            add({
              mapping,
              observation: { ...observation, ...patch },
              capabilities: { ...capabilities, ...policy },
            });
          }
        }
        for (const source of ["api", "manual"]) {
          add({
            mapping: { ...mapping, selections: [{ workId: "a" }] },
            members: [members[0]],
            observation: {
              ...observation,
              publicationIds: ["version-a"],
              source,
            },
          });
          add({
            mapping: { ...mapping, selections: [], removalPolicy: "propagate" },
            members: [],
          });
        }
      }
    }
  }
  for (const key of ["mapping", "generation", "capability"])
    add({ inputs: { ...inputs, [key]: 0 } });
  for (const freshnessMs of [0, -1])
    add({ capabilities: { ...capabilities, freshnessMs } });
  add({ now: "bad time" });
  add({ observation: { ...observation, observedAt: "invalid" } });
  add({ observation: { ...observation, mappingId: "stale" } });
  const result = spawnSync(
    "cargo",
    [
      "run",
      "--quiet",
      "--offline",
      "--locked",
      "--manifest-path",
      "rust/packages/creator-collections/Cargo.toml",
      "--example",
      "plan",
    ],
    {
      input: JSON.stringify(rows),
      encoding: "utf8",
      maxBuffer: 4 * 1024 * 1024,
    },
  );
  assert.equal(result.status, 0, result.stderr);
  const output = JSON.parse(result.stdout);
  assert.equal(output.length, rows.length);
  for (const [index, row] of rows.entries()) {
    let expected;
    try {
      expected = planCollectionDestination(row);
    } catch (error) {
      assert(error instanceof CollectionDestinationError);
      expected = { code: error.code, message: error.message };
    }
    assert.deepEqual(output[index], expected, "destination plan " + index);
  }
  console.log("Compared", rows.length, "collection destination plans.");
}
compareMappings();
