// Generate observations with the package normalizers, including temporary
// links. A preview may return only durable, validated fields and source keys.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { importedSourceKey, validateImportedSourcePost } from "@ubeeq/core";
import {
  normalizeDeviantArtHistoricalPost,
  normalizeDiscordHistoricalMessage,
  normalizeTumblrHistoricalPost,
} from "@ubeeq/integrations";
const time = "2026-01-17T12:03:00.000Z";
const media =
  "https://cdn.discordapp.com/attachments/example/photo.jpg?ex=never-expose&hm=temporary";
const discord = normalizeDiscordHistoricalMessage(
  {
    id: "1812345678901234567",
    type: 0,
    author: { id: "100", username: "Reader" },
    content: "Photo 🌒",
    guild_id: "123",
    channel_id: "456",
    timestamp: time,
    embeds: [],
    attachments: [
      {
        id: "1",
        url: media,
        filename: "image.jpg",
        content_type: "image/jpeg",
        size: 456,
      },
    ],
    access_token: "never-expose",
  },
  "123",
  "456",
);
const tumblr = normalizeTumblrHistoricalPost(
  {
    id_string: "9999999999999999999",
    timestamp: Date.parse(time) / 1000,
    post_url: "https://example.tumblr.com/post/9999999999999999999",
    content: [
      {
        type: "text",
        text: "Shared 🌙",
        formatting: [{ type: "bold", start: 0, end: 6 }],
      },
      { type: "image", media: [{ url: "https://example.test/photo.png" }] },
    ],
    layout: [{ type: "rows", display: [{ blocks: [0, 1] }] }],
    tags: ["new"],
  },
  { id: "writer", name: "Writer" },
);
const art = normalizeDeviantArtHistoricalPost(
  {
    statusid: "123",
    author: { userid: "artist", username: "Writer" },
    ts: Date.parse(time) / 1000,
    url: "https://www.deviantart.com/artist/status-update/123",
    body: "<p>Hello <strong>reader</strong>!</p>",
  },
  "status",
);
assert.ok(discord.retrieval.some((x) => x.url.includes("never-expose")));
const origins = {
  discord: "https://discord.com",
  tumblr: "https://api.tumblr.com",
  deviantart: "https://www.deviantart.com",
};
const cases = [];
for (const [provider, normalized] of [
  ["discord", discord],
  ["tumblr", tumblr],
  ["deviantart", art],
]) {
  const containers =
    provider === "discord"
      ? [
          { kind: "guild", id: "123" },
          { kind: "channel", id: "456" },
        ]
      : [{ kind: "blog", id: provider }];
  const author = normalized.attribution.authorId;
  const source = {
    id: "source",
    provider,
    connectionId: "connection",
    containers,
    authors: [{ id: author, label: "Writer" }],
    revision: "current",
    label: "Archive",
  };
  const scope = {
    from: "2026-01-01T00:00:00Z",
    to: "2026-02-01T00:00:00Z",
    sourceIds: ["source"],
    authorIds: [author],
    includeAttachments: true,
    includeMetadataOnly: false,
    includeAttributedMaterial: false,
    limits: { candidates: 20, pages: 2, elapsedMilliseconds: 10000 },
  };
  const add = (edit, pass) => {
    const post = JSON.parse(JSON.stringify(normalized));
    edit(post);
    const identity = {
      tenantId: "tenant",
      ownerId: "creator",
      provider,
      providerOrigin: origins[provider],
      containers,
      remoteId: post.remoteId,
    };
    const { retrieval: _, visibility, ...safe } = post;
    const original = () => {
      validateImportedSourcePost({
        identity,
        connectionId: "connection",
        sourceUrl: safe.sourceUrl,
        attribution: post.attribution,
        postedAt: post.postedAt,
        remoteEditedAt: post.remoteEditedAt,
        firstImportedAt: time,
        lastObservedAt: time,
        snapshot: post.snapshot,
        contentHash: "fixture",
        restrictions: { visibility, scopeIds: ["source"], reasons: [] },
        completeness: post.completeness,
        reasons: post.reasons,
        provenance: {
          jobId: "fixture",
          adapterVersion: "1",
          normalizerVersion: "2",
          mapping: "announcement_import",
        },
      });
      return {
        key: importedSourceKey(identity),
        remote: { ...safe, visibility },
        reason: null,
      };
    };
    if (!pass)
      assert.throws(original, undefined, provider + " " + cases.length);
    cases.push({
      input: { post, source, scope },
      expected: pass ? original() : null,
    });
  };
  add(() => {}, true);
  add((p) => {
    p.snapshot.blocks = [
      {
        kind: "text",
        text: "A😀",
        formatting: [
          {
            type: "link",
            url: "https://example.test/page?post=public",
            start: 1,
            end: 2,
          },
        ],
      },
    ];
    p.snapshot.layout = [];
  }, true);
  add((p) => {
    p.snapshot.sourceData.json = JSON.stringify({
      hello: true,
      values: [1, "safe", null],
    });
  }, true);
  add((p) => {
    p.snapshot.blocks = [
      {
        kind: "text",
        text: "🌙",
        formatting: [{ type: "bold", start: 0, end: 2 }],
      },
    ];
  }, false);
  add((p) => {
    p.postedAt = "invalid";
  }, false);
  add((p) => {
    p.snapshot.tags = ["x".repeat(201)];
  }, false);
  add((p) => {
    p.snapshot.blocks = [{ kind: "attachment", attachmentId: "missing" }];
  }, false);
  add((p) => {
    p.snapshot.layout = [{ kind: "rows", blockIndexes: [500] }];
  }, false);
  add((p) => {
    p.snapshot.blocks[0].unexpected = true;
  }, false);
  add((p) => {
    p.snapshot.links = ["javascript:alert(1)"];
  }, false);
  add((p) => {
    p.snapshot.links = ["https://example.test/?authorization=never-expose"];
  }, false);
  add((p) => {
    p.snapshot.sourceData.json = JSON.stringify({ secret: "never-expose" });
  }, false);
  add((p) => {
    p.snapshot.sourceData.json = JSON.stringify({ media: { url: media } });
  }, false);
  add((p) => {
    p.attribution.authorId = " ";
  }, false);
  add((p) => {
    p.reasons = ["s".repeat(1001)];
  }, false);
  add((p) => {
    p.snapshot.attachments = [
      {
        kind: "source_attachment",
        mediaType: "image",
        position: 0,
        archive: "not_requested",
        sourceUrl: media,
        id: "1",
      },
    ];
  }, false);
}
const run = spawnSync(
  "cargo",
  [
    "run",
    "--locked",
    "--offline",
    "--quiet",
    "--manifest-path",
    "rust/packages/announcement-imports/Cargo.toml",
    "--example",
    "pages",
  ],
  {
    cwd: fileURLToPath(new URL("../", import.meta.url)),
    input: JSON.stringify(cases.map((c) => c.input)),
    encoding: "utf8",
  },
);
if (run.error) throw run.error;
assert.equal(run.status, 0, run.stderr);
assert.doesNotMatch(run.stdout, /never-expose|retrieval/);
const actual = JSON.parse(run.stdout);
assert.equal(actual.length, cases.length);
for (const [i, row] of cases.entries())
  assert.deepEqual(
    actual[i],
    row.expected,
    row.input.source.provider + " " + i,
  );
console.log(
  "Verified",
  cases.length,
  "normalized historical post and source identity cases.",
);
