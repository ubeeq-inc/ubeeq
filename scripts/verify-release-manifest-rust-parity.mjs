// Synthetic fixtures compare both directions across the storage boundary.
// The originals remain independent of the Rust implementation.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import {
  prepareCollectionReleaseManifest as prepare,
  readCollectionReleaseManifest as read,
  publicationIdentityHash as hash,
} from "@ubeeq/persistence";

const owner = {
  tenantId: "tenant",
  creatorId: "creator",
  collectionId: "collection",
  releaseId: "release",
};
const request = (n) => ({
  ...owner,
  generation: 7,
  requirements: Array.from({ length: n }, (_, i) => ({
    resultId: "result-" + i,
    workId: "work-" + i,
    publicationId: "copy-" + i,
    contentRevision: "v2",
    collectionRevision: "v4",
    placementId: "position",
    audience: "members",
    kind: [
      "website",
      "native",
      "adapter",
      "external_gallery",
      "collection_forum",
    ][i % 5],
    required: i % 2 === 0,
    deploymentRevision: "deployment-3",
    target: {
      provider: "platform",
      accountId: "account",
      connectionId: "connection",
      targetId: "home",
      postType: "page",
    },
    extra: { 10: 1e-7, 2: 1e20, description: "Fête 🥁", escaped: "a\nb" },
  })),
});
const rows = [];
function scenario(name, body, update = () => {}) {
  const input = structuredClone(body);
  update(input);
  try {
    const value = input.chunks
      ? read(input, input.reference, input.chunks)
      : prepare(input);
    rows.push({ name, input, value });
  } catch (error) {
    assert.ok(
      ["INVALID_INPUT", "GENERATION_CONFLICT"].includes(error.code),
      name,
    );
    rows.push({
      name,
      input,
      value: { code: error.code, message: error.message },
    });
  }
}
for (const n of [0, 1, 2, 10, 11, 99, 100, 101, 256]) {
  for (const maximumChunkResults of [1, 10, 100]) {
    const v = { ...request(n), maximumChunkResults };
    scenario("count " + n + " / " + maximumChunkResults, v);
    const prepared = prepare(v);
    scenario(
      "reordered " + n + " / " + maximumChunkResults,
      { ...owner, ...prepared },
      (s) => s.chunks.reverse(),
    );
  }
}
for (const size of [1024, 1200, 2000, 4000, 245760]) {
  const v = { ...request(23), maximumChunkBytes: size };
  scenario("size " + size, v);
}
for (const width of [1, 2, 3, 4]) {
  const v = request(2);
  v.requirements[0].padding = ["", "t", "ç", "文", "😸"][width].repeat(1225);
  const len = Buffer.byteLength(JSON.stringify(prepare(v).chunks[0]));
  for (const diff of [-1, 0, 1])
    scenario("boundary " + width + " " + diff, {
      ...v,
      maximumChunkBytes: len + diff,
    });
}
for (const part of ["generation", "maximumChunkResults", "maximumChunkBytes"]) {
  for (const bad of [0, -1, 2.5, Number.MAX_SAFE_INTEGER + 1, "10", true]) {
    scenario(part + " invalid " + bad, request(1), (v) => (v[part] = bad));
  }
}
scenario(
  "oversized",
  request(1),
  (v) => (v.requirements[0].padding = "x".repeat(245760)),
);
scenario(
  "duplicated result",
  request(2),
  (v) => (v.requirements[1].resultId = v.requirements[0].resultId),
);
scenario(
  "duplicated copy",
  request(2),
  (v) => (v.requirements[1] = { ...v.requirements[0], resultId: "unique" }),
);
for (const field of [
  "kind",
  "required",
  "resultId",
  "contentRevision",
  "collectionRevision",
  "placementId",
  "workId",
  "audience",
  "deploymentRevision",
  "publicationId",
]) {
  scenario(
    "missing " + field,
    request(1),
    (v) => delete v.requirements[0][field],
  );
}
for (const key of [
  "targetId",
  "provider",
  "accountId",
  "connectionId",
  "postType",
]) {
  scenario(
    "target " + key,
    request(1),
    (v) => (v.requirements[0].target[key] = "x\u0000y"),
  );
}
const journal = {
  ...owner,
  ...prepare({ ...request(5), maximumChunkResults: 1 }),
};
for (const key of Object.keys(owner)) {
  scenario("scope " + key, journal, (v) => (v[key] = "foreign"));
  scenario("invalid " + key, request(0), (v) => (v[key] = " \n"));
}
for (const key of ["index", "generation", "schemaVersion", "checksumSha256"]) {
  scenario("changed " + key, journal, (v) => (v.chunks[0][key] = 23));
}
for (const key of [
  "generation",
  "chunkCount",
  "resultCount",
  "checksumSha256",
]) {
  scenario("missing " + key, journal, (v) => delete v.reference[key]);
}
scenario(
  "tampered",
  journal,
  (v) => (v.chunks[2].requirements[0].required = false),
);
scenario("missing", journal, (v) => v.chunks.splice(2, 1));
scenario("repeated", journal, (v) => (v.chunks[0] = v.chunks[1]));
scenario("duplicate across chunks", journal, (v) => {
  const piece = v.chunks[1];
  piece.requirements[0] = v.chunks[0].requirements[0];
  delete piece.checksumSha256;
  piece.checksumSha256 = hash(piece);
  v.reference.checksumSha256 = hash(v.chunks.map((c) => c.checksumSha256));
});
const results = JSON.parse(
  execFileSync(
    "cargo",
    [
      "run",
      "--locked",
      "--offline",
      "--quiet",
      "--manifest-path",
      "rust/packages/collection-release/Cargo.toml",
      "--example",
      "manifest",
    ],
    {
      input: JSON.stringify(rows.map((x) => x.input)),
      maxBuffer: 32000000,
    },
  ),
);
assert.equal(results.length, rows.length);
for (const [i, test] of rows.entries()) {
  assert.deepEqual(results[i], test.value, test.name);
  if (test.value.chunks)
    assert.deepEqual(
      read(test.input, results[i].reference, results[i].chunks),
      test.input.requirements,
      test.name,
    );
}
console.log(
  "Compared " +
    rows.length +
    " release manifest preparations, reads and validation failures.",
);
