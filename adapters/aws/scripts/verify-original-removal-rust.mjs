import { StorageClosureOutbox } from "../../../packages/runtime/dist/storage-closure-outbox.js";
import { UsageSettlementOutbox } from "../../../packages/runtime/dist/usage-settlement-outbox.js";
// Real clients, deterministic localhost fixtures, synthetic credentials.
// Any success must include the actual version-specific absence evidence.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { execFile, execFileSync } from "node:child_process";
import { createServer } from "node:http";
import { join } from "node:path";
import { S3Client } from "@aws-sdk/client-s3";
import { removeOwnedS3Version } from "../dist/owned-version-removal.js";
import { validateOwnedVersionAbsence } from "@ubeeq/storage";
import { sourceFileOriginalObjectKey } from "../../../packages/runtime/dist/source-file-uploads.js";
import { ownedEvidenceHash as evidence } from "../../../packages/runtime/dist/owned-object-writes.js";

const root = "rust/adapters/aws-storage";
execFileSync(
  "cargo",
  [
    "+1.100.0",
    "build",
    "--locked",
    "--offline",
    "--quiet",
    "--manifest-path",
    root + "/Cargo.toml",
    "--features",
    "originals",
    "--example",
    "original-removal",
  ],
  { stdio: "inherit" },
);
const exe = join(
  process.env.CARGO_TARGET_DIR ?? root + "/target",
  "debug",
  "examples",
  "original-removal",
);
const hash = (bytes) => createHash("sha256").update(bytes).digest("hex");
const b64 = (hex) => Buffer.from(hex, "hex").toString("base64");
const ids = {
  instanceId: "instance",
  tenantId: "tenant",
  creatorId: "creator",
  cellId: "cell",
  fileId: "file",
};
const region = "ca-central-1",
  bucket = "private-originals",
  key = sourceFileOriginalObjectKey(ids);
const body = Buffer.from("original");
const object = {
  bucket,
  key,
  contentType: "text/plain",
  byteLength: body.length,
  checksum: hash(body),
  scope: "private",
};
const version = "original+id/one=";
const at = "2023-11-14T22:12:00.000Z",
  expiresAt = "2023-11-14T22:23:20.000Z";
const receipt = { ...object, versionId: version, writtenAt: at };
const file = {
  creatorId: "creator",
  fileId: "file",
  mimeType: object.contentType,
  sizeBytes: object.byteLength,
  storageKey: key,
  uploadState: "cancelled",
  revision: 3,
  cancellation: { requestedAt: at, requestedByUserId: "editor" },
};
const encode = (value) =>
  Buffer.from(JSON.stringify(value)).toString("base64url");
function fixture(fault) {
  const part = { partNumber: 1, headers: { "if-none-match": "*" }, expiresAt };
  if (fault === "unsafe") delete part.headers["if-none-match"];
  const upload = {
    uploadId: encode(
      fault === "swapped-ticket" ? { ...object, key: key + "-other" } : object,
    ),
    object,
    parts: [part],
    expiresAt,
  };
  const value = {
    fileId: "file",
    creatorId: "creator",
    actorId: "actor",
    phase: "retained",
    schemaVersion: 1,
    reservation: "reserved",
    object,
    requestHash: evidence(["file", "creator", "actor", object]),
    createdAt: "2023-11-14T22:00:00.000Z",
    expiresAt,
    provider: upload,
  };
  if (fault.startsWith("recover-")) value.phase = "issued";
  else if (fault.startsWith("close-")) {
    value.phase = "closing";
    value.closingAt = at;
  } else
    Object.assign(value, { usageIntentId: "usage", completedObject: receipt });
  const journal = {
    id:
      "source-upload-" +
      evidence(["instance", "cell", "tenant", "creator", "file"]),
    dataHomeAssignedAt: at,
    routingRevision: 3,
    namespace: "runtime-source-file-upload",
    scopeId: "creator",
    instanceId: "instance",
    homeCellId: "cell",
    dataHomeRegion: region,
    revision: 1,
    key: "file",
    value,
  };
  if (value.usageIntentId)
    value.usageIntentId = evidence([
      "instance",
      "runtime-usage-settlement",
      "creator",
      "source-original:" + journal.id,
    ]);
  return {
    journal,
    file,
    mode: value.phase === "retained" ? "purge" : "recover",
    wrongTenant: fault === "foreign-tenant",
    wrongPrefix: fault === "foreign-prefix",
  };
}

