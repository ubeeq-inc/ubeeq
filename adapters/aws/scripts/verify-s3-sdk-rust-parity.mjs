import assert from "node:assert/strict";
import http from "node:http";
import { readFileSync, writeFileSync } from "node:fs";
import { once } from "node:events";
import { execFile } from "node:child_process";
import { createHash } from "node:crypto";
import { S3Client } from "@aws-sdk/client-s3";
import { S3DirectUploadAdapter } from "../dist/index.js";
const hash = (s) => createHash("sha256").update(s).digest("hex");
const object = {
  bucket: "objects",
  key: "cells/cell/creators/creator/exports/output",
  contentType: "video/mp4",
  byteLength: 4,
  checksum: "a".repeat(64),
  scope: "private",
  writtenAt: "untrusted",
};
const uploadId = Buffer.from(JSON.stringify(object)).toString("base64url"),
  scope = { cellId: "cell", creatorId: "creator" },
  empty = hash(new Uint8Array());
const sum64 = (s) => Buffer.from(s, "hex").toString("base64");
const sealHash = hash(
  JSON.stringify([
    object.bucket,
    object.key,
    object.byteLength,
    object.checksum,
    object.contentType,
    object.scope,
  ]),
);
const good = {
  "content-length": "4",
  "content-type": "video/mp4",
  "x-amz-version-id": "version",
  "x-amz-checksum-sha256": sum64(object.checksum),
  "x-amz-meta-checksum": object.checksum,
  "x-amz-meta-scope": "private",
  "x-amz-meta-bytelength": "4",
  "last-modified": "Thu, 10 Dec 2026 12:00:01 GMT",
};
const fence = {
  "content-length": "0",
  "content-type": "application/octet-stream",
  "x-amz-version-id": "fence",
  "x-amz-checksum-sha256": sum64(empty),
  "x-amz-meta-checksum": empty,
  "x-amz-meta-scope": "private",
  "x-amz-meta-bytelength": "0",
  "x-amz-meta-ubeeq-upload-seal": sealHash,
  "last-modified": good["last-modified"],
};
const H = (headers) => ({ method: "HEAD", status: 200, headers }),
  missing = () => ({
    method: "HEAD",
    status: 404,
    headers: { "x-amzn-errortype": "NotFound" },
  }),
  P = (status = 200) => ({ method: "PUT", status, headers: {} });
