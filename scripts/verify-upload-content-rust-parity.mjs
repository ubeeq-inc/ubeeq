import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { writeBoundedUploadContent } from "../packages/storage/dist/index.js";
const hash = (b) => createHash("sha256").update(b).digest("hex"),
  body = [1, 2, 3],
  sum = hash(Uint8Array.from(body));
const base = {
  uploadId: "issued",
  object: {
    key: "cells/cell/creators/creator/exports/owned",
    byteLength: 3,
    checksum: sum,
  },
  parts: [
    {
      partNumber: 1,
      url: "https://fixture.invalid/upload",
      headers: { "x-owned": "value" },
    },
  ],
};
const cases = [];
function add(id, mode, change = {}, ok = true) {
  cases.push({
    id,
    mode,
    body,
    cellId: "cell",
    creatorId: "creator",
    upload: structuredClone(base),
    expectedOk: ok,
    ...change,
  });
}
for (const mode of ["accept", "https"]) {
  add(mode + "-success", mode);
  add(mode + "-provider-failure", mode, { fail: true }, false);
  add(mode + "-closed", mode, { closed: true }, false);
  for (const [name, patch] of [
    ["foreign-cell", { cellId: "foreign" }],
    ["foreign-creator", { creatorId: "foreign" }],
    ["no-cell", { cellId: "" }],
    ["no-creator", { creatorId: "" }],
    ["wrong-bytes", { body: [1, 2] }],
    ["wrong-hash", { body: [3, 2, 1] }],
  ])
    add(mode + "-" + name, mode, patch, false);
  for (const [name, patch] of [
    ["empty-id", { uploadId: "" }],
    [
      "escaped-key",
      {
        object: {
          ...base.object,
          key: "cells/cell/creators/creator/exports/%61",
        },
      },
    ],
    [
      "traversal",
      {
        object: {
          ...base.object,
          key: "cells/cell/creators/creator/exports/../owned",
        },
      },
    ],
    [
      "empty-segment",
      { object: { ...base.object, key: "cells/cell/creators/creator//owned" } },
    ],
    [
      "uppercase-hash",
      { object: { ...base.object, checksum: sum.toUpperCase() } },
    ],
  ])
    add(mode + "-" + name, mode, { upload: { ...base, ...patch } }, false);
}
for (const [name, parts] of [
  ["missing", undefined],
  ["empty", []],
  ["multiple", [base.parts[0], base.parts[0]]],
  ["number", [{ ...base.parts[0], partNumber: 2 }]],
  ["http", [{ ...base.parts[0], url: "http://fixture.invalid/upload" }]],
]) {
  add("https-" + name, "https", { upload: { ...base, parts } }, false);
  add("accept-ignores-" + name, "accept", { upload: { ...base, parts } });
}
add("no-headers", "https", {
  upload: { ...base, parts: [{ partNumber: 1, url: base.parts[0].url }] },
});
const original = globalThis.fetch,
  nodes = [];
try {
  for (const c of cases) {
    const calls = [];
    globalThis.fetch = async (url, options) => {
      assert.equal(options.method, "PUT");
      assert.equal(options.redirect, "error");
      assert.ok(options.signal instanceof AbortSignal);
      calls.push({
        method: "put",
        url,
        headers: options.headers ?? {},
        body: [...options.body],
      });
      return { ok: !c.fail, body: { async cancel() {} } };
    };
    const uploads =
      c.mode === "accept"
        ? {
            async accept(input) {
              calls.push({
                method: "accept",
                input: { ...input, body: [...input.body] },
              });
              if (c.fail) throw Error("Provider failure");
            },
          }
        : {};
    let row;
    try {
      await writeBoundedUploadContent({
        uploads,
        upload: c.upload,
        cellId: c.cellId,
        creatorId: c.creatorId,
        body: Uint8Array.from(c.body),
        assertNewPhysicalWriteActive: () => {
          calls.push({ method: "active" });
          if (c.closed) throw Error("Writer closed");
        },
      });
      row = { ok: true, calls };
    } catch (e) {
      if (e instanceof assert.AssertionError) throw e;
      row = { ok: false, message: e.message, calls };
    }
    assert.equal(row.ok, c.expectedOk, "Actual Node owned transport: " + c.id);
    nodes.push(row);
  }
  const rust = JSON.parse(
    execFileSync(
      "cargo",
      [
        "+1.100.0",
        "run",
        "--locked",
        "--offline",
        "--quiet",
        "--manifest-path",
        "rust/packages/storage/Cargo.toml",
        "--bin",
        "content-parity",
      ],
      {
        input: JSON.stringify(cases),
        encoding: "utf8",
        timeout: 600000,
        maxBuffer: 16 * 1024 * 1024,
      },
    ),
  );
  assert.equal(rust.length, nodes.length);
  for (let i = 0; i < nodes.length; i++)
    assert.deepEqual(
      rust[i],
      nodes[i],
      "Actual Node/Rust owned transport difference: " + cases[i].id,
    );
  const sourceSha256 = {};
  for (const path of [
    "packages/storage/src/bounded-upload-content.ts",
    "packages/storage/src/object-key-scope.ts",
    "rust/packages/storage/Cargo.toml",
    "rust/packages/storage/Cargo.lock",
    "rust/packages/storage/src/lib.rs",
    "rust/packages/storage/src/bin/content-parity.rs",
    "scripts/verify-upload-content-rust-parity.mjs",
  ])
    sourceSha256[path] = hash(readFileSync(path));
  if (process.env.UPLOAD_CONTENT_PARITY_RECEIPT)
    writeFileSync(
      process.env.UPLOAD_CONTENT_PARITY_RECEIPT,
      JSON.stringify(
        {
          schemaVersion: 1,
          scope: "owned-byte-content-transport",
          cases: cases.length,
          ids: cases.map((c) => c.id),
          fixtureSha256: hash(JSON.stringify(cases)),
          sourceSha256,
          platform: process.platform,
          architecture: process.arch,
        },
        null,
        2,
      ) + "\n",
    );
  console.log(
    `${cases.length} actual Node/Rust scoped byte-transport cases passed.`,
  );
} finally {
  globalThis.fetch = original;
}