function wire(fault, expectedKey = key) {
  const calls = [],
    violations = [];
  let original = !["absent", "recover-missing", "close-empty"].includes(fault);
  let current = original ? version : null;
  let fence,
    puts = 0;
  const server = createServer((req, res) => {
    const error = (status, code) => {
      res.writeHead(status, { "content-type": "application/xml" });
      res.end("<Error><Code>" + code + "</Code></Error>");
    };
    try {
      const url = new URL(req.url, "http://127.0.0.1");
      assert.equal(decodeURIComponent(url.pathname), "/" + bucket + "/" + expectedKey);
      const id = url.searchParams.get("versionId");
      const method = req.method;
      calls.push([method, id]);
      if (method === "HEAD") {
        assert.equal(req.headers["x-amz-checksum-mode"], "ENABLED");
        if (id !== null) assert.equal(id, version);
        if (fault === "denied" || (fault === "denied-proof" && !original && id))
          return error(403, "AccessDenied");
        if (fault === "service-error" && id) return error(500, "InternalError");
        let head;
        if (id === null && fence) {
          head = { ...fence };
          if (fault === "lost-fence" && !original) head.id = "replacement";
        } else if (original) {
          head = {
            id: fault === "foreign-current" ? "another" : version,
            length: body.length,
            type: object.contentType,
            etag: '"original-etag"',
            metadata: {
              checksum: object.checksum,
              scope: "private",
              bytelength: String(body.length),
            },
          };
          if (fault === "corrupt-version" && id) head.length++;
          if (fault === "corrupt-receipt")
            head.metadata.checksum = hash("other");
          if (fault === "missing-etag") delete head.etag;
        } else return error(404, "NoSuchKey");
        res.setHeader("x-amz-version-id", head.id);
        res.setHeader("content-length", head.length);
        res.setHeader("content-type", head.type);
        res.setHeader("last-modified", new Date(at).toUTCString());
        if (head.etag) res.setHeader("etag", head.etag);
        res.setHeader("x-amz-checksum-sha256", b64(head.metadata.checksum));
        for (const [k, v] of Object.entries(head.metadata))
          res.setHeader("x-amz-meta-" + k, v);
        return res.end();
      }
      if (method === "PUT") {
        assert.equal(id, null);
        assert.equal(req.headers["content-length"], "0");
        assert.equal(req.headers["content-type"], "application/octet-stream");
        assert.equal(req.headers["x-amz-checksum-sha256"], b64(hash("")));
        if (current) {
          assert.equal(req.headers["if-match"], '"original-etag"');
          assert.equal(req.headers["if-none-match"], undefined);
        } else assert.equal(req.headers["if-none-match"], "*");
        puts++;
        if (fault === "racing" || (fault === "conflict" && puts === 1))
          return error(412, "PreconditionFailed");
        if (fault === "put-denied") return error(403, "AccessDenied");
        const metadata = Object.fromEntries(
          Object.entries(req.headers)
            .filter(([k]) => k.startsWith("x-amz-meta-"))
            .map(([k, v]) => [k.slice(11), v]),
        );
        assert.match(
          metadata[
            fault.startsWith("close-")
              ? "ubeeq-upload-seal"
              : "ubeeq-owned-removal"
          ],
          /^[a-f0-9]{64}$/,
        );
        assert.equal(metadata.scope, "private");
        assert.equal(metadata.checksum, hash(""));
        assert.equal(metadata.bytelength, "0");
        if (fault === "corrupt-fence") metadata.scope = "public";
        current = fault === "null-fence" ? "null" : "empty-fence";
        fence = {
          id: current,
          length: 0,
          type: "application/octet-stream",
          etag: '"permanent"',
          metadata,
        };
        if (fault === "lost-put") return req.socket.destroy();
        res.setHeader("x-amz-version-id", current);
        return res.end();
      }
      assert.equal(method, "DELETE");
      assert.equal(id, version);
      assert.equal(current, "empty-fence");
      assert.equal(original, true);
      if (fault === "delete-denied") return error(403, "AccessDenied");
      if (fault !== "ineffective-delete") original = false;
      if (fault === "lost-delete") return req.socket.destroy();
      res.statusCode = 204;
      res.end();
    } catch (e) {
      violations.push(e);
      error(500, "InvalidRequest");
    }
  });
  return {
    server,
    calls,
    violations,
    state: () => ({ original, current, puts }),
  };
}

function rust(port, input) {
  return new Promise((resolve, reject) => {
    const child = execFile(exe, [], { timeout: 15000 }, (err, out) => {
      if (err) return reject(err);
      try {
        resolve(JSON.parse(out));
      } catch (e) {
        reject(e);
      }
    });
    child.stdin.end(JSON.stringify({ ...input, port }));
  });
}

