// Synthetic fixtures only. The original service reads its own scoped records.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import {
  defaultContentPreparation,
  captureContentPreset,
  inferContentArrangement,
  suggestContentPairs,
} from "@ubeeq/core";
import { ContentWorkflowService } from "@ubeeq/runtime/content-preparations";

const cases = [],
  expected = [];
const add = (input, result) => {
  cases.push(input);
  expected.push(result);
};
const tenantId = "tenant",
  creatorId = "author",
  instant = "2026-02-02T12:00:00.000Z";
let drafts = [],
  presets = [],
  history = [];
const atomic = {
  supportsConditionalTransactions: true,
  run: (operation) => operation(),
  list: async (key) => {
    assert.ok(key.startsWith("content-workflow:tenant:author:"));
    return { draft: drafts, preset: presets, "preset-version": history }[
      key.split(":").at(-1)
    ];
  },
  get: async (key, id) => (await atomic.list(key)).find((row) => row.id === id),
};
const host = {
  authorizeCreator: (id) => id === creatorId,
  canManageCollections: () => true,
};
for (const key of [
  "recoveryAuthorization",
  "defaultSettings",
  "inspectOriginal",
  "captureSetup",
  "contentMetadataWork",
  "validateCollectionVolumes",
  "resolvedCollectionMembers",
  "recordImageCompatibility",
]) {
  host[key] = () => assert.fail("unplanned host access: " + key);
}
const service = new ContentWorkflowService(
  {
    publicationAtomic: atomic,
    getCreatorById: async (id) => ({ creatorId: id, status: "active" }),
  },
  { tenantId },
  host,
);
const unit = { id: "asset", kind: "work", revision: 7 },
  collection = { id: "book", kind: "collection", revision: 0 };
