// Compare the Rust planner with the original domain using fixed host time
// and IDs. No adapters, credentials or remote endpoints are required.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { fileURLToPath } from "node:url";
import { collectionMetadata as api } from "@ubeeq/core";

const cwd = fileURLToPath(new URL("../", import.meta.url));
const now = () => "2026-05-01T13:30:00.000Z";
function domain() {
  let id = 0;
  return api.createMetadataDomain({
    createId: () => "fixed-" + ++id,
    now,
    sha256Hex: (s) => createHash("sha256").update(s).digest("hex"),
  });
}
function reference({
  op,
  c,
  connection,
  endpoint,
  field,
  value: v,
  state,
  graph,
  version,
  caps,
  direction,
}) {
  const d = domain();
  switch (op) {
    case "empty":
      return [api.emptyMetadataState(), api.emptyMetadataGraph()];
    case "values":
      return [
        api.nativeMetadata(c),
        api.cellsFromValues(api.nativeMetadata(c)),
      ];
    case "project":
      return api.projectCollectionMetadataValue(field, v, endpoint);
    case "normalized":
      return [api.normalizedMetadata(field, v), d.fieldHash(field, v)];
    case "text":
      return [
        api.collectionDescriptionToPlainText(v),
        api.plainCollectionDescriptionToRichText(v),
      ];
    case "hash":
      return d.metadataHash(v);
    case "select":
      return api.selectedFields(v);
    case "patch":
      return api.assertMetadataPatch(v);
    case "apply":
      return d.applyNativeMetadata(c, v);
    case "editable":
      return api.assertEditableMetadata(c, state, api.selectedFields(v));
    case "reserve":
      return api.reserveMetadataRoute(graph, "book", connection, "space");
    case "commit":
      return api.validateMetadataCommit(v);
    case "snapshot":
      return d.metadataSnapshot(connection.endpoint.identity, v, version);
    case "plan":
      return d.planMetadata(
        c,
        connection,
        d.metadataSnapshot(connection.endpoint.identity, v, version),
        caps,
        "actor",
        direction,
      );
    default:
      throw Error(op);
  }
}
const cases = [],
  expected = [];
function add(op, argument = {}) {
  const input = JSON.parse(JSON.stringify({ op, ...argument }));
  cases.push(input);
  try {
    expected.push(
      JSON.parse(JSON.stringify({ value: reference(input) ?? null })),
    );
  } catch (e) {
    if (!(e instanceof api.CollectionMetadataError)) throw e;
    expected.push({ failure: { code: e.code, message: e.message } });
  }
}
const image = {
  sourceKey: "inside",
  renditionKeys: { desktop: "d", tablet: "t", mobile: "m" },
  updatedAt: now(),
  focalPoint: { x: 0.25, y: 0.5 },
  fit: "cover",
};
const c = {
  tenantId: "space",
  collectionId: "book",
  creatorId: "creator",
  title: "Local",
  description: "<p>One</p><div>Two</div>",
  status: "private",
  slug: "stable",
  revision: 3,
  updatedAt: now(),
  coverAssetId: "asset",
  members: [{ id: "kept" }],
};
const fields = api.metadataFields;
const endpoint = {
  identity: "platform:site:12",
  platform: "blog",
  kind: "platform",
  remoteCollectionId: "12",
  title: "Album",
};
const connection = {
  id: "link",
  revision: 3,
  endpoint,
  role: "SOURCE",
  fields,
  lifecycle: "ACTIVE",
  overrides: {},
  rejected: {},
  baseline: {},
  policy: "ON_REQUEST",
  activated: false,
  actorId: "actor",
  createdAt: now(),
};
const offer = { readable: true, writable: true, clearable: true };
const caps = {
  fields: Object.fromEntries(fields.map((f) => [f, offer])),
  revision: "caps-1",
  automatic: true,
};
add("empty");
for (const obj of [
  c,
  { ...c, coverImage: image },
  { ...c, description: null, coverAssetId: null },
]) {
  add("values", { c: obj });
  for (const value of [
    {},
    { title: " Changed " },
    { description: null },
    {
      description:
        "<h2>Escape</h2><script>hidden</script><a href='/'>Local</a>",
    },
    { cover: { kind: "asset", assetId: "alt" } },
    { cover: { kind: "native", image } },
    { cover: null },
    { title: "New", cover: null, description: "" },
  ]) {
    add("apply", { c: obj, value });
    add("apply", {
      c: {
        ...obj,
        revision: undefined,
        metadataRevision: 99,
        publicMetadata: { title: "Published", description: null, cover: null },
      },
      value,
    });
  }
}
for (const value of [
  "<div>hello</DIV>two</li >three</p>",
  "\uFEFFa\r\nb\u0085&amp;c",
  "one<br />two<em>and</em> &#38; three",
  "a</p\uFEFF>b</p\u0085>tail",
  "cafe\u0301",
  "<p>🛠</p>\r\n&<>\r\n",
]) {
  add("text", { value });
  for (const field of fields) {
    add("normalized", { field, value });
    for (const kind of ["platform", "website", "native-publication"])
      add("project", { field, value, endpoint: { ...endpoint, kind } });
  }
}
for (const cover of [
  null,
  { kind: "native", image },
  { kind: "native", image: { ...image, updatedAt: "changed" } },
  { kind: "asset", assetId: "old" },
  { kind: "remote", identity: "a", url: "https://invalid.example/opaque" },
]) {
  add("normalized", { field: "cover", value: cover });
  add("patch", { value: { cover } });
  add("apply", { c, value: { cover } });
}
for (const value of [
  null,
  false,
  {},
  [],
  fields,
  ["cover", "title", "title"],
  ["tags"],
  ["title", "slug"],
  ["cover", null],
  ["description"],
])
  add("select", { value });
