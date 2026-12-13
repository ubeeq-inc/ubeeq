import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { writeBoundedUploadStream } from "../packages/storage/dist/index.js";
const hash = (b) => createHash("sha256").update(b).digest("hex");
const now = Date.parse("2026-01-01T00:00:00Z");
const scope = { cellId: "cell", creatorId: "creator" };
const object = {
  scope: "private",
  key: "cells/cell/creators/creator/exports/output",
  byteLength: 3,
  checksum: hash(Buffer.from([1, 2, 3])),
};
const upload = {
  object,
  uploadId: "issued",
  expiresAt: new Date(now + 60000).toISOString(),
};
const cases = [];
function add(id, options = {}) {
  cases.push({ id, now, ...scope, upload, chunks: [[1], [2, 3]], ...options });
}
add("complete");
add("empty chunks", { chunks: [[], [1, 2, 3], []] });
add("provider skipped", { behavior: "skip" });
add("provider stopped", { behavior: "partial" });
add("provider stopped before EOF", {
  behavior: "partial",
  chunks: [[1, 2, 3]],
});
add("lost response", { behavior: "fail" });
add("early abort", { chunks: [null] });
add("late abort", { chunks: [[1], null] });
add("short", { chunks: [[1, 2]] });
add("extra", { chunks: [[1, 2, 3], [4]] });
add("checksum", { chunks: [[1], [2, 4]] });
add("foreign cell", { cellId: "other" });
add("foreign creator", { creatorId: "other" });
add("missing id", { upload: { ...upload, uploadId: "" } });
for (const expiresAt of [
  "invalid",
  new Date(now).toISOString(),
  new Date(now - 1).toISOString(),
])
  add("expiry " + expiresAt, { upload: { ...upload, expiresAt } });
for (const change of [
  { scope: "public" },
  { checksum: object.checksum.toUpperCase() },
  { byteLength: 0 },
  { byteLength: 1.5 },
  { byteLength: 2 ** 53 },
  { key: object.key + "/../escape" },
  { key: object.key + "%20" },
])
  add("invalid " + JSON.stringify(change), {
    upload: { ...upload, object: { ...object, ...change } },
  });
async function observe(c) {
  const calls = [];
  const uploads = {
    async acceptStream({ uploadId, cellId, creatorId, body, operation }) {
      assert.equal(operation, "upload_content");
      calls.push([uploadId, cellId, creatorId]);
      if (c.behavior === "skip") return;
      for await (const chunk of body) {
        calls.push([...chunk]);
        if (c.behavior === "partial") return;
      }
      if (c.behavior === "fail") throw Error("lost response");
    },
  };
  async function* openBody() {
    for (const chunk of c.chunks) {
      if (!chunk) throw Error("aborted");
      yield Uint8Array.from(chunk);
    }
  }
  try {
    await writeBoundedUploadStream({ ...c, uploads, openBody });
    return { calls, error: null };
  } catch (e) {
    return { calls, error: e.message };
  }
}
const expected = [];
const clock = Date.now;
try {
  Date.now = () => now;
  for (const c of cases) expected.push(await observe(c));
} finally {
  Date.now = clock;
}
const input = JSON.stringify(cases);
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
      "rust/packages/storage/Cargo.toml",
      "--bin",
      "stream-parity",
    ],
    { input, encoding: "utf8", timeout: 600000 },
  ),
);
assert.equal(actual.length, cases.length);
for (const [i, c] of cases.entries()) {
  assert.equal(
    expected[i].error === null,
    ["complete", "empty chunks"].includes(c.id),
    c.id,
  );
  assert.deepEqual(actual[i], expected[i], c.id);
}
const sourceSha256 = {};
for (const file of [
  "package-lock.json",
  "packages/storage/src/bounded-upload-stream.ts",
  "packages/storage/src/object-key-scope.ts",
  "rust/packages/storage/Cargo.toml",
  "rust/packages/storage/Cargo.lock",
  "rust/packages/storage/src/lib.rs",
  "rust/packages/storage/src/upload_stream.rs",
  "rust/packages/storage/src/bin/stream-parity.rs",
  "rust/packages/ecmascript-date/src/lib.rs",
  "rust/packages/ecmascript-date/src/parser.rs",
  "scripts/verify-upload-content-stream.mjs",
])
  sourceSha256[file] = hash(readFileSync(file));
if (process.env.UPLOAD_STREAM_RECEIPT)
  writeFileSync(
    process.env.UPLOAD_STREAM_RECEIPT,
    JSON.stringify(
      {
        schemaVersion: 1,
        scope: "bounded-upload-stream",
        cases: cases.length,
        ids: cases.map((c) => c.id),
        sourceSha256,
        fixtureSha256: hash(input),
        platform: process.platform,
        architecture: process.arch,
      },
      null,
      2,
    ) + "\n",
  );
console.log(cases.length + " Node/Rust streaming upload comparisons passed.");
