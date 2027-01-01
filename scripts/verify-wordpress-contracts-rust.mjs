// Compare synthetic REST responses in memory. No network or credentials.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import {
  detectWordPressCapabilities,
  wordPressPostSnapshot,
  diffWordPressSnapshots,
} from "../packages/integrations/dist/index.js";

const post = {
  title: { raw: "", rendered: "ignored" },
  slug: "the-work",
  excerpt: { rendered: "A &amp; B" },
  content: { raw: "<!-- wp:paragraph --><p>draft</p>", rendered: "draft" },
  status: "draft",
  date: "local",
  date_gmt: "2026-01-01T01:00:00",
  author: 3,
  categories: [3, 1, 3],
  tags: [7, 9],
  featured_media: 8,
  meta: { omit: true },
};
const posts = [
  null,
  {},
  post,
  {
    ...post,
    title: "題名",
    tags: [9, 7],
    categories: [3, 3, 1],
    author: null,
    featured_media: 0,
  },
  {
    ...post,
    status: "future",
    date_gmt: "",
    content: "edited",
    excerpt: { raw: 1, rendered: "fallback" },
  },
  {
    title: [],
    slug: true,
    status: 0,
    date_gmt: 0,
    date: 123,
    author: 0,
    featured_media: 1.1,
    tags: [null, false, {}, -2, "1", 42],
  },
  {
    slug: [1, null, {}, ["a", "b"]],
    status: false,
    date_gmt: {},
    author: "42",
    categories: "",
    featured_media: -1,
  },
  {
    slug: 1e-7,
    title: { raw: "é" },
    content: { raw: false },
    categories: [2.1, 0, -0, 1e21],
    tags: [1, 1],
    featured_media: 99,
  },
];
const catalog = {
  "/wp/v2/posts": {
    methods: ["GET"],
    endpoints: [null, { methods: ["POST"] }],
  },
  "/wp/v2/pages": { methods: ["GET", "POST"] },
  "/wp/v2/categories": { endpoints: [{ methods: ["POST"] }] },
  "/wp/v2/tags": { methods: ["POST"] },
  "/wp/v2/media": { methods: ["POST"] },
};
const rights = {
  edit_posts: true,
  edit_pages: true,
  upload_files: true,
  manage_categories: true,
  publish_posts: true,
  edit_others_posts: true,
};
const profiles = [
  [null, null],
  [{ capabilities: rights }, {}],
  [{}, catalog],
  [{ capabilities: rights }, catalog],
  [
    {
      capabilities: {
        ...rights,
        edit_posts: false,
        edit_pages: 0,
        upload_files: false,
        manage_categories: "",
        publish_posts: null,
      },
    },
    {
      ...catalog,
      "/wp/v2/posts": { methods: "GET", endpoints: [{ methods: ["post"] }] },
      "/wp/v2/media": { endpoints: [{}, null] },
    },
  ],
];
const cases = [],
  expected = [];
for (const [user, routes] of profiles)
  for (const local of posts)
    for (const remote of posts) {
      cases.push({ user, routes, local, remote });
      const before = wordPressPostSnapshot(local);
      const after = wordPressPostSnapshot(remote);
      // Diff before serialization. The original object retains undefined
      // optional properties, whose keys still participate in comparisons.
      expected.push({
        capabilities: detectWordPressCapabilities(user, routes),
        local: before,
        remote: after,
        changes: diffWordPressSnapshots(before, after),
      });
    }
const replies = JSON.parse(
  execFileSync(
    "cargo",
    [
      "run",
      "--quiet",
      "--locked",
      "--offline",
      "--manifest-path",
      "rust/integrations/wordpress/Cargo.toml",
      "--example",
      "compare",
    ],
    {
      cwd: fileURLToPath(new URL("../", import.meta.url)),
      input: JSON.stringify(cases),
      encoding: "utf8",
      maxBuffer: 8 * 1024 * 1024,
      env: { ...process.env, CARGO_NET_OFFLINE: "true" },
    },
  ),
);

assert.equal(replies.length, expected.length);
for (const [i, item] of expected.entries()) {
  assert.equal(
    JSON.stringify(replies[i]),
    JSON.stringify(item),
    "WordPress metadata or field order mismatch at case " + i,
  );
}
console.log(
  "Matched",
  cases.length,
  "WordPress capability, snapshot and difference cases.",
);