async function compareIntent(journal, r) {
  const repositories = {
    hostRecords: { get: async () => undefined, create: async (row) => row },
  };
  const quota = {
    closeStorageReservation: async () => {
      throw Error("Unexpected settlement");
    },
  };
  const Outbox = r.seal ? StorageClosureOutbox : UsageSettlementOutbox;
  const outbox = new Outbox(repositories, quota, "instance", "cell");
  const input = {
    creatorId: "creator",
    operation: "upload.original",
    idempotencyKey: "source-original:" + journal.id,
    ...(r.seal
      ? {
          reservedBytes: body.length,
          proofId: r.seal.proofId,
          observedAt: r.seal.closedAt,
        }
      : { storageBytesDelta: body.length, observedAt: r.receipt.writtenAt }),
  };
  assert.deepEqual(r.intent, await outbox.enqueue(input, journal, {}));
}
async function run(fault, language, asset = false) {
  const path = asset ? "cells/cell/creators/creator/previews/asset-1" : key;
  const f = wire(fault, path);
  await new Promise((resolve, reject) =>
    f.server.once("error", reject).listen(0, "127.0.0.1", resolve),
  );
  const port = f.server.address().port;
  const client = new S3Client({
    endpoint: "http://127.0.0.1:" + port,
    region,
    forcePathStyle: true,
    maxAttempts: 1,
    credentials: { accessKeyId: "FIXTURE", secretAccessKey: "FIXTURE" },
  });
  const input = fixture(fault);
  const request = {
    object: receipt,
    upload: input.journal.value.provider,
    cellId: "cell",
    creatorId: "creator",
  };
  if (asset) {
    const owned = { ...object, key: path };
    request.object = { ...receipt, key: path };
    request.upload = {
      ...request.upload,
      object: owned,
      uploadId: encode(fault === "swapped-ticket" ? object : owned),
    };
    if (fault === "wrong-owner") request.creatorId = "other";
    if (fault === "wrong-key") request.object.key += "-sibling";
    input.mode = "asset";
    input.request = request;
  }
  const once = async () => {
    if (language === "rust") return rust(port, input);
    try {
      const proof = await removeOwnedS3Version(
        client,
        { bucket, cellId: "cell", keyPrefix: "cells/cell" },
        request,
      );
      return { ok: true, proof };
    } catch {
      return { ok: false };
    }
  };
  try {
    const results = [];
    for (let i = 0; i < (["lost-put", "normal"].includes(fault) ? 2 : 1); i++) {
      const r = await once();
      if (language === "rust" && r.ok && (r.receipt || r.seal))
        await compareIntent(input.journal, r);
      assert.deepEqual(f.violations, [], fault);
      if ((input.mode === "purge" || asset) && r.ok) {
        validateOwnedVersionAbsence(request, r.proof);
        const p = r.proof;
        assert.equal(
          p.proofId,
          hash(
            JSON.stringify([
              p.targetFingerprint,
              p.fence.object.versionId,
              "actual-version-404",
              p.observedAt,
            ]),
          ),
        );
        assert.ok(!f.state().original && f.state().current === "empty-fence");
      }
      if (language === "rust") {
        assert.equal(
          r.credited,
          input.mode === "purge" && r.ok ? body.length : 0,
          fault,
        );
        if (!r.ok) assert.equal(r.proof, null, fault);
      }
      results.push({
        ok: r.ok,
        fence: r.proof?.fence,
        target: r.proof?.targetFingerprint,
      });
      if (fault === "recover-present" || fault === "close-completed") {
        assert.equal(r.phase, "retained");
        assert.deepEqual(r.receipt, receipt);
      }
      if (fault === "close-empty") {
        assert.equal(r.phase, "sealed");
        assert.equal(r.seal.retainedFence.versionId, "empty-fence");
      }
      if (fault === "recover-missing") {
        assert.equal(r.phase, "issued");
        assert.equal(r.receipt, null);
      }
    }
    return { results, calls: f.calls, ...f.state() };
  } finally {
    client.destroy();
    await new Promise((resolve) => f.server.close(resolve));
  }
}

