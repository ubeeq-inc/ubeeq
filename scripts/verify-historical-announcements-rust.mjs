// Synthetic normalized snapshots only. Compare acceptance and stable errors.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  validateHistoricalSnapshot,
  sanitizeHistoricalSourceData,
} from "../packages/core/dist/index.js";

const empty = { blocks: [], attachments: [], links: [], tags: [], layout: [] };
const attachment = {
  id: "photo",
  position: 0,
  kind: "source_attachment",
  mediaType: "image",
  archive: "archived",
  managedAssetId: "asset",
};
const block = { kind: "text", text: "A🎨BC" };
const formatting = { type: "bold", start: 1, end: 4 };
const pattern = {
  ...empty,
  attachments: [attachment],
  blocks: [block, { kind: "attachment", attachmentId: "photo" }],
  layout: [{ kind: "rows", blockIndexes: [0, 1] }],
  links: ["https://example.invalid/path?a=1#next"],
  tags: ["hello"],
};
const cases = [];
function add(name, input) {
  cases.push([name, JSON.stringify(input)]);
}
function vary(name, make, fields) {
  for (const [key, choices] of Object.entries(fields)) {
    choices.forEach((v, i) =>
      add(name + " " + key + " " + i, make({ [key]: v })),
    );
  }
}
add("empty", empty);
add("complete", pattern);
add("missing arrays", {});
add("extra field", { ...pattern, sourceUrl: "https://example.invalid/" });
for (const [field, value] of Object.entries(pattern)) {
  add("missing " + field, { ...pattern, [field]: undefined });
  add("too many " + field, { ...pattern, [field]: Array(101).fill(value[0]) });
}
for (const n of [99, 100, 101])
  add("tags " + n, { ...empty, tags: ["🌱".repeat(n)] });
vary(
  "attachment",
  (patch) => ({ ...pattern, attachments: [{ ...attachment, ...patch }] }),
  {
    id: ["", null, "\uFEFF", "x".repeat(1001)],
    position: [null, -1, 0, 1.5, 9007199254740991, 9007199254740992],
    kind: ["embed_preview", "raw"],
    mediaType: ["video", "audio", "file", "unknown", "other"],
    archive: [
      "excluded",
      "pending",
      "archived",
      "failed",
      "not_requested",
      "not_a_status",
    ],
    managedAssetId: [null, undefined, "", "asset"],
    bytes: ["1", 0, -1, 1.1, 1e18],
    extra: ["discard"],
    sourceUrl: [
      "https://example.invalid/a",
      "https://example.invalid/a?x=1",
      "https://example.invalid/a#fragment",
      "http://example.invalid/a",
      "https://user@example.invalid/a",
      "invalid",
    ],
  },
);
for (const n of [50, 51])
  add("attachments " + n, {
    ...empty,
    attachments: Array.from({ length: n }, (_, position) => ({
      ...attachment,
      id: String(position),
      position,
    })),
  });
for (const data of [
  { id: "other" },
  { position: 2 },
  { id: "other", position: 2 },
])
  add("duplicates", {
    ...pattern,
    attachments: [attachment, { ...attachment, ...data }],
  });
for (const archive of ["not_requested", "pending", "failed", "excluded"])
  add(archive, {
    ...pattern,
    attachments: [{ ...attachment, archive, managedAssetId: undefined }],
  });
