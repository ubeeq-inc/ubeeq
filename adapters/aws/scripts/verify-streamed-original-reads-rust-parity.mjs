// Actual unchanged Node and Rust S3 SDKs read one explicit loopback provider.
// No request/response is replaced inside either SDK. Fixture receipts are data,
// never Creator, job or byte-integrity authority.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { execFile } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { S3Client } from "@aws-sdk/client-s3";
import { S3ObjectStorage } from "../dist/index.js";
import { inspectStoredObjectStream } from "../../../packages/storage/dist/index.js";

const cases = [];
function add(label, changes = {}) {
  const key = `cells/cell/creators/creator/stream-${cases.length}`;
  const value = {
    label,
    cell: "cell",
    object: { bucket: "objects", key, versionId: "actual+version/1" },
    length: 17,
    expectedOk: true,
    ...changes,
  };
  value.fixtureKey = value.object.key;
  cases.push(value);
  return value;
}
for (const length of [0, 1, 17, 65537, 1024 * 1024, 8 * 1024 * 1024])
  add("full:" + length, { length });
add("default-content-type", { omitType: true });
add("default-private-scope", { omitScope: true });
add("retained-scope", { scope: "restricted" });
add("full-provider-checksum", { checksum: "a".repeat(64) });
add("provider-checksum-is-not-byte-integrity", {
  checksum: "provider-metadata",
});
add("actual-written-time", { lastModified: "Wed, 21 Oct 2015 07:28:00 GMT" });
add("epoch-written-time", { lastModified: "Thu, 01 Jan 1970 00:00:00 GMT" });
const encoded = add("literal-key-and-version");
encoded.object.key = encoded.fixtureKey =
  "cells/cell/creators/creator/a δ +#.mp4";
// S3 version IDs travel in HTTP response headers; use an opaque ASCII value.
// The physical object key still exercises literal Unicode and reserved bytes.
encoded.object.versionId = "opaque +/A=";
const prefixed = add("already-qualified-prefix", { prefix: "cells/cell" });
for (const version of [undefined, "", "null"]) {
  const c = add("invalid-version:" + version, {
    expectedOk: false,
    expectedRequests: 0,
  });
  if (version === undefined) delete c.object.versionId;
  else c.object.versionId = version;
}
const foreign = add("foreign-bucket", {
  expectedOk: false,
  expectedRequests: 0,
});
foreign.object.bucket = "foreign";
const missing = add("missing-bucket", {
  expectedOk: false,
  expectedRequests: 0,
});
delete missing.object.bucket;
for (const key of [
  "cells/other/private",
  "cells/cell/../escape",
  "cells/cell/a%2fb",
  "cells/cell/a\\b",
]) {
  const c = add("invalid-cell-key:" + key, {
    expectedOk: false,
    expectedRequests: 0,
  });
  c.object.key = c.fixtureKey = key;
}
add("would-rewrite-physical-key", {
  prefix: "unrelated",
  cell: null,
  expectedOk: false,
  expectedRequests: 0,
});
add("cell-check-before-key-rewrite", {
  prefix: "unrelated",
  expectedOk: false,
  expectedRequests: 0,
});
add("wrong-returned-version", {
  returnedVersion: "other-version",
  expectedOk: false,
});
add("absent-returned-version", { omitVersion: true, expectedOk: false });
add("no-content-length", { omitLength: true, expectedOk: false });
add("provider-missing-version", { status: 404, expectedOk: false });
add("close-before-iteration", {
  operation: "open-close",
  length: 8 * 1024 * 1024,
  slow: true,
});
add("close-after-prefix", {
  readBytes: 4096,
  length: 8 * 1024 * 1024,
  slow: true,
});
add("close-on-version-rejection", {
  returnedVersion: "foreign-version",
  expectedOk: false,
  length: 8 * 1024 * 1024,
  slow: true,
});

