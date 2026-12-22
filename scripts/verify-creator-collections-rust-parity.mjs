// Compare responses, adapter proposals and denials. All inputs are local.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { CreatorCollectionService } from "../packages/core/dist/index.js";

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