const cases = [
  {
    id: "completed-immutable-receipt",
    operation: "complete",
    steps: [H(good)],
  },
  { id: "recovered-immutable-receipt", operation: "recover", steps: [H(good)] },
  { id: "not-found-only-is-absent", operation: "recover", steps: [missing()] },
  ...[403, 412, 500].map((status) => ({
    id: "unknown-" + status,
    operation: "recover",
    steps: [{ method: "HEAD", status, headers: {} }],
  })),
  {
    id: "invalid-checksum-remains-unknown",
    operation: "recover",
    steps: [H({ ...good, "x-amz-checksum-sha256": sum64("b".repeat(64)) })],
  },
  { id: "seal-retains-current-version", operation: "seal", steps: [H(fence)] },
  {
    id: "seal-resolves-accepted-original",
    operation: "seal",
    steps: [H(good), H(good)],
  },
  {
    id: "seal-conditional-write-verified",
    operation: "seal",
    steps: [missing(), P(), H(fence)],
  },
  {
    id: "seal-412-race-verified",
    operation: "seal",
    steps: [missing(), P(412), H(fence)],
  },
  { id: "seal-403-stops", operation: "seal", steps: [missing(), P(403)] },
  {
    id: "seal-head-403-stops",
    operation: "seal",
    steps: [{ method: "HEAD", status: 403, headers: {} }],
  },
  {
    id: "seal-unknown-put-recovered",
    operation: "seal",
    steps: [missing(), { method: "PUT", destroy: true }, H(fence)],
  },
  {
    id: "seal-preserves-accepted-race",
    operation: "seal",
    steps: [missing(), P(412), H(good), H(good)],
  },
];
const relevant = [
  "content-length",
  "content-type",
  "if-none-match",
  "x-amz-checksum-mode",
  "x-amz-checksum-sha256",
  "x-amz-meta-ubeeq-upload-seal",
  "x-amz-meta-checksum",
  "x-amz-meta-scope",
  "x-amz-meta-bytelength",
];
async function run(c, language) {
  const steps = structuredClone(c.steps),
    calls = [];
  let serverError;
  const server = http.createServer(async (req, res) => {
    try {
      const step = steps.shift();
      assert.ok(step, "Unexpected SDK request: " + c.id);
      assert.equal(req.method, step.method, c.id);
      const chunks = [];
      for await (const chunk of req) chunks.push(chunk);
      const body = Buffer.concat(chunks);
      const headers = Object.fromEntries(
        relevant
          .filter((k) => req.headers[k] !== undefined)
          .map((k) => [k, req.headers[k]]),
      );
      const requestURL = new URL(req.url, "http://localhost");
      assert.ok(
        [...requestURL.searchParams.keys()].every((k) => k === "x-id"),
        "No resource-version or extra SDK query",
      );
      const operationId = requestURL.searchParams.getAll("x-id");
      assert.ok(operationId.length <= 1);
      if (operationId.length)
        assert.equal(
          operationId[0],
          req.method === "PUT" ? "PutObject" : "HeadObject",
        );
      calls.push({
        method: req.method,
        path: requestURL.pathname,
        headers,
        body: [...body],
      });
      assert.ok(
        req.headers.authorization?.startsWith("AWS4-HMAC-SHA256 "),
        "Actual signed SDK request",
      );
      assert.equal(requestURL.pathname, "/objects/" + object.key);
      if (req.method === "PUT") {
        assert.equal(headers["if-none-match"], "*");
        assert.equal(headers["x-amz-checksum-sha256"], sum64(empty));
        assert.equal(body.byteLength, 0);
      }
      if (step.destroy) {
        req.socket.destroy();
        return;
      }
      res.writeHead(step.status, { ...step.headers, connection: "close" });
      res.end();
    } catch (e) {
      serverError = e;
      res.writeHead(500);
      res.end();
    }
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const endpoint = "http://127.0.0.1:" + server.address().port;
  let result, client;
  try {
    if (language === "node") {
      client = new S3Client({
        region: "us-east-2",
        endpoint,
        forcePathStyle: true,
        maxAttempts: 1,
        credentials: { accessKeyId: "SYNTHETIC", secretAccessKey: "SYNTHETIC" },
      });
      const adapter = new S3DirectUploadAdapter(client, "objects", "cell"),
        input = {
          uploadId,
          ...scope,
          checksum: object.checksum,
          byteLength: 4,
        };
      try {
        const value = await (c.operation === "complete"
          ? adapter.complete(input)
          : c.operation === "recover"
            ? adapter.recoverCompletion(input)
            : adapter.seal(input));
        result = { ok: true, value: value ?? null };
      } catch (e) {
        result = {
          ok: false,
          error: e.$metadata?.httpStatusCode
            ? { status: e.$metadata.httpStatusCode }
            : { message: e.message },
        };
      }
    } else {
      const r = await new Promise((resolve, reject) => {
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
            "sdk-wire-parity",
          ],
          { timeout: 120000, maxBuffer: 8 * 1024 * 1024 },
          (error, stdout, stderr) =>
            error
              ? reject(Object.assign(error, { stderr }))
              : resolve({ stdout }),
        );
        child.stdin.end(
          JSON.stringify({
            endpoint,
            operation: c.operation,
            uploadId,
            checksum: object.checksum,
          }),
        );
      });
      result = JSON.parse(r.stdout);
    }
  } finally {
    client?.destroy();
    await new Promise((resolve) => server.close(resolve));
    server.closeAllConnections();
  }
  if (serverError) throw serverError;
  assert.equal(
    steps.length,
    0,
    "SDK outcomes consumed: " + language + " " + c.id,
  );
  return { result: JSON.parse(JSON.stringify(result)), calls };
}
// Feed each child explicitly without blocking the fixture's event loop. Both
// SDK clients use fixture credentials and the same loopback-only protocol.
for (const c of cases) {
  const node = await run(c, "node");
  const rust = await run(c, "rust");
  assert.deepEqual(rust, node, "Actual Node/Rust SDK wire difference: " + c.id);
}
console.log(`${cases.length} actual Node/Rust S3 SDK wire cases passed.`);

if (process.env.S3_SDK_PARITY_RECEIPT) {
  const sourceSha256 = {};
  for (const path of [
    "package-lock.json",
    "adapters/aws/src/index.ts",
    "packages/storage/src/object-key-scope.ts",
    "rust/packages/storage/Cargo.toml",
    "rust/packages/storage/Cargo.lock",
    "rust/packages/storage/src/lib.rs",
    "rust/adapters/aws-storage/Cargo.toml",
    "rust/adapters/aws-storage/Cargo.lock",
    "rust/adapters/aws-storage/src/lib.rs",
    "rust/adapters/aws-storage/src/document.rs",
    "rust/adapters/aws-storage/src/native.rs",
    "rust/adapters/aws-storage/src/bin/sdk-wire-parity.rs",
    "adapters/aws/scripts/verify-s3-sdk-rust-parity.mjs",
  ])
    sourceSha256[path] = hash(readFileSync(path));
  writeFileSync(
    process.env.S3_SDK_PARITY_RECEIPT,
    JSON.stringify(
      {
        schemaVersion: 1,
        scope: "actual-s3-sdk-upload-wire",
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
}