const pattern = Buffer.alloc(16384);
for (let i = 0; i < pattern.length; i++) pattern[i] = i % 251;
function checksumFor(length) {
  const hash = createHash("sha256");
  for (let n = 0; n < length; n += pattern.length)
    hash.update(pattern.subarray(0, Math.min(pattern.length, length - n)));
  return hash.digest("hex");
}
function inspectCase(label, changes = {}, changeReceipt = () => {}) {
  const c = add("inspect:" + label, {
    operation: "inspect",
    maximumBytes: 8 * 1024 * 1024,
    ...changes,
  });
  Object.assign(c.object, {
    byteLength: c.length,
    contentType: "video/mp4",
    scope: "private",
    checksum: checksumFor(c.length),
  });
  changeReceipt(c.object);
  return c;
}
for (const length of [1, 17, 65537, 8 * 1024 * 1024])
  inspectCase("full:" + length, { length });
inspectCase("provider-checksum", { checksum: checksumFor(17) });
inspectCase(
  "bad-byte-hash",
  { expectedOk: false },
  (o) => (o.checksum = "0".repeat(64)),
);
inspectCase("corrupted-provider-bytes", { expectedOk: false, corrupt: true });
inspectCase("foreign-checksum-metadata", {
  expectedOk: false,
  checksum: "f".repeat(64),
});
for (const [key, value] of [
  ["contentType", "audio/aac"],
  ["scope", "restricted"],
  ["byteLength", 18],
])
  inspectCase(
    "metadata:" + key,
    { expectedOk: false },
    (o) => (o[key] = value),
  );
for (const [key, value] of [
  ["byteLength", 0],
  ["byteLength", -1],
  ["byteLength", 1.5],
  ["byteLength", 9007199254740992],
  ["versionId", "null"],
  ["checksum", "F".repeat(64)],
  ["checksum", "x"],
])
  inspectCase(
    "invalid-receipt:" + key + ":" + value,
    { expectedOk: false, expectedRequests: 0 },
    (o) => (o[key] = value),
  );
inspectCase("over-budget", {
  expectedOk: false,
  expectedRequests: 0,
  maximumBytes: 16,
});
inspectCase(
  "metadata-rejection-early-close",
  { expectedOk: false, length: 8 * 1024 * 1024, slow: true },
  (o) => (o.scope = "restricted"),
);
for (const maximumBytes of [0, -1, 1.5, 9007199254740992])
  inspectCase("invalid-budget:" + maximumBytes, {
    expectedOk: false,
    expectedRequests: 0,
    maximumBytes,
  });
const traces = [],
  transports = [];
