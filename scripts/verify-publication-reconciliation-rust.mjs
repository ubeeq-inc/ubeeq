// Only synthetic user-facing observations. Keep provider transport data out.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  stableReconciliationJson,
  diffReconciliationSnapshots,
  reconciliationStatus,
  observeReconciliationSnapshots,
  resolveReconciliation,
} from "../packages/integrations/dist/index.js";

const observations = [
  {},
  { title: null },
  { title: "" },
  { title: "First" },
  { title: "Second", tags: [] },
  { tags: ["a", "b", "b"], paid: false },
  { tags: ["b", "a", "b"], paid: true },
  { tags: ["b", "a", "b"], paid: false },
  { tags: ["b", "a"], paid: false },
  { 10: 10, 2: 2, "01": 0, 4294967295: -1, 4294967294: 1, ".": false },
  {
    caption: {
      lines: [{ type: "p", text: 'line\n"two"' }, null, true],
      "🚲": 1,
      Ａ: 2,
    },
  },
  {
    caption: {
      lines: [true, null, { text: 'line\n"two"', type: "p" }],
      Ａ: 2,
      "🚲": 1,
    },
  },
  {
    unicode: [
      "a",
      "A",
      "Å",
      "Ä",
      "á",
      "z",
      "Z",
      "ā",
      "富",
      "😀",
      "_",
      "1",
      "2",
      "10",
      ".",
    ],
    "\u{10000}": 1,
    "\ue000": 2,
  },
  { qty: [1.25, 1e-7, 1e-6, 1e20, 1e21, 5e-324, -0, 1.7976931348623157e308] },
  { id: "record", nested: { id: 42, other: [null, {}, [], [2, 3], false] } },
];
const rows = [];
for (const [a, local] of observations.entries()) {
  for (const [b, remote] of observations.entries()) {
    for (const previous of [
      undefined,
      local,
      remote,
      observations[(a + b + 1) % observations.length],
    ]) {
      const i = rows.length;
      rows.push({
        previous,
        local,
        remote,
        action: [
          "keep_local",
          "accept_remote",
          "create_detached_copy",
          "unknown",
        ][Math.floor(i / 4) % 4],
        confirmed: i % 7 !== 0,
        exclude: i % 3 ? ["id", "account"] : [],
      });
    }
  }
}
// Use only own data fields, including for keys that overlap Object.prototype.
// Absent prototype keys in plain JavaScript objects can be inherited functions
// and cannot be cloned as JSON.
const keyed = JSON.parse(
  '{"__proto__":"value","constructor":2,"toString":true,"id":null}',
);
rows.push({
  previous: keyed,
  local: { ...keyed, constructor: 3 },
  remote: { ...keyed, toString: 4 },
  action: "create_detached_copy",
  confirmed: true,
  exclude: ["id"],
});
const result = spawnSync(
  "cargo",
  [
    "run",
    "--quiet",
    "--locked",
    "--offline",
    "--manifest-path",
    "rust/packages/publication-reconciliation/Cargo.toml",
    "--example",
    "compare",
  ],
  {
    encoding: "utf8",
    maxBuffer: 16 * 1024 * 1024,
    input: rows.map((r) => JSON.stringify(r)).join("\n") + "\n",
  },
);
assert.equal(result.status, 0, result.error?.message ?? result.stderr);
const output = result.stdout
  .trim()
  .split("\n")
  .map((s) => JSON.parse(s));
assert.equal(output.length, rows.length);
const states = new Set();
for (const [i, row] of rows.entries()) {
  const { previous, local, remote, action, confirmed, exclude } = row;
  const fields = diffReconciliationSnapshots(previous ?? remote, local, remote);
  const status = reconciliationStatus(fields);
  states.add(status);
  let proposal;
  try {
    proposal = resolveReconciliation(
      local,
      remote,
      { action, confirmed },
      { detachedCopyExcludedKeys: exclude },
    );
  } catch (error) {
    proposal = { error: error.message };
  }
  const expected = {
    local: stableReconciliationJson(local),
    remote: stableReconciliationJson(remote),
    fields,
    status,
    observation: observeReconciliationSnapshots(previous, local, remote, "t"),
    proposal,
  };
  assert.deepEqual(
    output[i],
    JSON.parse(JSON.stringify(expected)),
    "Reconciliation case " + i,
  );
}
assert.equal(states.size, 5);
console.log(
  "Compared",
  rows.length,
  "reconciliation snapshots, status decisions and resolution proposals across all five states.",
);
