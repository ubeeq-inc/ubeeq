// Run after npm run build. Compare actual public package functions on JSON
// values that can cross the import API. No provider or local service needed.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import {
  validateAnnouncementImportScope,
  requireAnnouncementImportPreview,
} from "@ubeeq/integrations";

process.env.TZ = "UTC";
await import("./compare-announcement-preview-posts.mjs");
const from = "2026-01-01T00:00:00.000Z";
const scope = {
  from,
  to: "2026-02-01T00:00:00.000Z",
  sourceIds: ["source"],
  authorIds: ["author"],
  includeAttachments: false,
  includeAttributedMaterial: false,
  includeMetadataOnly: false,
  limits: { pages: 25, candidates: 200, elapsedMilliseconds: 10000 },
};
const cases = [];
const check = (value, pass) => cases.push({ value, pass });
const test = (change, pass) => check({ scope: { ...scope, ...change } }, pass);
const end = (days, plus = 0) =>
  new Date(Date.parse(from) + days * 86400000 + plus).toISOString();
test({}, true);
test({ to: "not a timestamp" }, false);
test({ to: from }, false);
test({ to: "2025-12-31T23:59:59.999Z" }, false);
test({ to: "2026-01-01T01:00:00+01:00" }, false);
test({ from: "01 Jan 2026 00:00 GMT", to: "2026-01-01T00:00:00.001Z" }, true);
for (const [order, max] of [
  [undefined, 366],
  ["newest_first", 36600],
]) {
  for (const delta of [-1, 0, 1])
    test({ paginationOrder: order, to: end(max, delta) }, delta <= 0);
}
for (const order of [null, "oldest_first", 42])
  test({ paginationOrder: order }, false);
for (const key of [
  "includeAttachments",
  "includeAttributedMaterial",
  "includeMetadataOnly",
  "includeReplies",
]) {
  for (const value of [undefined, false, true, 1, "false", null]) {
    test(
      { [key]: value },
      typeof value === "boolean" ||
        (value === undefined && key === "includeReplies"),
    );
  }
}
for (const [key, max] of [
  ["sourceIds", 25],
  ["authorIds", 100],
]) {
  for (const value of [
    undefined,
    null,
    "a",
    [],
    [""],
    ["a", "a"],
    ["\ufeff "],
    [1],
    ["a", {}],
    ["🚀".repeat(251)],
  ]) {
    test({ [key]: value }, false);
  }
  for (const value of [["a", " A "], ["🚀".repeat(250)], ["\u0085"]])
    test({ [key]: value }, true);
  for (const size of [max, max + 1])
    test(
      { [key]: Array.from({ length: size }, (_, i) => String(i)) },
      size === max,
    );
}
for (const [key, max] of [
  ["pages", 100],
  ["candidates", 1000],
  ["elapsedMilliseconds", 300000],
]) {
  for (const value of [
    null,
    undefined,
    1,
    0,
    max,
    max + 1,
    1.5,
    -1,
    "1",
    true,
  ]) {
    test(
      { limits: { ...scope.limits, [key]: value } },
      value === max || value === 1,
    );
  }
}
const identity = {
  tenantId: "tenant",
  ownerId: "owner",
  requestedByUserId: "actor",
  connectionId: "connection",
  authorizationRevision: "v1",
};
const binding = {
  ...identity,
  id: "preview",
  scope,
  candidateSourceKeys: ["a", "b"],
  expiresAt: scope.to,
};
const expected = {
  ...identity,
  selectedSourceKeys: ["b", "a"],
  now: Date.parse(scope.to) - 1,
};
const preview = (changes, request, pass = false) =>
  check(
    {
      binding: { ...binding, ...changes },
      expected: { ...expected, ...request },
    },
    pass,
  );
preview({}, {}, true);
for (const field of Object.keys(identity)) {
  preview({}, { [field]: "changed" });
  preview({ [field]: "" }, { [field]: "" });
}
for (const shift of [0, 1]) preview({}, { now: Date.parse(scope.to) + shift });
preview({ id: "" }, {});
preview({ expiresAt: "bad" }, {});
preview({ scope: { ...scope, sourceIds: [] } }, {});
preview(
  { scope: { ...scope, limits: { ...scope.limits, candidates: 1 } } },
  {},
);
for (const selectedSourceKeys of [
  [],
  null,
  ["c"],
  ["a", "b", "a"],
  "a",
  ["a"],
]) {
  preview(
    {},
    { selectedSourceKeys },
    Array.isArray(selectedSourceKeys) &&
      selectedSourceKeys.length === 1 &&
      selectedSourceKeys[0] === "a",
  );
}
const wire = JSON.parse(JSON.stringify(cases.map((c) => c.value)));
const observed = wire.map((row, i) => {
  let ok = true;
  try {
    if (row.scope) validateAnnouncementImportScope(row.scope);
    else
      requireAnnouncementImportPreview(row.binding, {
        ...row.expected,
        now: new Date(row.expected.now),
      });
  } catch {
    ok = false;
  }
  assert.equal(ok, cases[i].pass, "original check " + i);
  return ok;
});
const run = spawnSync(
  "cargo",
  [
    "run",
    "--locked",
    "--offline",
    "--quiet",
    "--manifest-path",
    "rust/packages/announcement-imports/Cargo.toml",
    "--example",
    "check",
  ],
  {
    cwd: fileURLToPath(new URL("../", import.meta.url)),
    input: JSON.stringify(wire),
    encoding: "utf8",
  },
);
if (run.error) throw run.error;
assert.equal(run.status, 0, run.stderr);
assert.deepEqual(JSON.parse(run.stdout), observed);
console.log(
  "Validated " +
    cases.length +
    " import scopes and previews against the original integration package.",
);
