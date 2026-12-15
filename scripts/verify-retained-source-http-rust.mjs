// The Node host uses signed sessions, SQLite and a private temporary directory.
// Exercise the portable Rust handler with the same bytes, paths and metadata.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { retainedSourceHttpFixture } from "../packages/runtime/test/retained-source-http-fixture.mjs";

const bytes = Buffer.from("Some private bytes.\n"),
  digest = createHash("sha256").update(bytes).digest("hex");
const input = {
  creatorId: "creator",
  originalFilename: "Original.txt",
  mimeType: "text/plain",
  sizeBytes: bytes.length,
  checksumSha256: digest,
};
const path = "/studio/files",
  upload = path + "/uploads",
  base = path + "/{id}/";
function post(path, body, flags = {}) {
  const data =
    body === undefined
      ? Buffer.alloc(0)
      : Buffer.isBuffer(body)
        ? body
        : Buffer.from(JSON.stringify(body));
  return {
    method: "POST",
    path,
    segments: data.length
      ? [Array.from(data.subarray(0, 3)), Array.from(data.subarray(3))]
      : [],
    ...flags,
  };
}
const begin = post(upload, input),
  resume = post(base + "upload-url", input),
  cancel = post(base + "cancel", { expectedRevision: 1 }),
  complete = post(base + "complete"),
  download = { path: base + "download" };
