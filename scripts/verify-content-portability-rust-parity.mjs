// Use only in-memory Creator documents and synthetic collision inventories.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { captureContentPreset, defaultContentPreparation } from "@ubeeq/core";
import {
  assembleCreatorContentExport,
  parseCreatorContentExport,
  planCreatorContentImport,
  prepareCreatorContentRestore,
  findCreatorContentSlugConflicts,
  portableContentPreparations,
} from "@ubeeq/portability";
const generatedAt = "2026-06-01T00:00:00.000Z";
const source = { product: "fixture", tenantId: "tenant" };
const creator = { id: "author" };
const scope = { tenantId: source.tenantId, creatorId: creator.id };
const asset = (id) => ({
  ...scope,
  assetId: id,
  metadata: {
    label: "sample",
    attributes: { a: 1, 10: 2, G: 0.000000123, 2: 1, Å: "type" },
  },
});
const work = (id, index) => ({
  work: {
    ...scope,
    workId: id,
    slug: "item-" + index,
    slugHistory: ["former", "former"],
    primaryAssetId: "shared",
    body: [
      { type: "section", blocks: [{ type: "image", mediaId: " shared " }] },
    ],
    media: [
      {
        mediaId: "shared",
        comparison: { comparisonItem: { assetId: id + "-p" } },
      },
    ],
  },
  assets: ["shared", id + "-p"].map((key, k) => ({
    ...asset(key),
    attachment: { assetId: key, workId: id, position: k + index },
  })),
  publications: [
    { id: "public-" + id, workId: id, instanceId: scope.tenantId },
  ],
  publicationIntents: [
    {
      publicationIntentId: "scheduled-" + id,
      workId: id,
      creatorId: creator.id,
    },
  ],
});
const units = [{ kind: "work", id: "a", revision: 1 }];
const draft = {
  ...scope,
  state: "draft",
  schemaVersion: 1,
  id: "draft",
  revision: 3,
  entry: { intent: "add", target: units[0] },
  units,
  previews: [],
  objects: [],
  operationIds: ["discard"],
  actorId: "owner",
  settings: defaultContentPreparation(),
};
const preset = captureContentPreset({
  id: "preset",
  creatorId: creator.id,
  name: "Share",
  revision: 2,
  settings: draft.settings,
  isDefault: true,
  applicability: { arrangement: "work", media: "any" },
});
const base = {
  ...assembleCreatorContentExport({
    generatedAt,
    source,
    creator,
    works: [work("a", 0), work("b", 1)],
    collections: [
      {
        collection: {
          ...scope,
          collectionId: "album",
          slug: "former",
          coverAssetId: "stored",
        },
        works: [
          { workId: "b", position: 0 },
          { workId: "a", position: 2 },
        ],
      },
    ],
    integrationAccounts: [
      { externalAccountId: "account", hasRefreshToken: false },
    ],
    sanitizeIntegrationAccount: (row) => row,
  }),
  retainedAssets: [asset("stored")],
  sourceFiles: [
    {
      creatorId: creator.id,
      fileId: "input",
      mimeType: "image/png",
      sourceKind: "image",
      sizeBytes: 72,
      storageKey: "opaque",
      createdAt: generatedAt,
      updatedAt: generatedAt,
    },
  ],
  contentPreparations: portableContentPreparations([draft], [preset]),
};
const inventory = {
  targetTenantId: "dest",
  targetCreatorId: "recipient",
  existingWorkIds: ["b", "unknown", "a"],
  existingCollectionIds: ["album"],
  existingAssetIds: ["stored", "shared"],
  existingSourceFileIds: ["input"],
  existingPublicationIds: ["public-a"],
  existingPublicationIntentIds: ["scheduled-b"],
  existingIntegrationAccountIds: ["account"],
};
const full = {
  inventory,
  target: { tenantId: "dest", creatorId: "recipient", restoreId: "intent:7" },
  bindings: [{ from: "a", to: "c" }],
  maxCandidates: 5,
  lookup: [
    ["work", "former"],
    ["collection", "former"],
  ],
};
const cases = [],
  expected = [];
