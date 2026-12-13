// Compare locally signed GET capabilities without sending them to a provider.
import assert from "node:assert/strict";
import { mock } from "node:test";
import { execFileSync } from "node:child_process";
import { createHash, createHmac } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { S3Client } from "@aws-sdk/client-s3";
import { S3PresignedDelivery } from "../dist/index.js";

const now = Date.UTC(2024, 0, 1),
  endpoint = "http://127.0.0.1:8123";
const hash = (x) => createHash("sha256").update(x).digest("hex");
const key = "cells/cell/creators/creator/originals/asset";
const fixture = (suffix, ms, versionId) => ({
  now,
  object: { bucket: "untrusted", key: suffix, versionId },
  expiresAt: new Date(now + ms).toISOString(),
  disposition: "inline",
});
const cases = [
  ...[-1000, 0, 999, 1999, 2000, 59999, 60000, 604800000, 604801000].map((ms) =>
    fixture(key, ms, "owned+v/=1"),
  ),
  fixture(key, 60000),
  fixture(key + " space/δ", 60000, "v2"),
  ...[
    "cells/foreign/foo",
    "cells/cell-other/foo",
    "cells/cell/",
    "cells/cell/a/../b",
    "cells/cell/%2e%2e/b",
    "cells/cell/a//b",
    "cells/cell/a\\b",
  ].map((k) => ({ ...fixture(k, 60000, "v1"), denied: true })),
];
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
      "rust/adapters/aws-storage/Cargo.toml",
      "--bin",
      "sdk-wire-parity",
    ],
    { input: JSON.stringify({ endpoint, cases, operation: "delivery" }) },
  ),
);
assert.equal(rust.length, cases.length);
const client = new S3Client({
  region: "us-east-2",
  endpoint,
  forcePathStyle: true,
  credentials: { accessKeyId: "SYNTHETIC", secretAccessKey: "SYNTHETIC" },
});
const node = new S3PresignedDelivery(client, "objects", "cell");
const hmac = (key, text) => createHmac("sha256", key).update(text).digest();
function validate(result, c) {
  if (result.error) {
    assert.equal(result.error, "Object key is not scoped to cell cell");
    return result;
  }
  const url = new URL(result.url);
  assert.equal(url.origin, endpoint);
  assert.equal(decodeURIComponent(url.pathname), "/objects/" + c.object.key);
  assert.equal(result.expiresAt, c.expiresAt);
  const q = url.searchParams;
  assert.equal(q.get("versionId"), c.object.versionId ?? null);
  const ttl = Math.max(
    1,
    Math.min(604800, Math.floor((Date.parse(c.expiresAt) - c.now) / 1000)),
  );
  assert.deepEqual(q.getAll("X-Amz-Expires"), [String(ttl)]);
  assert.equal(q.get("X-Amz-SignedHeaders"), "host");
  assert.equal(q.get("X-Amz-Date"), "20240101T000000Z");
  assert.equal(q.get("X-Amz-Algorithm"), "AWS4-HMAC-SHA256");
  const scope = "20240101/us-east-2/s3/aws4_request";
  assert.equal(q.get("X-Amz-Credential"), "SYNTHETIC/" + scope);
  const signature = q.get("X-Amz-Signature");
  q.delete("X-Amz-Signature");
  // Authenticate each complete query before comparing SDK-specific hints.
  const query = [...q]
    .map(([k, v]) => encodeURIComponent(k) + "=" + encodeURIComponent(v))
    .sort()
    .join("&");
  const request = [
    "GET",
    url.pathname,
    query,
    "host:" + url.host + "\n",
    "host",
    "UNSIGNED-PAYLOAD",
  ].join("\n");
  const signingKey = scope.split("/").reduce(hmac, "AWS4SYNTHETIC");
  const signed = hmac(
    signingKey,
    ["AWS4-HMAC-SHA256", q.get("X-Amz-Date"), scope, hash(request)].join("\n"),
  );
  assert.equal(signature, signed.toString("hex"));
  for (const [k, v] of [
    ["X-Amz-Content-Sha256", "UNSIGNED-PAYLOAD"],
    ["x-amz-checksum-mode", "ENABLED"],
  ]) {
    if (q.has(k)) {
      assert.deepEqual(q.getAll(k), [v]);
      q.delete(k);
    }
  }
  return {
    path: url.pathname,
    params: [...q].sort(),
    expiresAt: result.expiresAt,
  };
}
const outputs = [];
mock.timers.enable({ apis: ["Date"], now });
try {
  for (const [i, c] of cases.entries()) {
    let expected;
    try {
      expected = await node.issue(c);
    } catch (e) {
      expected = { error: e.message };
    }
    assert.equal(Boolean(expected.error), Boolean(c.denied));
    const actual = validate(rust[i], c);
    assert.deepEqual(actual, validate(expected, c));
    outputs.push(actual);
  }
} finally {
  mock.timers.reset();
  client.destroy();
}
const receipt = {
  cases: cases.length,
  fixtureSha256: hash(JSON.stringify(cases)),
  resultSha256: hash(JSON.stringify(outputs)),
  sources: Object.fromEntries(
    [
      "adapters/aws/src/index.ts",
      "packages/storage/src/index.ts",
      "rust/packages/storage/src/lib.rs",
      "rust/adapters/aws-storage/src/delivery.rs",
      "rust/adapters/aws-storage/src/bin/sdk-wire-parity.rs",
      "rust/adapters/aws-storage/Cargo.lock",
      "adapters/aws/scripts/verify-s3-delivery-rust-parity.mjs",
      "package-lock.json",
    ].map((p) => [p, hash(readFileSync(p))]),
  ),
};
if (process.env.S3_DELIVERY_PARITY_RECEIPT)
  writeFileSync(
    process.env.S3_DELIVERY_PARITY_RECEIPT,
    JSON.stringify(receipt, null, 2) + "\n",
  );
console.log(cases.length + " S3 delivery comparisons passed");