for (const value of [
  null,
  true,
  [],
  { id: 5 },
  { title: 1 },
  { title: "\uFEFF" },
  { title: "\u0085" },
  { title: "🛰".repeat(100) },
  { title: "🛰".repeat(101) },
  { description: false },
  { description: "a".repeat(20001) },
  { description: "a".repeat(20000) },
  { description: "<b>".repeat(34000) },
  { cover: [] },
  { cover: "" },
  { cover: { kind: "asset" } },
  {
    cover: {
      kind: "native",
      image: { ...image, renditionKeys: { desktop: "d" } },
    },
  },
  { cover: { kind: "remote", identity: "id", url: "http://example.invalid/" } },
]) {
  add("patch", { value });
  add("apply", { c, value });
}
for (const value of [
  {
    z: true,
    A: 1,
    a: -1.1,
    1: "one",
    "02": "two",
    111: "index",
    _: { x: 1e-8, a: 1e23, "🟢": true },
  },
  [null, 42, false, "👋\nhello", { e: "ok", é: "accent" }],
  {
    sourceKey: 1,
    sourceWorkId: 2,
    altText: "é",
    renditionKeys: { x: "<>" },
    fit: "cover",
    focalPoint: { x: 0.25, y: 0.5 },
    zoom: 1.23,
    updatedAt: now(),
  },
])
  add("hash", { value });
const native = "native:space:book";
for (const role of ["SOURCE", "DESTINATION", "RELATED"])
  for (const lifecycle of ["ACTIVE", "PAUSED", "DETACHED"]) {
    const link = { ...connection, role, lifecycle, fields: ["title"] };
    for (const value of [["title"], ["cover"]])
      add("editable", {
        state: { ...api.emptyMetadataState(), connections: [link] },
        c,
        value,
      });
    for (const routes of [
      [],
      [
        {
          connectionId: "link",
          collectionId: "book",
          role: "SOURCE",
          fields,
          from: "elsewhere",
          to: native,
        },
      ],
      [
        {
          connectionId: "another",
          collectionId: "other",
          role: "DESTINATION",
          fields: ["title"],
          from: "other",
          to: endpoint.identity,
        },
      ],
      [
        {
          connectionId: "another",
          collectionId: "other",
          role: "DESTINATION",
          fields: ["cover"],
          from: "other",
          to: endpoint.identity,
        },
      ],
      ...[
        [native, "other", endpoint.identity],
        [endpoint.identity, "other", native],
      ].map((path) =>
        path.slice(1).map((to, i) => ({
          from: path[i],
          to,
          connectionId: "older-" + i,
          collectionId: "elsewhere",
          fields: ["cover"],
          role: "SOURCE",
        })),
      ),
    ])
      add("reserve", { connection: link, graph: { revision: 3, routes } });
    add("reserve", {
      connection: { ...link, endpoint: { ...endpoint, identity: native } },
      graph: api.emptyMetadataGraph(),
    });
  }
