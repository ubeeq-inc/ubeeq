// Compare only synthetic editable metadata. No credentials, provider calls or writes.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import {
  diffReconciliationSnapshots,
  ghostPublicationHash,
  ghostReconciliationSnapshot,
  observeReconciliationSnapshots,
  reconciliationStatus,
  resolveReconciliation,
  stableReconciliationJson,
} from "../packages/integrations/dist/index.js";

const cases = [];
const expected = [];
const statuses = new Set();
const compare = (baseline, local, remote) => {
  const fields = diffReconciliationSnapshots(baseline ?? remote, local, remote);
  const status = reconciliationStatus(fields);
  statuses.add(status);
  cases.push({ compare: [baseline, local, remote] });
  expected.push({
    stable: stableReconciliationJson(local),
    report: { status, fields },
    observation: observeReconciliationSnapshots(
      baseline,
      local,
      remote,
      "2026-11-10T12:00:00Z",
    ),
  });
};
const inputs = [
  {},
  { title: null },
  { title: false },
  { title: 0 },
  { title: "" },
  { title: "one" },
  { title: "two" },
  { title: ["z", "a", "a"] },
  { title: ["a", "z", "a"] },
  { title: ["a", "z"] },
];
for (const baseline of [undefined, ...inputs]) {
  for (const local of inputs) {
    for (const remote of inputs) compare(baseline, local, remote);
  }
}
compare({}, { title: "v2" }, { slug: "new" });
const body = {
  10: 1e21,
  "02": 1.25e-7,
  2: 1e-6,
  4294967294: null,
  4294967295: true,
  "🎨": ["é", "e\u0301", "Å", "A", "a", "_", ".", "🍎", "é\n"],
  "\ue000": [
    { q: true, A: 5, b: { z: 1, a: 2 } },
    [1, 10, 2],
    null,
    'line\tquote"slash\\',
  ],
  __a: [{ 7: "middle", 10: -0, 5: "early" }, 0.12345678901234566],
};
compare({}, body, {});
compare(
  body,
  structuredClone(body),
  Object.fromEntries(Object.entries(body).reverse()),
);
compare({ tags: ["z", "a"] }, { tags: ["a", "z"] }, { tags: ["a", "z"] });
compare(
  { r: [1] },
  { r: [{ b: "a", c: [1, 2] }] },
  { r: [{ c: [2, 1], b: "a" }] },
);
assert.equal(statuses.size, 5);
const observations = cases.length;

for (const action of ["keep_local", "accept_remote", "create_detached_copy"]) {
  for (const confirmed of [true, false]) {
    const local = { title: "before", tags: ["one"] };
    const remote = { title: "after", tags: ["two"], key: "obsolete" };
    const decision = { action, confirmed };
    const excluded = ["key", "unknown"];
    const resolve = () =>
      resolveReconciliation(local, remote, decision, {
        detachedCopyExcludedKeys: excluded,
      });
    cases.push({ resolve: [local, remote, decision, excluded] });
    if (!confirmed) assert.throws(resolve, /confirmation/);
    expected.push(confirmed ? resolve() : { confirmationRequired: true });
  }
}
const resolutions = cases.length - observations;
for (const visibility of ["members", "paid", "public"]) {
  for (const tags of [[], ["a", "z"], ["z", "a"], ["🍎", "Å", "Å"]]) {
    for (const extra of [
      {},
      { slug: "", canonicalUrlPolicy: "" },
      {
        slug: "quiet",
        excerpt: "First\nline",
        scheduledAt: "2026-03-10T00:00:00Z",
        featureImageAssetId: "asset-1",
        canonicalUrlPolicy: "custom",
        canonicalUrl: "https://docs.example.test/quiet",
      },
    ]) {
      const ghost = {
        title: 'A ★ and a "quote"',
        lexical: '{"root":{"children":[]}}',
        visibility,
        tags,
        status: "draft",
        ignored: "omit from response",
        ...extra,
      };
      cases.push({ ghost });
      expected.push({
        snapshot: ghostReconciliationSnapshot(ghost),
        hash: ghostPublicationHash(ghost),
      });
    }
  }
}
const replies = JSON.parse(
  execFileSync(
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
      cwd: fileURLToPath(new URL("../", import.meta.url)),
      input: JSON.stringify(cases),
      encoding: "utf8",
      maxBuffer: 8 * 1024 * 1024,
      env: { ...process.env, CARGO_NET_OFFLINE: "true" },
    },
  ),
);
assert.equal(replies.length, expected.length);
// Omit fields absent on one side of a diff, preserving explicit null.
for (const [index, value] of expected.entries()) {
  assert.deepEqual(
    replies[index],
    JSON.parse(JSON.stringify(value)),
    "Reconciliation mismatch in case " + index,
  );
}
console.log(
  "Matched",
  observations,
  "observations,",
  resolutions,
  "resolution decisions and",
  cases.length - observations - resolutions,
  "Ghost snapshots and hashes.",
);