let language;
const server = createServer(async (req, res) => {
  const url = new URL(req.url, "http://fixture"),
    key = decodeURIComponent(url.pathname).replace(/^\/objects\//, "");
  const c = cases.find((c) => c.fixtureKey === key);
  assert.ok(c, "Unexpected physical request: " + req.url);
  const trace = {
    language,
    label: c.label,
    method: req.method,
    path: url.pathname,
    version: url.searchParams.get("versionId"),
  };
  traces.push(trace);
  const physical = {
    language,
    label: c.label,
    produced: 0,
    finished: false,
    closed: false,
  };
  transports.push(physical);
  res.on("close", () => {
    physical.closed = true;
  });
  res.on("error", () => {});
  if (c.status) {
    res.writeHead(c.status, { "content-type": "application/xml" });
    res.end(
      "<Error><Code>NoSuchVersion</Code><Message>The exact version is unavailable.</Message></Error>",
    );
    return;
  }
  const headers = {};
  if (!c.omitLength) headers["content-length"] = c.length;
  if (!c.omitVersion)
    headers["x-amz-version-id"] = c.returnedVersion ?? c.object.versionId;
  if (!c.omitType) headers["content-type"] = "video/mp4";
  if (!c.omitScope) headers["x-amz-meta-scope"] = c.scope ?? "private";
  if (c.checksum !== undefined) headers["x-amz-meta-checksum"] = c.checksum;
  if (c.lastModified) headers["last-modified"] = c.lastModified;
  res.writeHead(200, headers);
  res.flushHeaders();
  while (physical.produced < c.length && !physical.closed) {
    let chunk = pattern.subarray(
      0,
      Math.min(pattern.length, c.length - physical.produced),
    );
    if (c.corrupt && physical.produced === 0) {
      chunk = Buffer.from(chunk);
      chunk[0] ^= 1;
    }
    if (!res.write(chunk))
      await new Promise((resolve) => {
        const done = () => {
          res.removeListener("drain", done);
          res.removeListener("close", done);
          resolve();
        };
        res.once("drain", done);
        res.once("close", done);
      });
    physical.produced += chunk.length;
    if (c.slow) await new Promise((resolve) => setTimeout(resolve, 2));
  }
  if (!physical.closed) {
    physical.finished = true;
    res.end();
  }
});
await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
const endpoint = `http://127.0.0.1:${server.address().port}/`;
const client = new S3Client({
  endpoint,
  region: "us-east-2",
  forcePathStyle: true,
  maxAttempts: 1,
  credentials: { accessKeyId: "SYNTHETIC", secretAccessKey: "SYNTHETIC" },
});
const outputs = [];
try {
  language = "node";
  for (const c of cases) {
    try {
      const storage = new S3ObjectStorage(
        client,
        "objects",
        c.cell ?? undefined,
        c.prefix,
      );
      if (c.operation === "inspect") {
        const value = await inspectStoredObjectStream(
          storage,
          c.object,
          c.maximumBytes,
        );
        outputs.push({ ok: true, value });
        assert.equal(c.expectedOk, true, "Original inspection: " + c.label);
        continue;
      }
      const stream = await storage.openReadStream(c.object),
        object = structuredClone(stream.object),
        hash = createHash("sha256");
      let size = 0,
        complete = false;
      try {
        if (c.operation !== "open-close") {
          const iterator = stream.body[Symbol.asyncIterator]();
          while (c.readBytes === undefined || size < c.readBytes) {
            const next = await iterator.next();
            if (next.done) {
              complete = true;
              break;
            }
            const chunk = Buffer.from(next.value),
              take =
                c.readBytes === undefined
                  ? chunk.length
                  : Math.min(chunk.length, c.readBytes - size);
            hash.update(chunk.subarray(0, take));
            size += take;
          }
        }
      } finally {
        await stream.close();
        await stream.close();
        assert.equal(
          stream.body.destroyed,
          true,
          "Actual SDK body destroyed before client teardown",
        );
      }
      outputs.push({
        ok: true,
        value: {
          object,
          sizeBytes: size,
          checksumSha256: hash.digest("hex"),
          complete,
        },
      });
    } catch (e) {
      outputs.push({
        ok: false,
        error: {
          message: e.message,
          name: e.name,
          status: e.$metadata?.httpStatusCode ?? null,
        },
      });
    }
    assert.equal(
      outputs.at(-1).ok,
      c.expectedOk,
      "Original outcome: " + c.label,
    );
    if (c.slow) {
      const physical = transports.find(
        (t) => t.language === "node" && t.label === c.label,
      );
      for (let i = 0; i < 100 && !physical.closed; i++)
        await new Promise((resolve) => setTimeout(resolve, 10));
      // This assertion precedes client.destroy(). SDK/client teardown cannot
      // substitute for this particular stream's actual close or rejection.
      assert.equal(
        physical.closed,
        true,
        c.label + " disposed before SDK client teardown",
      );
      assert.equal(
        physical.finished,
        false,
        c.label + " disposed before complete body",
      );
      assert.ok(physical.produced < c.length, c.label + " producer stopped");
    }
  }
  client.destroy();
  language = "rust";
  const actual = await new Promise((resolve, reject) => {
    const child = execFile(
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
        "stream-reads-parity",
      ],
      { encoding: "utf8", maxBuffer: 8 * 1024 * 1024, timeout: 600000 },
      (error, out, err) => {
        if (error) reject(Error(err + "\n" + error));
        else
          try {
            resolve(JSON.parse(out));
          } catch (e) {
            reject(e);
          }
      },
    );
    child.stdin.end(JSON.stringify({ endpoint, cases }));
  });
  // Use the original JSON boundary: optional undefined metadata fields are
  // omitted exactly as the unchanged Node adapter serializes them.
  const wireExpected = JSON.parse(JSON.stringify(outputs));
  assert.equal(actual.length, wireExpected.length);
  for (const [i, c] of cases.entries())
    assert.deepEqual(actual[i], wireExpected[i], c.label);
  for (const c of cases) {
    const pair = traces.filter((t) => t.label === c.label);
    for (const lang of ["node", "rust"])
      assert.equal(
        pair.filter((t) => t.language === lang).length,
        c.expectedRequests ?? 1,
        c.label + " actual SDK requests",
      );
    if (pair.length)
      assert.deepEqual(
        pair
          .filter((t) => t.language === "rust")
          .map(({ language, ...t }) => t),
        pair
          .filter((t) => t.language === "node")
          .map(({ language, ...t }) => t),
        c.label + " exact signed method/path/version selection",
      );
  }
  // Observe disposal at the actual server, independently of close's return.
  for (
    let i = 0;
    i < 100 &&
    transports.some(
      (t) => cases.find((c) => c.label === t.label).slow && !t.closed,
    );
    i++
  )
    await new Promise((resolve) => setTimeout(resolve, 10));
  for (const c of cases.filter((c) => c.slow))
    for (const lang of ["node", "rust"]) {
      const physical = transports.find(
        (t) => t.label === c.label && t.language === lang,
      );
      assert.equal(physical.closed, true, c.label + " actual socket close");
      assert.equal(physical.finished, false, c.label + " not fully streamed");
      assert.ok(
        physical.produced < c.length,
        c.label + " producer stopped before full body",
      );
    }
  const sha = (bytes) => createHash("sha256").update(bytes).digest("hex");
  const receipt = {
    schemaVersion: 1,
    scope: "actual-node-rust-exact-version-sdk-streams",
    cases: cases.length,
    fixtureSha256: sha(JSON.stringify(cases)),
    resultSha256: sha(JSON.stringify(outputs)),
    requestTraces: traces,
    transportChecks: transports.filter(
      (t) => cases.find((c) => c.label === t.label).slow,
    ),
    sourceSha256: Object.fromEntries(
      [
        "adapters/aws/src/index.ts",
        "packages/storage/src/object-key-scope.ts",
        "packages/storage/src/original-stream.ts",
        "rust/packages/storage/src/original_stream.rs",
        "rust/packages/storage/src/lib.rs",
        "rust/packages/storage/Cargo.toml",
        "rust/packages/storage/Cargo.lock",
        "rust/packages/storage/src/original_stream/tests.rs",
        "rust/adapters/aws-storage/src/reads.rs",
        "rust/adapters/aws-storage/src/reads/streams.rs",
        "rust/adapters/aws-storage/src/lib.rs",
        "rust/adapters/aws-storage/src/bin/stream-reads-parity.rs",
        "rust/adapters/aws-storage/Cargo.toml",
        "rust/adapters/aws-storage/Cargo.lock",
        "adapters/aws/scripts/verify-streamed-original-reads-rust-parity.mjs",
        "package-lock.json",
      ].map((file) => [file, sha(readFileSync(file))]),
    ),
    byteIntegrityQualified: true,
    currentSourceAuthorityQualified: false,
    applicationQualified: false,
  };
  if (process.env.STREAMED_ORIGINAL_READS_RECEIPT)
    writeFileSync(
      process.env.STREAMED_ORIGINAL_READS_RECEIPT,
      JSON.stringify(receipt, null, 2) + "\n",
    );
  console.log(
    JSON.stringify({
      cases: cases.length,
      requests: traces.length,
      actualEarlyCloses: receipt.transportChecks.length,
      fixtureSha256: receipt.fixtureSha256,
    }),
  );
} finally {
  client.destroy();
  server.closeAllConnections();
  await new Promise((resolve) => server.close(resolve));
}
