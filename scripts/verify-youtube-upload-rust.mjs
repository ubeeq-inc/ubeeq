// Compare both public clients using only synthetic, in-memory transcripts.
// Keep authorization headers, upload capabilities and video bytes out of traces.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import {
  YouTubeUploadClient,
  transferYouTubeUpload,
} from "../packages/integrations/dist/index.js";

const session =
  "https://www.googleapis.com/upload/youtube/v3/videos?upload_id=fixture";
const token = "synthetic",
  unit = 256 * 1024;
const metadata = {
  title: "Example 🌊",
  description: "One\nTwo",
  tags: ["one", "two words"],
  categoryId: "22",
  privacy: "private",
  madeForKids: false,
  notifySubscribers: false,
};
const probe = { status: 308 },
  accepted = (end) => ({ status: 308, headers: { range: "bytes=0-" + end } });
const complete = { status: 201, body: { id: "vid_A-1" } };
const started = { status: 200, headers: { location: session } };
const cases = [];
const add = (action, events, options = {}) =>
  cases.push({ action, size: 3 * unit, events, ...options });
const begin = (event, patch = {}, options = {}) =>
  add("start", [event], {
    mime: "video/mp4",
    metadata: { ...metadata, ...patch },
    ...options,
  });
for (const privacy of ["private", "unlisted", "public"]) {
  for (const notifySubscribers of [true, false]) {
    for (const containsSyntheticMedia of [undefined, false, true]) {
      begin(started, {
        privacy,
        notifySubscribers,
        madeForKids: !notifySubscribers,
        ...(containsSyntheticMedia === undefined
          ? {}
          : { containsSyntheticMedia }),
      });
    }
  }
}
for (const invalid of [
  { title: " " },
  { categoryId: "x" },
  { description: "x".repeat(5001) },
  { tags: [""] },
  { tags: ["x".repeat(499), "y"] },
  { madeForKids: null },
  { containsSyntheticMedia: "false" },
  { notifySubscribers: null },
  { privacy: "hidden" },
])
  begin(started, invalid);
begin(started, { title: "🌊".repeat(50), description: "x".repeat(5000) });
begin(started, { title: "🌊".repeat(51) });
begin(started, {}, { mime: "text/plain" });
begin(started, {}, { size: 0 });
for (const location of [
  "https://unrelated.invalid/private",
  session.replace("https:", "http:"),
  session.replace("videos", "other"),
  session + "#token",
  session.replace("www.", "user@www."),
  session.replace("fixture", ""),
]) {
  begin({ status: 200, headers: { location } });
}
for (const event of [
  null,
  { status: 200 },
  ...[401, 403, 404, 410, 429, 500, 503].map((status) => ({
    status,
    headers: { "retry-after": "70" },
  })),
]) {
  begin(event);
  add("query", [event]);
}
for (const range of [
  "bytes=1-50",
  "bytes=0-9007199254740991",
  "bytes=0-786432",
  "bytes=0-2,4",
  "bad",
])
  add("query", [{ status: 308, headers: { range } }]);
for (const body of [
  "{",
  [],
  {},
  { id: "" },
  { id: "url?token=x" },
  { id: "a".repeat(129) },
  " ".repeat(unit + 1),
])
  add("query", [{ status: 200, body }]);
