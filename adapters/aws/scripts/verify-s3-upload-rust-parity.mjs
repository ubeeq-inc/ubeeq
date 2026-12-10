import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { execFileSync } from "node:child_process";
const require = createRequire(import.meta.url),
  presigner = require("@aws-sdk/s3-request-presigner");
const original = presigner.getSignedUrl,
  RealDate = Date;
const at = "2026-12-10T12:00:00.000Z",
  modified = "2026-12-10T12:00:01.000Z",
  url = "https://fixture.invalid/upload";
let active;
const plain = (v) => JSON.parse(JSON.stringify(v));
async function call(method, input) {
  if (input.Body instanceof Uint8Array)
    input = { ...input, Body: [...input.Body] };
  active.calls.push({ method, input: plain(input) });
  const step = active.steps.shift();
  assert.ok(step, "Missing S3 outcome: " + active.id);
  assert.equal(step.method, method, "Actual Node S3 operation: " + active.id);
  if (step.error) {
    const e = Error(step.error.message);
    e.name = step.error.name ?? "Error";
    if (step.error.status !== undefined)
      e.$metadata = { httpStatusCode: step.error.status };
    throw e;
  }
  const result = structuredClone(step.value);
  if (method === "head" && result.LastModified)
    result.LastModified = new RealDate(result.LastModified);
  return result;
}
presigner.getSignedUrl = async (_client, command, options) => {
  assert.deepEqual(
    [...options.unhoistableHeaders].sort(),
    [
      "x-amz-checksum-sha256",
      "x-amz-meta-checksum",
      "x-amz-meta-scope",
      "x-amz-meta-bytelength",
    ].sort(),
  );
  assert.deepEqual([...options.signableHeaders].sort(), [
    "content-length",
    "content-type",
    "if-none-match",
  ]);
  return call("presign", {
    request: command.input,
    expiresIn: options.expiresIn,
  });
};
globalThis.Date = class extends RealDate {
  constructor(...args) {
    super(...(args.length ? args : [at]));
  }
  static now() {
    return RealDate.parse(at);
  }
};
const { S3DirectUploadAdapter } = await import("../dist/index.js");
const object = {
  bucket: "caller-bucket",
  key: "cells/cell/creators/creator/exports/output",
  contentType: "video/mp4",
  byteLength: 4,
  checksum: "a".repeat(64),
  scope: "private",
};
const issued = { ...object, bucket: "objects" };
const id = Buffer.from(JSON.stringify(issued)).toString("base64url");
const scope = { cellId: "cell", creatorId: "creator" };
const sum64 = (s) => Buffer.from(s, "hex").toString("base64"),
  hash = (s) => createHash("sha256").update(s).digest("hex");
const empty = hash(new Uint8Array());
const sealHash = hash(
  JSON.stringify([
    issued.bucket,
    issued.key,
    issued.byteLength,
    issued.checksum,
    issued.contentType,
    issued.scope,
  ]),
);
const good = {
  VersionId: "immutable-version",
  ContentLength: 4,
  ContentType: "video/mp4",
  Metadata: { checksum: object.checksum, scope: "private", bytelength: "4" },
  ChecksumSHA256: sum64(object.checksum),
  LastModified: modified,
};
const fence = {
  VersionId: "seal-version",
  ContentLength: 0,
  ContentType: "application/octet-stream",
  Metadata: {
    "ubeeq-upload-seal": sealHash,
    scope: "private",
    checksum: empty,
    bytelength: "0",
  },
  ChecksumSHA256: sum64(empty),
  LastModified: modified,
};
const head = (value) => ({ method: "head", value }),
  put = () => ({ method: "put", value: {} }),
  missing = () => ({
    method: "head",
    error: { name: "NotFound", message: "Not found", status: 404 },
  });
const cases = [];
function add(name, operation, steps, changes = {}, ok = true) {
  cases.push({
    id: name,
    operation,
    bucket: "objects",
    cell: "cell",
    scope,
    uploadId: id,
    checksum: object.checksum,
    byteLength: 4,
    objectJSON: JSON.stringify(object),
    expiresAt: "2026-12-10T12:15:00.000Z",
    steps: structuredClone(steps),
    expectedOk: ok,
    ...changes,
  });
}
const sign = () => [{ method: "presign", value: url }];
add("initiate", "initiate", sign());
for (const [name, expiresAt] of [
  ["one-millisecond", "2026-12-10T12:00:00.001Z"],
  ["floor-expiry", "2026-12-10T12:00:02.999Z"],
  ["clamp-expiry", "2026-12-10T13:00:00.000Z"],
  ["offset-expiry", "2026-12-10T13:01:00+01:00"],
])
  add(name, "initiate", sign(), { expiresAt });