const commit = {
  tenantId: c.tenantId,
  creatorId: c.creatorId,
  collectionId: c.collectionId,
  expectedRevision: 9,
  state: { revision: 10 },
  expectedCollectionRevision: 2,
  collection: c,
  graph: { revision: 1 },
};
for (const diff of [
  {},
  { state: { revision: 11 } },
  { expectedCollectionRevision: 3 },
  { expectedGraphRevision: 1 },
  { collection: undefined, graph: undefined },
  ...["tenantId", "collectionId", "creatorId"].map((k) => ({
    collection: { ...c, [k]: "other" },
  })),
])
  add("commit", { value: { ...commit, ...diff } });
const local = api.nativeMetadata(c);
const remote = {
  title: "Destination",
  description: "Only here",
  cover: {
    kind: "remote",
    identity: "image",
    url: "https://example.invalid/cover",
  },
};
const d = domain();
const decline = (field) =>
  d.metadataHash([
    d.fieldHash(field, remote[field]),
    d.fieldHash(field, local[field]),
  ]);
const base = (values) =>
  Object.fromEntries(
    fields.map((f) => [
      f,
      {
        hash: d.fieldHash(f, values[f]),
        snapshotId: "first",
        value: values[f],
      },
    ]),
  );
for (const role of ["DESTINATION", "SOURCE"])
  for (const kind of ["platform", "website"])
    for (const values of [
      remote,
      local,
      { title: "Local", description: null, cover: null },
    ]) {
      const link = { ...connection, role, endpoint: { ...endpoint, kind } };
      const cells = api.cellsFromValues(values);
      for (const value of [
        cells,
        {
          ...cells,
          title: { available: false, reason: "connection required" },
        },
        { ...cells, cover: { available: false, reason: "not observed" } },
      ]) {
        add("snapshot", { connection: link, value });
        add("snapshot", { connection: link, value, version: "remote-v1" });
        for (const changes of [
          {},
          { direction: "COPY" },
          { lifecycle: "PAUSED" },
          { lifecycle: "DETACHED" },
          { activated: true, policy: "AUTOMATIC" },
          {
            overrides: {
              cover: null,
              description: "",
              title: "Exact override",
            },
          },
          { baseline: base(remote) },
          { baseline: base(local) },
          { baseline: base(local), direction: "COPY" },
          { rejected: { cover: decline("cover"), title: decline("title") } },
        ]) {
          const { direction, ...update } = changes;
          add("plan", {
            c,
            connection: { ...link, ...update },
            value,
            caps,
            direction,
          });
        }
        for (const disabled of ["clearable", "writable", "readable"]) {
          add("plan", {
            c: { ...c, metadataRevision: 7, coverImage: image },
            connection: {
              ...link,
              overrides: { cover: null, description: "" },
            },
            value,
            caps: {
              ...caps,
              fields: Object.fromEntries(
                fields.map((f) => [f, { ...offer, [disabled]: false }]),
              ),
            },
          });
        }
      }
    }
// Switching management off proposes an empty comparison. Copying from
// a related endpoint continues to require a field selection.
add("plan", {
  c,
  connection: { ...connection, role: "RELATED", fields: [] },
  caps,
  value: api.cellsFromValues(remote),
});
add("plan", {
  c,
  connection: { ...connection, role: "RELATED", fields: ["description"] },
  caps,
  direction: "COPY",
  value: api.cellsFromValues(remote),
});
const actual = JSON.parse(
  execFileSync(
    "cargo",
    [
      "run",
      "--quiet",
      "--offline",
      "--locked",
      "--manifest-path",
      "rust/packages/collection-metadata/Cargo.toml",
      "--example",
      "compare",
    ],
    {
      input: JSON.stringify(cases),
      cwd,
      encoding: "utf8",
      maxBuffer: 32 * 1024 * 1024,
    },
  ),
);
assert.equal(actual.length, cases.length);
for (const [i, result] of actual.entries())
  assert.deepEqual(
    result,
    expected[i],
    "case " + i + " " + JSON.stringify(cases[i]).slice(0, 184),
  );
console.log(
  "Matched " +
    actual.length +
    " collection metadata cases, including " +
    expected.filter((r) => r.failure).length +
    " errors and " +
    cases.filter((r) => r.op === "plan").length +
    " proposals.",
);
