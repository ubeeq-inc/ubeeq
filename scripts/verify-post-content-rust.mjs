import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import {
  ContentBlockInputError,
  parseStoredPostBlocks,
  parseStoredPostMediaReferences,
} from "@ubeeq/core";

const root = fileURLToPath(new URL("../", import.meta.url));
const cases = [];
function add(blocks, media, discoverable = false) {
  cases.push({ blocks, media, discoverable });
}
const types = [
  "section",
  "heading",
  "paragraph",
  "image",
  "video",
  "audio",
  "quote",
  "divider",
  "embed",
  "file",
  "link",
  "credit",
  "grouping",
  "carousel",
  "pdf_preview",
  "html_fragment",
  "gallery_preview",
  "premium_promotion",
  "selected_portfolio",
  "gallery_list",
  "update_list",
  "page_link",
  "unknown",
];
for (const type of types) {
  add(
    [
      {},
      null,
      {
        type: " " + type + " ",
        level: 4.9,
        text: "  content ",
        children: [
          { type: "image", assetId: " a ", id: " first ", mediaId: null },
          { type: "file", fileId: " file ", children: [] },
          {
            type: "section",
            data: { hidden: ["allowed as data"] },
            blocks: [{ type: "embed" }],
          },
        ],
      },
    ],
    [{ mediaId: " dup " }, { assetId: "dup", sortOrder: null, position: 3 }],
    true,
  );
}
for (const value of [null, 1, "", {}, [], [false], { label: true }])
  add(value, value);
for (const n of [63, 64, 65]) {
  let deep = 0;
  for (let i = 0; i < n; i++) deep = [deep];
  add(deep, []);
}
for (const size of [9999, 10000]) add(Array(size).fill(0), []);
for (const [key, size] of Object.entries({
  text: 20_000,
  caption: 2_000,
  quote: 4_000,
  author: 200,
  url: 2_048,
  mimeType: 255,
  title: 300,
  label: 300,
  html: 50_000,
})) {
  const value = "x".repeat(size - 1) + "🦀z";
  add([{ type: "paragraph", [key]: value }], []);
}
const orders = [
  null,
  true,
  false,
  0,
  -10.6,
  4.95,
  " 3.4 ",
  "1e3",
  "0",
  "0x10",
  "0b101",
  "0o17",
  "1_0",
  "Infinity",
  "0x",
  "1e309",
  "invalid",
  "",
  "\ufeff",
  [],
  [1],
  [[]],
  [null],
  [true],
  [[3]],
  [2, 1],
  {},
];
for (const order of orders)
  for (const discoverable of [false, true]) {
    add(
      [],
      [
        {
          assetId: " a ",
          position: 6,
          sortOrder: order,
          caption: " hi ",
          credit: { label: " creator ", url: "   " },
          comparison: {
            type: " before-after ",
            order,
            role: "a",
            item: {
              assetId: " b ",
              order,
              caption: " trim ",
              credit: { label: " b " },
            },
          },
        },
        {
          assetId: " b ",
          position: order,
          discoverable: order,
          comparison: { comparisonItem: {}, item: { mediaId: "shadow" } },
        },
        { assetId: " c ", position: order, credit: { label: "  " } },
        { assetId: " d ", mediaId: "", discoverable: true },
      ],
      discoverable,
    );
  }
let seed = 31337;
function pick(values) {
  seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
  return values[seed % values.length];
}
const variants = [
  undefined,
  null,
  0,
  false,
  [],
  {},
  " ⚑  ",
  "  ",
  "\ufeffzero",
  "\u0085",
  "ok",
];
for (let i = 0; i < 256; i++) {
  const alt = () => pick(variants);
  const row = {
    type: pick(types),
    blockId: alt(),
    id: " block ",
    fileId: alt(),
    assetId: " asset ",
    mediaId: alt(),
    level: pick(orders),
    data: { n: i },
    payload: alt(),
    blocks: alt(),
    children: [{ type: "quote", quote: alt() }],
  };
  const media = {
    ...row,
    sortOrder: pick(orders),
    discoverable: alt(),
    caption: alt(),
    comparison: { item: { assetId: "r" }, comparisonItem: alt() },
    credit: { label: alt(), url: alt() },
  };
  add([false, row], [null, media], i % 2 === 0);
}
// Exercise the same structure limits and stored names when the editor
// preserves full authored text. Other fields still have display limits.
for (const n of [63, 64, 65]) {
  let deep = 0;
  for (let i = 0; i < n; i++) deep = [deep];
  cases.push({ blocks: deep, media: [], unbounded: true });
}
for (const size of [9999, 10000]) {
  cases.push({ blocks: Array(size).fill(0), media: [], unbounded: true });
}
cases.push({
  blocks: [
    {
      type: "section",
      children: [
        {
          type: "paragraph",
          text: "a".repeat(19_999) + "🦀end",
          html: "h".repeat(49_999) + "🦀end",
          caption: "c".repeat(2_001),
        },
        {
          type: "quote",
          quote: "q".repeat(3_999) + "🦀end",
          author: "a".repeat(201),
          title: "t".repeat(301),
          text: false,
        },
      ],
    },
  ],
  media: [],
  unbounded: true,
});
const encoded = JSON.stringify(cases);
let repairs = 0;
const expected = JSON.parse(encoded).map(({ blocks, media, discoverable, unbounded }) => {
  try {
    return {
      blocks: parseStoredPostBlocks(blocks, { unbounded }),
      media: parseStoredPostMediaReferences(media, {
        defaultDiscoverable: discoverable,
      }),
    };
  } catch (error) {
    if (!(error instanceof ContentBlockInputError)) throw error;
    return { code: error.code, message: error.message };
  }
});
// The Rust contract replaces only a split UTF-16 pair. Count the deliberate
// repairs separately. Never normalize either side's object shape or order.
const comparable = JSON.parse(
  JSON.stringify(expected, (_key, value) => {
    if (typeof value !== "string" || value.isWellFormed()) return value;
    repairs++;
    return value.toWellFormed();
  }),
);
assert.equal(repairs, 9);
const actual = JSON.parse(
  execFileSync(
    "cargo",
    [
      "run",
      "--quiet",
      "--locked",
      "--offline",
      "--manifest-path",
      "rust/packages/profile-content/Cargo.toml",
      "--example",
      "normalize_posts",
    ],
    { cwd: root, input: encoded, encoding: "utf8", maxBuffer: 8 * 1024 * 1024 },
  ),
);
assert.equal(actual.length, cases.length);
for (const [index, result] of actual.entries())
  assert.deepEqual(result, comparable[index], "post case " + index);
console.log(
  "Compared",
  cases.length,
  "stored post cases including",
  repairs,
  "split UTF-16 boundaries.",
);