async function add(name, doc, options = {}) {
  const data = typeof doc === "string" ? doc : JSON.stringify(doc);
  let value = null;
  try {
    const { manifest, creatorId, tenantId, counts, relatedIds } =
      parseCreatorContentExport(data, options.limits);
    const out = { creatorId, tenantId, counts, relatedIds };
    if (options.inventory)
      out.plan = planCreatorContentImport(data, options.inventory);
    if (options.lookup)
      out.slugs = await findCreatorContentSlugConflicts(
        manifest,
        async (kind, slug) =>
          options.lookup.some(([k, s]) => k === kind && s === slug),
        options.maxCandidates,
      );
    if (options.target)
      out.fingerprint = prepareCreatorContentRestore(
        data,
        options.target,
        options.bindings,
      ).fingerprint;
    value = out;
  } catch {}
  cases.push({ name, data, ...options });
  expected.push(value);
  return value;
}
assert.ok(await add("full", base, full));
assert.ok(
  await add(
    "minimal",
    {
      schema: base.schema,
      schemaVersion: 1,
      source,
      creator: { creatorId: "author" },
      generatedAt,
      works: [],
      collections: [],
      integrationAccounts: [],
    },
    {
      inventory: {
        ...inventory,
        existingIntegrationAccountIds: undefined,
        existingSourceFileIds: undefined,
      },
    },
  ),
);
for (const key of Object.keys(inventory)) {
  for (const value of [undefined, "", [""]]) {
    const invalid = { ...inventory, [key]: value };
    await add("inventory " + key, base, { inventory: invalid });
  }
}
for (const maxCandidates of [0, 1, 4, 5, 6])
  await add("budget " + maxCandidates, base, { ...full, maxCandidates });
for (const missing of [
  "sourceFiles",
  "retainedAssets",
  "contentPreparations",
  "integrationAccounts",
  "collections",
  "source",
  "works",
  "schemaVersion",
  "schema",
  "generatedAt",
  "creator",
]) {
  const m = structuredClone(base);
  delete m[missing];
  await add("omitted " + missing, m, full);
}
for (const k of [
  "__proto__",
  "prototype",
  "constructor",
  "accessToken",
  "refreshToken",
  "password",
  "clientSecret",
  "credentialReference",
  "credentials",
  "allowed",
]) {
  const m = structuredClone(base);
  m.integrationAccounts[0].child = [{ one: { [k]: null } }];
  await add("credential or unsafe key " + k, m, full);
}
const changes = [
  ["source.tenantId"],
  ["source.product"],
  ["creator.id"],
  ["creator.creatorId"],
  ["creator.instanceId"],
  ["works.0.work.workId"],
  ["works.0.work.creatorId"],
  ["works.0.work.tenantId"],
  ["works.0.work.primaryAssetId"],
  ["works.0.assets.0.assetId"],
  ["works.1.assets.0.attachment.position"],
  ["works.1.assets.1.attachment.workId"],
  ["works.1.assets.0.attachment.assetId"],
  ["works.0.assets.0.metadata.label"],
  ["works.0.assets.0.creatorId"],
  ["works.0.work.media.0.comparison.comparisonItem.assetId"],
  ["works.0.work.body.0.blocks.0.mediaId"],
  ["works.1.publications.0.id"],
  ["works.0.publications.0.workId"],
  ["works.0.publications.0.publicationId"],
  ["works.0.publicationIntents.0.id"],
  ["works.0.publicationIntents.0.creatorId"],
  ["works.1.publicationIntents.0.tenantId"],
  ["collections.0.collection.coverAssetId"],
  ["collections.0.collection.tenantId"],
  ["collections.0.works.0.workId"],
  ["collections.0.works.1.position"],
  ["collections.0.works.0.collectionId"],
  ["sourceFiles.0.sizeBytes"],
  ["sourceFiles.0.tenantId"],
  ["sourceFiles.0.storageKey"],
  ["retainedAssets.0.assetId"],
  ["retainedAssets.0.creatorId"],
  ["integrationAccounts.0.id"],
  ["integrationAccounts.0.creatorIdentityId"],
  ["integrationAccounts.0.tenantId"],
  ["contentPreparations.destinationBindingsRequireReview"],
  ["contentPreparations.drafts.0.revision"],
  ["contentPreparations.drafts.0.state"],
  ["contentPreparations.drafts.0.units.0.id"],
  ["contentPreparations.drafts.0.settings.previewMaxWidth"],
  ["contentPreparations.drafts.0.settings.access"],
  ["contentPreparations.presets.0.applicability.media"],
  ["contentPreparations.presets.0.creatorId"],
  ["contentPreparations.presets.0.revision"],
];
for (const [path] of changes) {
  for (const value of [
    null,
    "",
    "a",
    "author",
    "foreign",
    0,
    2,
    -1,
    1.5,
    true,
  ]) {
    const m = structuredClone(base);
    const keys = path.split("."),
      last = keys.pop();
    const container = keys.reduce((v, k) => v[k], m);
    container[last] = value;
    await add(path + " " + JSON.stringify(value), m, full);
  }
}
for (const t of [
  "2024-02-29",
  "2019-02-31",
  "not a date",
  "2025-13-01",
  generatedAt,
  123,
])
  await add("date " + t, { ...base, generatedAt: t }, full);
