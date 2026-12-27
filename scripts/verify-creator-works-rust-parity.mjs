// The core service owns the compatibility contract. Compare both its
// result and the write precondition against Rust using isolated inputs.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  CreatorWorkService,
  CreatorAssetService,
  contentAvailabilityFor,
  CreatorWorkError,
} from "../packages/core/dist/index.js";

const now = "2026-03-20T02:04:00Z",
  scope = { tenantId: "a", creatorId: "b" };
const initial = {
  ...scope,
  workId: "one",
  title: "A summer’s day",
  description: "Silver leaves",
  tags: ["GREEN", "Crème brûlée", "garden"],
  slug: "one",
  slugHistory: ["first", "one", "first"],
  status: "draft",
  revision: 7,
  createdAt: "2025-02-02",
  updatedAt: "2025-04-04",
  extension: { color: "soft" },
};
const other = {
  ...initial,
  workId: "two",
  slug: "two",
  title: "An autumn day",
  description: "Clouds",
  tags: ["Sky"],
  status: "archived",
  archivedAt: "2025-04-04",
  slugHistory: ["old", "two"],
};
const deleted = {
  ...initial,
  workId: "three",
  slug: "three",
  tags: ["hidden"],
  slugHistory: ["past"],
  status: "deleted",
  deletedAt: "2025-04-01",
};
const works = [
  other,
  { ...other, tenantId: "foreign" },
  { ...initial, creatorId: "elsewhere" },
  initial,
  deleted,
];
const rows = [];
const add = (operation, extra = {}) =>
  rows.push({
    ...scope,
    operation,
    now,
    workId: "one",
    works,
    allowed: true,
    ...extra,
  });