for (const [name, change] of [
  ["multipart", { multipart: true }],
  ["past-expiry", { expiresAt: at }],
  ["bad-expiry", { expiresAt: "invalid" }],
  ["foreign-cell", { cell: "foreign" }],
])
  add(name, "initiate", [], change, false);
for (const [name, patch] of [
  ["bad-checksum", { checksum: "bad" }],
  ["missing-checksum", { checksum: null }],
  ["negative-size", { byteLength: -1 }],
  ["unsafe-size", { byteLength: 9007199254740992 }],
  ["fractional-size", { byteLength: 1.5 }],
  ["blank-type", { contentType: " \ufeff\t" }],
  ["traversal", { key: "cells/cell/creators/creator/../output" }],
  ["escaped-key", { key: "cells/cell/creators/creator/exports/%2e" }],
])
  add(
    name,
    "initiate",
    [],
    { objectJSON: JSON.stringify({ ...object, ...patch }) },
    false,
  );
for (const [name, patch] of [
  ["uppercase-hex", { checksum: "A".repeat(64) }],
  ["base64", { checksum: sum64(object.checksum) }],
  ["empty-body", { byteLength: 0 }],
  ["public-scope", { scope: "public" }],
  [
    "opaque-json",
    {
      versionId: "old-version",
      writtenAt: "untrusted",
      unknown: { 10: 1, 2: 2, "😀": 1e-7, "\ue000": 1e20 },
    },
  ],
])
  add(name, "initiate", sign(), {
    objectJSON: JSON.stringify({ ...object, ...patch }),
  });
add("complete", "complete", [head(good)]);
add("recover-completed", "recover", [head(good)]);
add("recover-only-not-found", "recover", [missing()]);
add("recover-status-only-404", "recover", [
  { method: "head", error: { name: "Other", message: "Absent", status: 404 } },
]);
for (const status of [403, 409, 412, 500])
  add(
    "recover-unknown-" + status,
    "recover",
    [
      {
        method: "head",
        error: { name: "Uncertain", message: "Provider failure", status },
      },
    ],
    {},
    false,
  );
for (const [name, change] of [
  ["foreign-creator", { scope: { ...scope, creatorId: "other" } }],
  ["foreign-aggregate-cell", { scope: { ...scope, cellId: "other" } }],
  ["configured-cell-restricts", { cell: "other" }],
  ["mismatched-checksum", { checksum: "b".repeat(64) }],
  ["mismatched-size", { byteLength: 3 }],
  ["invalid-id", { uploadId: "invalid" }],
])
  add(name, "complete", [], change, false);
for (const [name, patch] of [
  ["version", { VersionId: "" }],
  ["length", { ContentLength: 3 }],
  ["type", { ContentType: "image/png" }],
  ["checksum", { ChecksumSHA256: "wrong" }],
  ["metadata", { Metadata: { ...good.Metadata, scope: "public" } }],
])
  add("bad-head-" + name, "complete", [head({ ...good, ...patch })], {}, false);
const noTime = { ...good };
delete noTime.LastModified;
add("discard-untrusted-write-time", "complete", [head(noTime)], {
  uploadId: Buffer.from(
    JSON.stringify({
      ...issued,
      writtenAt: "untrusted",
      opaque: { 1: 1, 0: 0 },
    }),
  ).toString("base64url"),
});
for (const [name, uploadId] of [
  ["padded", id + "=="],
  ["both-alphabets", id.replaceAll("-", "+").replaceAll("_", "/")],
  ["ignored-base64-junk", "@" + id + "\n#"],
])
  add("old-id-" + name, "complete", [head(good)], { uploadId });
add("seal-existing-accepted", "seal", [head(good), head(good)]);
add("seal-existing-fence", "seal", [head(fence)]);
add("create-physical-fence", "seal", [missing(), put(), head(fence)]);
add("conditional-race-preserves-fence", "seal", [
  missing(),
  {
    method: "put",
    error: {
      message: "Precondition failed",
      name: "PreconditionFailed",
      status: 412,
    },
  },
  head(fence),
]);
add("unknown-put-recovered", "seal", [
  missing(),
  { method: "put", error: { message: "Lost reply", name: "Error" } },
  head(fence),
]);
add("late-accepted-upload", "seal", [
  missing(),
  { method: "put", error: { message: "Race", name: "Conflict", status: 409 } },
  head(good),
  head(good),
]);
add(
  "forbidden-fence-stops",
  "seal",
  [
    missing(),
    {
      method: "put",
      error: { message: "Forbidden", name: "AccessDenied", status: 403 },
    },
  ],
  {},
  false,
);
add(
  "three-attempts-unknown",
  "seal",
  [missing(), put(), missing(), put(), missing(), put()],
  {},
  false,
);
add(
  "last-provider-error-retained",
  "seal",
  [
    missing(),
    { method: "put", error: { message: "Lost first reply", name: "Error" } },
    missing(),
    put(),
    missing(),
    put(),
  ],
  {},
  false,
);
for (const [name, patch] of [
  [
    "seal-hash",
    { Metadata: { ...fence.Metadata, "ubeeq-upload-seal": "wrong" } },
  ],
  ["physical-length", { ContentLength: 1 }],
  ["content-type", { ContentType: "text/plain" }],
  ["seal-scope", { Metadata: { ...fence.Metadata, scope: "public" } }],
  ["seal-checksum", { ChecksumSHA256: "wrong" }],
  ["seal-version", { VersionId: "" }],
  ["seal-time", { LastModified: null }],
])
  add("bad-fence-" + name, "seal", [head({ ...fence, ...patch })], {}, false);