const source = {
  tenantId,
  creatorId,
  id: "draft",
  schemaVersion: 1,
  actorId: "editor",
  title: "City",
  revision: 2,
  createdAt: instant,
  updatedAt: instant,
  entry: { intent: "new" },
  checkpoint: "content",
  state: "draft",
  objects: [],
  units: [],
  arrangementConfirmed: false,
  collectionType: "collection",
  settings: defaultContentPreparation(),
  operationIds: ["first"],
  previews: [],
};
function object(filename, index, role = "original") {
  return {
    id: "image-" + index,
    operationId: "intake-" + index,
    media: "image",
    role,
    state: "ready",
    filename,
    provenance: "uploaded_original",
    targets: [],
  };
}
async function detail(row) {
  drafts = [row];
  const draft = await service.get(creatorId, row.id);
  add(
    { command: "detail", rows: [row], id: row.id },
    {
      draft,
      inference: inferContentArrangement(draft.entry, draft.objects),
      pairSuggestions: suggestContentPairs(draft.objects),
    },
  );
}
const examples = [
  [],
  [object("Alone.thumb", 0)],
  [
    object("City_Original-15.png", 1),
    object("City PREVIEW.PNG", 2, "preview"),
    object("city-full123", 3),
    object("city-sample1", 4, "attachment"),
    object("City..jpg", 5),
  ],
  [
    {
      ...object("existing", 1),
      existingCollection: collection,
      provenance: "existing",
    },
  ],
  [
    object("a", 1),
    {
      ...object("existing", 2),
      existingCollection: collection,
      provenance: "existing",
    },
  ],
  [
    object("MÊME.jpg", 1),
    object("même-WATERMARKED_3.PNG", 2, "excluded"),
    object("même-ThumbNail.png", 3, "preview"),
  ],
  [
    object(".hidden", 1),
    object("A-Thumb.", 2),
    object("A-Cover.jpg", 3),
    object("preview_sample.psd", 4, "cover"),
  ],
  [
    object("a", 1),
    object("a-preview-", 2, "preview"),
    object("a-thumb_25", 3, "preview"),
    object("a-preview2", 4, "preview"),
    object("a-sample 2 3", 5, "preview"),
  ],
  [
    object("a-01", 1),
    object("A-01_THUMBNAIL3.jpg", 2),
    object("a-01-thumb.7.jpg", 3),
    object("sample", 4),
    object("sample-preview", 5),
  ],
  [
    object("ΣΟΣ.jpeg", 1),
    object("σος-sample", 2, "preview"),
    object("Foot", 3),
    object("Footsample", 4, "preview"),
  ],
];
for (const entry of [
  { intent: "new" },
  { intent: "work" },
  { intent: "collection" },
  { intent: "add", target: collection },
  { intent: "preview", target: unit },
  { intent: "announce", target: unit, returnPath: "/studio/content" },
]) {
  for (const objects of examples) await detail({ ...source, entry, objects });
}
const metadata = {
  titlePattern: "{title}",
  descriptionPattern: "{description}",
  shared: {
    tags: ["home"],
    matureClassification: ["sensitive"],
    noAi: true,
    displayResolution: null,
  },
  overrides: [
    { destination: "local", values: { isMature: false } },
    { destination: "a", accountId: "account", values: { allowComments: true } },
    { destination: "a", targetIds: ["album"], values: { addWatermark: false } },
  ],
};
const settings = {
  ...source.settings,
  metadata,
  structure: { collectionType: "volume", order: "intake", cover: "none" },
  visibility: "unlisted",
  announce: {
    ...source.settings.announce,
    mode: "after_publication",
    destinationIds: ["feed"],
    followUpDelayMs: 86400000,
    media: { mode: "cover", altText: "Blue sky", caption: "Dusk" },
  },
  publishDestinations: [
    {
      destination: "gallery",
      connectionId: "connection",
      targetId: "channel",
      representation: "preview",
      imageVariant: "share",
      required: true,
    },
  ],
};
const rich = {
  ...source,
  settings: {
    ...settings,
    offerId: "old",
    commerceOffer: { id: "price", environment: "sandbox" },
    releaseTime: {
      instant,
      localDateTime: "2026-02-02T12:00",
      timeZone: "Etc/UTC",
      offsetMinutes: 0,
    },
    announce: {
      ...settings.announce,
      timing: {
        mode: "at_time",
        civilTime: {
          timeZone: "Etc/UTC",
          instant,
          offsetMinutes: 0,
          localDateTime: "2026-02-02T12:00",
        },
      },
      template: {
        blocks: [{ id: "note", type: "paragraph", text: "Day" }],
        fields: { seriesName: "Private" },
        destinationOverrides: { feed: [] },
        destinationCustomizations: { feed: { order: ["note"] } },
      },
      followUp: {
        timing: {
          mode: "delay_after_parent",
          timeZone: "Etc/UTC",
          durationMs: 86400000,
          anchor: { mode: "corresponding_destination" },
        },
        media: { mode: "none" },
        destinationIds: ["feed"],
        latePolicy: { mode: "hold", maximumLatenessMs: 86400000 },
      },
    },
  },
  id: "rich",
  state: "completed",
  units: [unit],
  entry: { intent: "work", target: unit },
  objects: [
    {
      ...object("bridge", 1),
      existingWork: unit,
      result: unit,
      text: "Draft body",
      body: [{ type: "paragraph", blockId: "p", text: "Draft" }],
    },
  ],
  arrangement: "work",
  arrangementConfirmed: true,
  preset: { id: "gallery", name: "Layout", revision: 3 },
  hierarchy: { children: [collection], state: "applied" },
  releaseScope: { workIds: ["asset"], componentIds: ["building"] },
  changes: {
    id: "change",
    state: "applied",
    target: unit,
    orderedIds: ["b"],
    additions: ["b"],
    replacements: [{ previousId: "a", nextId: "b" }],
    primaryId: "b",
    componentMetadata: { b: { caption: "City", altText: "Bridge" } },
  },
  review: {
    id: "review",
    workflowRevision: 2,
    fingerprint: "digest",
    expiresAt: instant,
    action: "save",
    targets: [unit],
    blockers: [
      { code: "blocked", message: "Requires review", objectId: "image-1" },
    ],
  },
  previews: [
    {
      id: "preview",
      target: unit,
      revision: 1,
      offeringId: "offer",
      representationIds: ["preview"],
      previewCollectionId: "album",
      components: [
        {
          assetId: "a",
          sourceRevision: "3",
          recipe: { kind: "image", maxWidth: 1200, watermark: true },
        },
      ],
    },
  ],
};
await detail(rich);
await detail({ ...rich, state: "cancelled" });
const current = captureContentPreset({
  id: "gallery",
  creatorId,
  name: "Layout",
  revision: 12,
  isDefault: true,
  applicability: {
    arrangement: "collection",
    collectionType: "volume",
    previewOrigin: "existing",
    media: "any",
  },
  settings,
});
const archive = { ...current, id: "archive", archived: true, isDefault: false };
for (const size of [0, 1, 2, 13, 48]) {
  drafts = Array.from({ length: size }, (_, i) => ({
    ...(i % 2 ? source : rich),
    id: "draft-" + i,
    updatedAt: "2026-02-0" + (1 + (i % 3)) + "T12:00:00.000Z",
    state: [
      "draft",
      "completed",
      "cancelled",
      "needs_reconciliation",
      "accepted",
    ][i % 5],
  }));
  presets = [archive, current].slice(0, size);
  history = Array.from({ length: size }, (_, i) => ({
    ...(i % 4 ? current : archive),
    revision: i + 1,
  }));
  add(
    { command: "workflows", rows: drafts },
    { items: await service.list(creatorId) },
  );
  add(
    { command: "presets", rows: presets },
    { items: await service.presets(creatorId) },
  );
  for (const id of ["archive", "gallery", "unknown"])
    add(
      { command: "presets", id, rows: history },
      { items: await service.presetVersions(creatorId, id) },
    );
  add(
    { command: "export", rows: drafts, presets: history },
    await service.exportArchive(creatorId),
  );
}
drafts = [
  { ...rich, creatorId: "foreign" },
  source,
  { ...source, tenantId: "other" },
];
add(
  { command: "workflows", rows: drafts },
  { items: await service.list(creatorId) },
);
const output = execFileSync(
  "cargo",
  [
    "run",
    "--quiet",
    "--offline",
    "--locked",
    "--manifest-path",
    "rust/packages/content-workflows/Cargo.toml",
    "--example",
    "compare",
  ],
  {
    input: cases.map((v) => JSON.stringify(v)).join("\n") + "\n",
    encoding: "utf8",
    maxBuffer: 8 * 1024 * 1024,
  },
);
const actual = output
  .trim()
  .split("\n")
  .map((line) => JSON.parse(line));
assert.equal(actual.length, expected.length);
actual.forEach((row, i) =>
  assert.deepEqual(
    row,
    JSON.parse(JSON.stringify(expected[i])),
    "case " + i + ": " + JSON.stringify(cases[i]),
  ),
);
console.log(
  "Compared",
  actual.length,
  "content workflow, preset and archive fixtures.",
);