const cases = [
  "normal",
  "absent",
  "conflict",
  "lost-put",
  "lost-delete",
  "denied",
  "denied-proof",
  "service-error",
  "foreign-current",
  "corrupt-version",
  "corrupt-receipt",
  "missing-etag",
  "racing",
  "put-denied",
  "corrupt-fence",
  "null-fence",
  "delete-denied",
  "ineffective-delete",
  "lost-fence",
  "unsafe",
];
for (const fault of cases) {
  const expected = await run(fault, "node");
  const actual = await run(fault, "rust");
  assert.deepEqual(actual, expected, fault);
  const asset = await run(fault, "rust", true);
  assert.deepEqual(asset, await run(fault, "node", true), "asset " + fault);
  assert.deepEqual(asset.calls, actual.calls, "same storage protocol " + fault);
  assert.deepEqual(asset.results.map((r) => r.ok), actual.results.map((r) => r.ok));
  const succeeds = [
    "normal",
    "absent",
    "conflict",
    "lost-put",
    "lost-delete",
  ].includes(fault);
  assert.equal(actual.results.at(-1).ok, succeeds, fault);
  if (fault === "lost-put") assert.equal(actual.results[0].ok, false);
  const deletes = actual.calls.filter(([method]) => method === "DELETE");
  assert.equal(
    deletes.length,
    [
      "normal",
      "conflict",
      "lost-put",
      "lost-delete",
      "denied-proof",
      "delete-denied",
      "ineffective-delete",
      "lost-fence",
    ].includes(fault)
      ? 1
      : 0,
    fault,
  );
}
for (const fault of ["swapped-ticket", "foreign-prefix", "foreign-tenant", "wrong-owner", "wrong-key"]) {
  const rejected = await run(fault, "rust", true);
  assert.equal(rejected.results[0].ok, false, fault);
  assert.deepEqual(rejected.calls, [], fault);
}
console.log(cases.length + " generated asset removal comparisons and 5 scope checks passed.");
for (const fault of ["swapped-ticket", "foreign-prefix", "foreign-tenant"]) {
  const actual = await run(fault, "rust");
  assert.equal(actual.results[0].ok, false);
  assert.deepEqual(actual.calls, []);
}
for (const fault of [
  "recover-present",
  "recover-missing",
  "close-completed",
  "close-empty",
]) {
  const actual = await run(fault, "rust");
  assert.equal(actual.results[0].ok, true, fault);
  assert.equal(
    actual.calls.some(([op]) => op === "DELETE"),
    false,
  );
}
console.log(
  cases.length +
    " S3 removal traces matched both SDKs. Seven additional Rust scope and recovery cases passed.",
);

// Use the real offline SDK signer, followed only by loopback HEAD requests.
// A matching checksum on another version cannot establish the saved receipt.
const commands = [
  "issued",
  "missing",
  "otherVersion",
  "wrongPrefix",
  "wrongTenant",
  "foreignFile",
  "algorithm",
  "wrongBucket",
  "public",
  "expired",
  "tooLong",
  "oneMillisecond",
  "extraVersion",
  "uppercase",
  "control",
  "empty",
  "journal",
];
for (const name of commands) {
  const f = wire(name === "missing" ? "recover-missing" : "recover-present");
  await new Promise((resolve, reject) =>
    f.server.once("error", reject).listen(0, "127.0.0.1", resolve),
  );
  try {
    const input = fixture("recover-present");
    const request = {
      object: structuredClone(object),
      expiresAt,
      checksumAlgorithm: "sha256",
      idempotencyKey: input.journal.id,
    };
    switch (name) {
      case "otherVersion":
      case "wrongPrefix":
      case "wrongTenant":
        input[name] = true;
        break;
      case "foreignFile":
        request.object.key += "-other";
        break;
      case "algorithm":
        request.checksumAlgorithm = "md5";
        break;
      case "wrongBucket":
        request.object.bucket = "other";
        break;
      case "public":
        request.object.scope = "public";
        break;
      case "expired":
        request.expiresAt = new Date(1699999900000).toISOString();
        break;
      case "tooLong":
        request.expiresAt = new Date(1699999900000 + 900001).toISOString();
        break;
      case "oneMillisecond":
        request.expiresAt = new Date(1699999900001).toISOString();
        break;
      case "extraVersion":
        request.object.versionId = "forged";
        break;
      case "uppercase":
        request.object.checksum = "A".repeat(64);
        break;
      case "control":
        request.object.contentType = "text/plain\n";
        break;
      case "empty":
        request.object.byteLength = 0;
        break;
      case "journal":
        request.idempotencyKey += "0";
        break;
    }
    const result = await rust(f.server.address().port, {
      ...input,
      mode: "command",
      request,
    });
    assert.deepEqual(f.violations, [], name);
    assert.equal(result.ok, name === "issued", name);
    assert.deepEqual(result.receipt, name === "issued" ? receipt : null, name);
    const reads =
      name === "missing"
        ? 1
        : ["issued", "otherVersion"].includes(name)
          ? 2
          : 0;
    assert.deepEqual(
      f.calls,
      Array.from({ length: reads }, () => ["HEAD", null]),
      name,
    );
  } finally {
    await new Promise((resolve) => f.server.close(resolve));
  }
}
console.log(
  commands.length + " local capability and completion checks passed.",
);
