// Compare only synthetic metadata. No credentials or provider requests.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import {
  ghostPublicationHash,
  ghostReconciliationSnapshot,
} from "../packages/integrations/dist/index.js";

const cases = [];
const expected = [];
for (const visibility of ["members", "paid", "public"]) {
  for (const tags of [[], ["a", "z"], ["z", "a"], ["🍎", "Å", "Å"]]) {
    for (const extra of [
      {},
      {
        slug: null,
        excerpt: null,
        canonicalUrlPolicy: null,
        scheduledAt: null,
      },
      { featureImageAssetId: "a", canonicalUrlPolicy: "local" },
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
      cases.push(ghost);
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
      "rust/integrations/ghost/Cargo.toml",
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
for (const [index, item] of expected.entries()) {
  assert.deepEqual(
    replies[index],
    item,
    "Ghost snapshot or hash mismatch in case " + index,
  );
}
console.log("Matched", cases.length, "Ghost snapshots and stored hashes.");