const send = {
  method: "PUT",
  path: base + "local-upload",
  contentType: "application/octet-stream",
  contentLength: String(bytes.length),
  segments: [[...bytes.subarray(0, 2)], [], [...bytes.subarray(2)]],
};
const alias = (x) => ({ ...x, path: "/api" + x.path });
const compare = [
  [
    { path },
    { path, query: "creator" },
    { path, query: "missing" },
    { ...begin, anonymous: true },
    { ...begin, authDenial: true },
    { path: path + "/missing/download" },
    post(path + "/%FF/complete"),
    post(path + "/%2F/cancel"),
    post(path + "/_bad/complete"),
    post(path + "/" + "a".repeat(201) + "/complete"),
    post(upload, Buffer.from("{")),
    post(upload, Buffer.from("[]")),
    post(upload, Buffer.from("null")),
    post(upload, { note: "x".repeat(34000) }),
    ...[
      { creatorId: "missing" },
      { creatorId: "" },
      { fileId: "forced" },
      { actorId: "spoof" },
      { storageKey: "forbidden" },
      { creatorId: 5 },
      { checksumSha256: undefined },
      { checksumSha256: "X".repeat(64) },
      { sizeBytes: 0 },
      { sizeBytes: 5.5 },
      { sizeBytes: "20" },
      { sizeBytes: 16777217 },
      { originalFilename: " " },
      { originalFilename: "bad\nfile" },
      { originalFilename: "a".repeat(256) },
      { mimeType: "bad" },
      { mimeType: "type/invalid; charset=x" },
      { publishingWorkId: "missing" },
    ].map((extra) => post(upload, { ...input, ...extra })),
  ],
  [
    begin,
    { path, query: "creator" },
    download,
    post(base + "upload-url", { ...input, sizeBytes: 8 }),
    post(base + "upload-url", { ...input, actorId: "owner" }),
    resume,
    { ...send, contentType: "application/json" },
    { ...send, contentLength: "1", segments: [[9]] },
    send,
    complete,
    complete,
    { path, restart: true },
    download,
    resume,
    post(base + "cancel", { expectedRevision: 2 }),
  ],
  [
    begin,
    post(base + "cancel", {}),
    post(base + "cancel", { expectedRevision: 7 }),
    post(base + "cancel", Buffer.from('{"expectedRevision":1e0}')),
    cancel,
    send,
    { path },
    download,
  ],
  [begin, send, cancel, download],
  [
    post(
      upload,
      Buffer.from(
        JSON.stringify(input).replace(
          '"sizeBytes":' + bytes.length,
          '"sizeBytes":' + bytes.length + ".0",
        ),
      ),
    ),
    send,
    complete,
    { ...download, path: download.path + "/" },
  ].map(alias),
  [
    post(upload, { ...input, originalFilename: "  hand ✨! #1.txt  " }),
    send,
    complete,
    download,
  ],
];
const scenario = (flags) => [begin, send, { ...complete, ...flags }];
const faults = {
  miss: [
    { ...begin, path: "/studio/files/uploads/" },
    { ...send, method: "POST" },
    { ...download, method: "DELETE" },
    { path: "/api/api/studio/files" },
    { path: path + "/else" },
  ],
  guests: [
    { ...begin, expired: true },
    { ...send, anonymous: true },
    { ...begin, buyer: true },
  ],
  denied: [
    "foreign",
    "wrongCell",
    "wrongActor",
    "viewer",
    "offline",
    "hold",
    "race",
    "rewrite",
    "denyQuota",
  ].map((k) => [{ ...begin, [k]: true }]),
  repeated: [{ path, duplicate: true }],
  bound: [
    post(upload, { ...input, publishingWorkId: "work" }, { knownWork: true }),
    send,
    complete,
  ],
  interrupted: scenario({ lostFinish: true }),
  race: scenario({ conflicts: 4 }),
  exhausted: scenario({ conflicts: 5 }),
  quota: [{ ...begin, denyQuota: true }],
  planQuota: [{ ...begin, denyQuota: true, reason: "plan_limit" }],
  planAdmission: [{ ...begin, denyAdmission: true }],
  planCompletion: [...scenario({ conflicts: 1, denyCompletion: true }), complete],
  badUrl: [{ ...begin, url: " https://objects.invalid/session", remote: true }],
  guarded: [
    begin,
    ...[
      "wrongActor",
      "otherCreator",
      "otherTenant",
      "viewer",
      "stale",
      "hold",
      "dupFile",
    ].map((flag) => ({ ...send, [flag]: true })),
    { ...send, maxProxy: 1 },
    { ...send, elapsed: 930000 },
  ],
  chunks: [
    begin,
    { ...send, segments: [[65]] },
    { ...send, segments: [[...bytes, 65]] },
    { ...send, segments: [[...bytes], [65]] },
    { ...send, segments: [Array(bytes.length).fill(65)] },
    { ...send, undrained: true },
    send,
    complete,
  ],
  limits: [
    { ...begin, maxJson: 2 },
    { ...begin, maxProxy: 0 },
  ],
  receipts: [
    begin,
    send,
    complete,
    ...["otherTenant", "otherCreator", "wrongActor", "hold", "stale"].map(
      (k) => ({ ...download, [k]: true }),
    ),
    { ...download, wrongVersion: true },
    { ...download, corrupt: true },
    download,
  ],
  links: [
    begin,
    send,
    complete,
    ...[
      "http://objects.invalid/link",
      "https://user@objects.invalid/link",
      "https://objects.invalid/link#fragment",
      "https://objects.invalid/link",
    ].map((link) => ({ ...download, link })),
    {
      ...download,
      link: "https://objects.invalid/link",
      expires: "2027-01-15T08:01:01.000Z",
    },
  ],
  direct: [{ ...begin, url: "https://objects.invalid/session", remote: true }],
  multipart: [
    {
      ...begin,
      url: "https://objects.invalid/session",
      multipart: true,
      remote: true,
    },
  ],
  insecure: [{ ...begin, url: "http://objects.invalid/session", remote: true }],
  revoked: [{ ...begin, revokeAtIssue: true }],
};
const negative = Object.entries(faults).flatMap(([name, rows]) =>
  name === "denied" ? rows.map((r, i) => [name + i, r]) : [[name, rows]],
);
const results = JSON.parse(
  execFileSync(
    "cargo",
    [
      "run",
      "--locked",
      "--offline",
      "--quiet",
      "--manifest-path",
      "rust/packages/source-http/Cargo.toml",
      "--example",
      "source-http",
    ],
    {
      input: JSON.stringify([...compare, ...negative.map(([, rows]) => rows)]),
      encoding: "utf8",
      maxBuffer: 8 * 1024 * 1024,
    },
  ),
);
assert.equal(results.length, compare.length + negative.length);
function canonical(body, id, actor) {
  if (body === undefined) return null;
  const encoded = JSON.stringify(body, (key, value) => {
    if (
      [
        "createdAt",
        "updatedAt",
        "expiresAt",
        "cancelledAt",
        "requestedAt",
      ].includes(key)
    ) {
      assert.equal(new Date(value).toISOString(), value);
      return "{time}";
    }
    if (key === "requestedByUserId") {
      assert.equal(value, actor);
      return "{actor}";
    }
    if (key === "fileId") assert.equal(value, id);
    return typeof value === "string" && id
      ? value.replaceAll(id, "{id}")
      : value;
  });
  return JSON.parse(encoded);
}
let pairs = 0;
for (const [i, rows] of compare.entries()) {
  const cleanup = [];
  const fixture = await retainedSourceHttpFixture({
    after: (fn) => cleanup.push(fn),
  });
  let id, rustId;
  try {
    assert.equal(results[i].length, rows.length);
    for (const [j, step] of rows.entries()) {
      const label = "case " + i + " request " + j + " " + step.path;
      if (step.restart) await fixture.restart();
      const route =
        step.path.replace("{id}", id) +
        (step.query ? "?creatorId=" + encodeURIComponent(step.query) : "");
      const response = await fixture.request(route, {
        method: step.method,
        token: step.anonymous
          ? null
          : step.authDenial
            ? fixture.buyerToken
            : undefined,
        body: step.segments?.length
          ? Buffer.from(step.segments.flat())
          : undefined,
        headers: step.contentType
          ? { "Content-Type": step.contentType }
          : step.method === "POST"
            ? { "Content-Type": "application/json" }
            : {},
      });
      const row = results[i][j];
      if (response.status === 201) {
        id ??= response.body.file.fileId;
        rustId ??= row.body.file?.fileId;
        for (const key of [id, rustId])
          assert.match(
            key,
            /^[a-f0-9]{8}-[a-f0-9]{4}-4[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}$/,
          );
      }
      assert.deepEqual(
        [row.status, canonical(row.body, rustId, "owner")],
        [
          response.status,
          canonical(response.body, id, fixture.account.subjectId),
        ],
        label,
      );
      for (const h of [
        "content-type",
        "cache-control",
        "x-content-type-options",
        "content-disposition",
      ]) {
        assert.equal(
          row.headers[h] ?? null,
          response.headers.get(h),
          label + " " + h,
        );
      }
      if (row.bytes) {
        assert.equal(
          row.headers["content-length"],
          response.headers.get("content-length"),
        );
        assert.deepEqual(Buffer.from(row.bytes), response.bytes);
      }
      if (step.anonymous || step.authDenial) assert.equal(row.reads, 0);
      pairs++;
    }
  } finally {
    for (const fn of cleanup.reverse()) await fn();
  }
}
console.log(pairs + " real Node / Rust HTTP responses matched.");
const extra = Object.fromEntries(
  negative.map(([name, rows], i) => {
    const actual = results[compare.length + i];
    assert.equal(actual.length, rows.length);
    return [name, actual];
  }),
);