for (const [field, values] of [
  ["maxDepth", [0, 3, 7, 128]],
  ["maxNodes", [0, 10, 300, 512]],
  [
    "maxBytes",
    [
      0,
      Buffer.byteLength(JSON.stringify(base)) - 1,
      Buffer.byteLength(JSON.stringify(base)),
    ],
  ],
]) {
  for (const n of values)
    await add(field + " " + n, base, { limits: { [field]: n } });
}
for (const key of ["drafts", "presets"]) {
  const m = structuredClone(base);
  m.contentPreparations[key].push(
    structuredClone(m.contentPreparations[key][0]),
  );
  await add("duplicate " + key, m);
}
for (const x of ["work", "collection"]) {
  const m = structuredClone(base);
  m.contentPreparations.drafts[0].hierarchy = {
    children: [{ kind: x, id: "album", revision: 1 }],
  };
  await add("hierarchy " + x, m);
}
for (const status of ["deleted", "draft", undefined]) {
  const m = structuredClone(base);
  m.works[0].work.slugHistory = [null];
  m.works[0].work.status = status;
  await add("slug history " + status, m, full);
}
for (const key of ["tenantId", "creatorId", "restoreId"])
  await add("restore " + key, base, {
    ...full,
    target: { ...full.target, [key]: "a/b" },
  });
for (const n of [9950, 10000]) {
  const m = structuredClone(base);
  m.works[0].work.body = [
    {
      type: "ignored",
      metadata: Array(n).fill(1),
      children: [{ type: "image", assetId: "missing" }],
    },
  ];
  await add("block budget " + n, m);
}
await add("broken", "{");
await add("nonfinite", JSON.stringify(base).replace("0.000000123", "1e500"));
const result = execFileSync(
  "cargo",
  [
    "run",
    "--quiet",
    "--locked",
    "--offline",
    "--manifest-path",
    "rust/packages/portability/Cargo.toml",
    "--example",
    "compare",
  ],
  {
    input: cases.map((c) => JSON.stringify(c)).join("\n") + "\n",
    encoding: "utf8",
    maxBuffer: 16 * 1024 * 1024,
  },
)
  .trim()
  .split("\n")
  .map((line) => JSON.parse(line));
assert.equal(result.length, cases.length);
for (const [index, v] of result.entries())
  assert.deepEqual(v, expected[index], cases[index].name);
console.log(
  "Compared",
  result.length,
  "Creator export and import cases including",
  result.filter((x) => !x).length,
  "expected rejections.",
);