vary(
  "block",
  (patch) => ({
    ...pattern,
    blocks: [{ ...block, ...patch }, pattern.blocks[1]],
  }),
  {
    kind: ["link", "embed", "attachment", "unsupported", "unknown"],
    syntax: ["discord_markdown", "other"],
    subtype: ["x".repeat(100), "x".repeat(101), 4],
    text: ["🌱".repeat(50000), "🌱".repeat(50001), false],
    indent: [0, 20, 21, -1, 1.5],
    attachmentId: ["photo", "unknown"],
    formatting: [
      {},
      Array(1000).fill(formatting),
      Array(1001).fill(formatting),
    ],
    shape: [true],
  },
);
add("fallback reason", {
  ...empty,
  blocks: [{ kind: "unsupported", reason: "unrecognized" }],
});
vary(
  "format",
  (patch) => ({
    ...empty,
    blocks: [{ ...block, formatting: [{ ...formatting, ...patch }] }],
  }),
  {
    type: ["", "italic", "hidden", 4],
    start: [0, 1.5, -1, 4],
    end: [0, 1, 4, 5, 2.5],
    color: ["#aB0123", "#123", "fff", "#fffxyz"],
    extra: [true],
  },
);
vary(
  "layout",
  (patch) => ({ ...pattern, layout: [{ ...pattern.layout[0], ...patch }] }),
  {
    kind: ["carousel", "columns"],
    blockIndexes: [[1, 1], [0, -1], [0, 2], [1.1], Array(101).fill(0)],
    extra: [1],
  },
);
const origin = "https://site.invalid/";
const urls = [
  origin,
  "http://site.invalid/",
  "mailto:a@example.invalid",
  "tel:+1-234",
  "tel:bad",
  "mailto:a@example.invalid?x=%0D",
  "https://site.invalid",
  "https://user@site.invalid/a",
  "javascript:void(0)",
  "//site.invalid/",
  "https://site.invalid/#%f0",
  "https://cdn.discordapp.com/a?ex=1",
  "https://example.invalid/#%74oken%3Done",
  "https://site.invalid/#{",
  ...[
    "locale",
    "id",
    "token",
    "amp;KEY",
    "session_id",
    "client-secret",
    "X-Amz-Date",
    "sig",
    "oauth_value",
    "%63ode",
    "x-goog-a",
    "api_key",
    "page",
  ].map((k) => origin + "?" + k + "=example"),
];
for (const leaf of [origin, origin + "?code=x"]) {
  let url = leaf;
  for (let i = 0; i < 6; i++) {
    url = origin + "?" + new URLSearchParams({ next: url });
    urls.push(url);
  }
}
for (const [i, url] of urls.entries()) {
  add("link " + i, { ...empty, links: [url] });
  add("block link " + i, { ...empty, blocks: [{ kind: "link", url }] });
  add("format link " + i, {
    ...empty,
    blocks: [{ ...block, formatting: [{ ...formatting, url }] }],
  });
}
const withData = (value) => ({
  ...empty,
  sourceData: { format: "tumblr", truncated: false, ...value },
});
vary("source", (patch) => withData({ json: "{}", ...patch }), {
  format: ["discord", "deviantart", "none"],
  truncated: [true, 1],
  json: [
    "{",
    "[1, 2]",
    "1.0",
    "1e-7",
    "null",
    '{"n":1,"n":2}',
    '{"b":2,"0":1}',
    "x".repeat(1048577),
  ],
  unknown: [false],
});
for (const [name, input] of Object.entries({
  unsafe: { nested: [{ access_token: "synthetic", id: 1 }] },
  key: { constructor: "omit" },
  text: "See https://site.invalid/path?secret=sample.",
  media: {
    attachments: [{ src: "https://site.invalid/image?width=100#part" }],
  },
  canonical: {
    text: "wide 🌱",
    n: 1e-7,
    big: 1e21,
    small: 0.000001,
    42: false,
  },
  long: "x".repeat(100001),
  list: Array(1001).fill(1),
  deep: Array(18)
    .fill(0)
    .reduce((v) => [v], 1),
  nodes: Array.from({ length: 25 }, () => Array(1000).fill(4)),
})) {
  add("raw " + name, withData({ json: JSON.stringify(input) }));
  add("normalized " + name, withData(sanitizeHistoricalSourceData(input)));
}
const full = {
  ...empty,
  blocks: [
    ...Array(10).fill({ kind: "text", text: "\n".repeat(100000) }),
    { kind: "text", text: "" },
  ],
};
const left = 2097152 - Buffer.byteLength(JSON.stringify(full));
for (const size of [left, left + 1]) {
  full.blocks.at(-1).text = "x".repeat(size);
  add("serialized bytes " + size, full);
}
const output = spawnSync(
  "cargo",
  [
    "run",
    "--quiet",
    "--locked",
    "--offline",
    "--manifest-path",
    "rust/packages/historical-announcements/Cargo.toml",
    "--example",
    "validate",
  ],
  {
    input: cases.map(([, raw]) => raw).join("\n") + "\n",
    encoding: "utf8",
    maxBuffer: 32 * 1024 * 1024,
  },
);
assert.equal(output.status, 0, output.stderr);
const decisions = output.stdout.trimEnd().split("\n");
assert.equal(decisions.length, cases.length);
const differences = [];
let accepted = 0;
for (const [i, [name, raw]] of cases.entries()) {
  let expected = "accepted";
  try {
    validateHistoricalSnapshot(JSON.parse(raw));
    accepted++;
  } catch (error) {
    expected = error.message;
  }
  if (expected !== decisions[i])
    differences.push({ name, expected, actual: decisions[i] });
}
assert.deepEqual(differences, []);
console.log(
  "Compared",
  cases.length,
  "historical snapshots including",
  accepted,
  "accepted inputs",
);