for (const allowed of [true, false]) {
  for (const query of [
    "",
    " garden ",
    "Crème",
    "CrèME BRÛLÉE",
    " Day",
    "green",
    "sky",
    "LEAVES",
    "clouds",
    "\ufeffSilver ",
    "hidden",
    "not present",
    "SUMMER’S",
    "\u00a0",
    "leavesgreen",
  ]) {
    for (const includeDeleted of [true, false])
      add("list", { query, includeDeleted, allowed });
  }
  for (const workId of ["one", "two", "three"]) add("get", { allowed, workId });
  for (const slug of ["new", "two", "old", "three", "past", "first"]) {
    for (const status of ["published", "archived", "draft", "deleted"]) {
      add("create", {
        allowed,
        input: {
          ...initial,
          slug,
          status,
          workId: "fresh",
          revision: 400,
          slugHistory: ["other"],
          deletedAt: "yesterday",
          archivedAt: "never",
        },
      });
    }
  }
  for (const status of ["draft", "published", "archived", "deleted"]) {
    for (const slug of ["one", "two", "new", "past", "old", "first"]) {
      add("revise", {
        allowed,
        input: {
          ...initial,
          title: "new",
          slug,
          status,
          slugHistory: ["spoofed"],
          createdAt: "tomorrow",
          deletedAt: "old",
          archivedAt: "old",
          revision: 99,
        },
      });
      add("revise", {
        allowed,
        workId: "three",
        input: { ...deleted, slug, status, slugHistory: [] },
      });
    }
  }
}
add("get", { workId: "missing" });
add("revise", { workId: "missing", input: initial });
for (const field of ["tenantId", "creatorId", "workId"]) {
  add("revise", { input: { ...initial, [field]: "changed" } });
}
for (const slugHistory of [
  [],
  ["first"],
  ["alias", "current", "alias"],
  ["old", "one"],
]) {
  for (const status of ["draft", "archived", "deleted"]) {
    add("revise", {
      works: [{ ...initial, status: "deleted", slugHistory }, other],
      input: { ...initial, status, slugHistory: [], slug: "third" },
    });
  }
}
const derivative = {
  status: "ready",
  storage: { mode: "hosted" },
  metadata: { sourceCopyQuality: "display_copy" },
};
const original = { status: "ready", storage: { mode: "hosted" } };
for (const origin of [
  { type: "local" },
  { type: "import" },
  { type: "import", remoteId: "" },
  { type: "import", remoteId: "r1" },
]) {
  for (const assets of [
    [],
    [original],
    [derivative],
    [{ ...original, status: "pending" }],
    [{ ...original, storage: { mode: "external" } }],
    [original, derivative],
    [derivative, original],
    [derivative, { ...original, status: "failed" }],
  ]) {
    add("availability", { input: { origin }, assets });
  }
}
for (const allowed of [true, false]) {
  for (const primaryAssetId of [undefined, "asset-0"]) {
    for (const positions of [[], [0], [8, 1, 7], [22, 0, 2, 4, 6, 8]]) {
      if (primaryAssetId && !positions.length) continue;
      const assets = positions.map((position, i) => ({
        ...scope,
        assetId: "asset-" + i,
        attachment: {
          assetId: "asset-" + i,
          workId: "one",
          role: i ? "content" : "primary",
          position,
        },
      }));
      for (const status of ["draft", "published", "archived"])
        add("attach", {
          allowed,
          works: [{ ...initial, status, primaryAssetId }],
          assets,
          input: { ...scope, assetId: "added", storage: { verified: true } },
        });
    }
  }
}
async function expected(fixture) {
  if (fixture.operation === "availability")
    return contentAvailabilityFor(fixture.input, fixture.assets);
  const { works, workId, input, allowed, operation } = structuredClone(fixture);
  const changes = [];
  const store = {
    async getWork(tenant, key) {
      return (
        works.find(
          (w) =>
            w.tenantId === tenant &&
            w.creatorId === scope.creatorId &&
            w.workId === key,
        ) ?? null
      );
    },
    async listCanonicalAssetsByWork(tenant, id) {
      assert.equal(tenant, scope.tenantId);
      assert.equal(id, workId);
      return fixture.assets;
    },
    async commitAssetAttachment(proposal) {
      changes.push(proposal);
    },
    async listWorksByCreator() {
      return works;
    },
    async createWork(value) {
      changes.push({ expectedRevision: null, value });
    },
    async commitWorkRevision(value, expectedRevision) {
      changes.push({ expectedRevision, value });
    },
    async updateWork() {
      assert.fail("A revision requires a conditional write");
    },
  };
  const authorize = async (actual) => {
    assert.deepEqual(actual, scope);
    return allowed;
  };
  const service = new CreatorWorkService(store, authorize, () => now);
  try {
    if (operation === "attach") {
      const assets = new CreatorAssetService(
        store,
        authorize,
        () => now,
        (a) => a.storage.verified === true,
      );
      const attached = await assets.attach(scope.tenantId, workId, input);
      assert.equal(changes.length, 1);
      assert.deepEqual(changes[0], {
        ...attached,
        previousRevision: initial.revision,
      });
      return changes[0];
    }
    if (operation === "get") return await service.get(scope.tenantId, workId);
    if (operation === "list")
      return await service.list(scope, fixture.query, {
        includeDeleted: fixture.includeDeleted,
      });
    const saved =
      operation === "create"
        ? await service.create(input)
        : await service.revise(scope.tenantId, workId, () => input);
    assert.equal(changes.length, 1);
    assert.deepEqual(changes[0].value, saved);
    return changes[0];
  } catch (error) {
    assert(error instanceof CreatorWorkError);
    assert.equal(changes.length, 0);
    return { error: error.code, message: error.message };
  }
}
const actual = spawnSync(
  "cargo",
  [
    "run",
    "--locked",
    "--offline",
    "--quiet",
    "--manifest-path",
    "rust/packages/creator-works/Cargo.toml",
    "--example",
    "compare",
  ],
  {
    encoding: "utf8",
    input: rows.map((row) => JSON.stringify(row)).join("\n") + "\n",
    maxBuffer: 8 * 1024 * 1024,
  },
);
assert.equal(actual.status, 0, actual.error?.message ?? actual.stderr);
const values = actual.stdout
  .trim()
  .split("\n")
  .map((line) => JSON.parse(line));
assert.equal(values.length, rows.length);
for (const [i, row] of rows.entries()) {
  const reference = JSON.parse(JSON.stringify(await expected(row)));
  assert.deepEqual(
    values[i],
    reference,
    "Case " + i + " " + row.operation + " " + row.workId,
  );
}
console.log(
  "Compared",
  rows.length,
  "Creator Work reads, asset attachments, availability decisions and write proposals against the core service.",
);