add(
  "seal-never-infers-unknown-head-absence",
  "seal",
  [
    {
      method: "head",
      error: { name: "AccessDenied", message: "Unknown object", status: 403 },
    },
  ],
  {},
  false,
);
add(
  "seal-does-not-weaken-completion",
  "seal",
  [
    head({ ...good, ChecksumSHA256: "wrong" }),
    head({ ...good, ChecksumSHA256: "wrong" }),
  ],
  {},
  false,
);
const nodes = [];
try {
  for (const c of cases) {
    active = { id: c.id, calls: [], steps: structuredClone(c.steps) };
    const client = {
      async send(command) {
        return call(
          command.constructor.name === "HeadObjectCommand" ? "head" : "put",
          command.input,
        );
      },
    };
    const adapter = new S3DirectUploadAdapter(client, c.bucket, c.cell);
    try {
      const input = {
        uploadId: c.uploadId,
        ...c.scope,
        checksum: c.checksum,
        byteLength: c.byteLength,
      };
      let value = await (c.operation === "initiate"
        ? adapter.initiate({
            object: JSON.parse(c.objectJSON),
            expiresAt: c.expiresAt,
            multipart: c.multipart,
          })
        : c.operation === "complete"
          ? adapter.complete(input)
          : c.operation === "recover"
            ? adapter.recoverCompletion(input)
            : adapter.seal(input));
      nodes.push({ ok: true, value: value ?? null, calls: active.calls });
    } catch (e) {
      if (e instanceof assert.AssertionError) throw e;
      nodes.push({
        ok: false,
        error: {
          message: e.message,
          name: e.name,
          status: e.$metadata?.httpStatusCode ?? null,
        },
        calls: active.calls,
      });
    }
    assert.equal(
      nodes.at(-1).ok,
      c.expectedOk,
      "Actual Node admission: " + c.id,
    );
    assert.equal(
      active.steps.length,
      0,
      "Actual Node outcomes consumed: " + c.id,
    );
  }
  const actual = JSON.parse(
    execFileSync(
      "cargo",
      [
        "+1.100.0",
        "run",
        "--locked",
        "--offline",
        "--quiet",
        "--manifest-path",
        "rust/adapters/aws-storage/Cargo.toml",
        "--bin",
        "upload-parity",
      ],
      {
        input: JSON.stringify(cases),
        encoding: "utf8",
        maxBuffer: 32 * 1024 * 1024,
        timeout: 600000,
      },
    ),
  );
  const expected = plain(nodes);
  assert.equal(actual.length, expected.length);
  const differences = [];
  for (let i = 0; i < expected.length; i++)
    try {
      assert.deepEqual(actual[i], expected[i]);
    } catch (e) {
      differences.push({ id: cases[i].id, message: e.message });
    }
  assert.deepEqual(
    differences,
    [],
    "Actual Node/Rust S3 direct-upload lifecycle differences",
  );
  const sourceSha256 = {};
  for (const path of [
    "package-lock.json",
    "rust/packages/storage/Cargo.toml",
    "rust/packages/storage/Cargo.lock",
    "rust/packages/storage/src/lib.rs",
    "adapters/aws/src/index.ts",
    "packages/storage/src/object-key-scope.ts",
    "rust/adapters/aws-storage/Cargo.toml",
    "rust/adapters/aws-storage/Cargo.lock",
    "rust/adapters/aws-storage/src/lib.rs",
    "rust/adapters/aws-storage/src/document.rs",
    "rust/adapters/aws-storage/src/native.rs",
    "rust/adapters/aws-storage/src/bin/upload-parity.rs",
    "adapters/aws/scripts/verify-s3-upload-rust-parity.mjs",
  ])
    sourceSha256[path] = hash(readFileSync(path));
  if (process.env.S3_UPLOAD_PARITY_RECEIPT)
    writeFileSync(
      process.env.S3_UPLOAD_PARITY_RECEIPT,
      JSON.stringify(
        {
          schemaVersion: 1,
          scope: "s3-direct-upload-lifecycle-component",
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
    `${cases.length} actual Node/Rust S3 initiate, complete, recovery and physical-seal cases passed.`,
  );
} finally {
  presigner.getSignedUrl = original;
  globalThis.Date = RealDate;
}