function statuses(name, ...expected) {
  const actual = extra[name];
  assert.deepEqual(
    actual.map((row) => row.status),
    expected,
    name,
  );
  for (const r of actual.filter((r) => r.status)) {
    assert.equal(r.headers["cache-control"], "private, no-store");
    assert.equal(r.headers["x-content-type-options"], "nosniff");
    if (r.status >= 400)
      assert.deepEqual(Object.keys(r.body).sort(), ["code", "message"]);
  }
}
for (const r of extra.miss) {
  assert.deepEqual([r.status, r.auth, r.reads, r.probes], [undefined, 0, 0, 0]);
}
statuses("guests", 401, 401, 403);
for (const r of extra.guests)
  assert.deepEqual([r.reads, r.probes, r.issues], [0, 0, 0]);
for (const [i, status] of [
  403, 403, 403, 403, 503, 423, 409, 503, 403,
].entries()) {
  const name = "denied" + i;
  statuses(name, status);
  const r = extra[name][0];
  assert.deepEqual([r.issues, r.writes, r.audit], [0, 0, i === 8 ? 1 : 0]);
}
statuses("repeated", 503);
statuses("quota", 403);
assert.equal(extra.quota[0].body.code, "upload_quota_denied");
statuses("planQuota", 403);
statuses("planAdmission", 403);
statuses("planCompletion", 201, 204, 403, 200);
// A denied retry leaves the receipt untouched. The next attempt can
// recover those bytes without calling finish_provider or uploading again.
assert.deepEqual(
  extra.planCompletion.slice(2).map((r) => [r.writes, r.finishes, r.settlements, r.audit]),
  [[1, 0, 0, 1], [1, 0, 1, 2]],
);
assert.equal(extra.planCompletion[3].body.uploadState, "ready");
for (const [name, message] of [
  ["planQuota", "The original exceeds the current storage allowance or is unavailable."],
  ["planAdmission", "This original upload is currently unavailable."],
  ["planCompletion", "This original completion is currently unavailable."],
]) {
  assert.deepEqual(extra[name].find((r) => r.status === 403).body, { code: "plan_limit", message });
}
statuses("badUrl", 503);
for (const name of ["bound", "interrupted", "race"]) {
  statuses(name, 201, 204, 200);
  const final = extra[name][2];
  assert.equal(final.body.uploadState, "ready");
  assert.deepEqual(
    [final.issues, final.writes, final.settlements, final.audit],
    [1, 1, 1, 2],
  );
}
assert.equal(extra.bound[2].body.metadata.publishingWorkId, "work");
assert.equal(extra.interrupted[2].finishes, 1);
assert.deepEqual(
  [extra.race[2].auth, extra.race[2].reads, extra.race[2].probes],
  [1, 1, 5],
);
statuses("exhausted", 201, 204, 409);
const race = extra.exhausted[2];
assert.deepEqual(
  [race.probes, race.settlements, race.finishes, race.audit],
  [5, 0, 0, 1],
);
statuses("guarded", 201, 403, 403, 403, 403, 409, 423, 503, 413, 409);
for (const r of extra.guarded.slice(1)) {
  assert.deepEqual([r.reads, r.writes], [0, 0]);
}
statuses("chunks", 201, 409, 409, 409, 409, 503, 204, 200);
for (const r of extra.chunks.slice(1, 6)) assert.equal(r.writes, 0);
assert.equal(extra.chunks.at(-1).writes, 1);
statuses("limits", 413, 503);
statuses("receipts", 201, 204, 200, 403, 403, 403, 423, 409, 409, 200, 200);
for (const r of extra.receipts.slice(3, 8)) assert.equal(r.grants, 0);
assert.equal(extra.receipts[8].body.code, "original_unavailable");
assert.equal(extra.receipts[9].streamError, true);
assert.deepEqual(Buffer.from(extra.receipts[10].bytes), bytes);
statuses("links", 201, 204, 200, 503, 503, 503, 200, 503);
assert.deepEqual(extra.links[6].body, {
  url: "https://objects.invalid/link",
  filename: "Original.txt",
  expiresAt: "2027-01-15T08:01:00.000Z",
});
statuses("direct", 201);
const offer = extra.direct[0].body;
assert.equal(offer.uploadUrl, "https://objects.invalid/session");
assert.equal(offer.requiresAuth, false);
assert.deepEqual(offer.requiredHeaders, { "x-test": "bound" });
assert.equal(offer.uploadPath, undefined);
statuses("multipart", 503);
assert.equal(extra.multipart[0].body.code, "upload_multipart_required");
statuses("insecure", 503);
statuses("revoked", 403);
for (const name of ["revoked", "insecure", "multipart", "badUrl"]) {
  const r = extra[name][0];
  assert.equal(r.writes, 0);
  assert.doesNotMatch(
    JSON.stringify(r.body),
    /objects\.invalid|x-test|uploadId/,
  );
}
console.log(
  negative.length +
    " additional Rust authorization, streaming, delivery and recovery scenarios passed.",
);