for (const events of [
  [complete],
  [probe, complete],
  [accepted(unit - 1), complete],
  [probe, accepted(unit - 1), complete],
  [probe, null],
  [probe, probe],
  [accepted(unit - 1), accepted(3)],
  [accepted(3 * unit - 1)],
  [probe, { status: 429, headers: { "retry-after": "41" } }],
  [probe, { status: 503 }],
  [probe, accepted(unit - 1), accepted(2 * unit - 1), complete],
]) {
  add("transfer", events);
}
for (const options of [
  { maxChunks: 1 },
  { maxChunks: 0 },
  { maxChunks: 9 },
  { chunkBytes: 1 },
  { chunkBytes: 9 * 1024 * 1024 },
]) {
  add("transfer", [probe, accepted(unit - 1)], {
    chunkBytes: unit,
    ...options,
  });
}
add("transfer", [probe, accepted(unit), complete], { chunkBytes: unit });
add("transfer", [probe, accepted(unit - 1), accepted(2 * unit - 1), complete], {
  chunkBytes: unit,
  size: 2 * unit + 7,
});
add(
  "transfer",
  [probe, ...Array.from({ length: 8 }, (_, i) => accepted(unit * (i + 1) - 1))],
  { chunkBytes: unit, size: 10 * unit },
);
add(
  "watch",
  [
    {
      status: 200,
      body: {
        items: [
          { id: "other" },
          {
            id: "vid_A-1",
            snippet: { channelId: "owner" },
            status: {
              uploadStatus: "processed",
              privacyStatus: "private",
              selfDeclaredMadeForKids: false,
            },
          },
        ],
      },
    },
  ],
  { metadata },
);
add("watch", [{ status: 200, body: { items: [{ id: "other" }] } }], {
  metadata,
});
async function run(test) {
  const { events, size, action, metadata, chunkBytes, maxChunks } = test;
  const requests = [],
    checkpoints = [],
    reads = [];
  let index = 0,
    bad;
  const client = new YouTubeUploadClient(async (address, init) => {
    try {
      assert.equal(init.redirect, "error");
      const headers = new Headers(init.headers);
      assert.ok(headers.get("authorization") === "Bearer synthetic");
      headers.delete("authorization");
      const method = init.method ?? "GET";
      if (method === "PUT") assert.ok(address === session);
      requests.push({
        method,
        url: method === "PUT" ? "session" : address,
        headers: Object.fromEntries(headers),
        data:
          method === "POST" ? JSON.parse(init.body) : (init.body?.length ?? 0),
      });
      const event = events[index++];
      assert.notEqual(event, undefined, "unplanned request");
      if (event === null)
        return Promise.reject(new Error("simulated transport interruption"));
      const { body, status } = event;
      return new Response(
        body === undefined
          ? null
          : typeof body === "string"
            ? body
            : JSON.stringify(body),
        { headers: event.headers, status },
      );
    } catch (e) {
      bad = e;
      throw e;
    }
  });
  let outcome;
  try {
    let value;
    if (action === "start")
      value =
        (await client.initiate(token, size, test.mime, metadata)) === session;
    if (action === "query") value = await client.query(token, session, size);
    if (action === "watch") {
      const video = await client.video(token, "vid_A-1");
      assert.equal(video.snippet.channelId, "owner");
      assert.equal(video.status.privacyStatus, metadata.privacy);
      assert.equal(video.status.selfDeclaredMadeForKids, metadata.madeForKids);
      assert.equal(video.status.uploadStatus, "processed");
      value = "ready";
    }
    if (action === "transfer")
      value = await transferYouTubeUpload({
        client,
        token,
        session,
        chunkBytes,
        maxChunks,
        source: {
          size,
          read: async (offset, length) => {
            reads.push([offset, length]);
            return new Uint8Array(length);
          },
        },
        onProgress: async (progress) => {
          checkpoints.push(progress);
        },
      });
    outcome = { value };
  } catch (error) {
    if (error instanceof assert.AssertionError) throw error;
    outcome = {
      error: error.code ?? "INVALID_INPUT",
      retry: error.retryAfterSeconds ?? null,
    };
  }
  if (bad) throw bad;
  return { outcome, requests, checkpoints, reads };
}
const actual = execFileSync(
  "cargo",
  [
    "run",
    "--offline",
    "--locked",
    "--quiet",
    "--manifest-path",
    "rust/integrations/youtube/Cargo.toml",
    "--example",
    "compare",
  ],
  {
    cwd: fileURLToPath(new URL("../", import.meta.url)),
    input: JSON.stringify(cases),
    encoding: "utf8",
    maxBuffer: 1024 * 1024,
  },
)
  .trim()
  .split("\n")
  .map((line) => JSON.parse(line));
assert.equal(actual.length, cases.length);
for (const [i, test] of cases.entries()) {
  const expected = await run(test);
  assert.deepEqual(actual[i], expected, test.action + " contract " + (i + 1));
}
console.log(
  "Verified",
  cases.length,
  "local resumable YouTube request, response and checkpoint contracts.",
);
