// Synthetic fixtures only. The original service reads its own scoped records.
import assert from "node:assert/strict";
import { compareChildren } from "./content-workflow-save-parity.mjs";
import { execFileSync } from "node:child_process";
import {
  announcementDestinationKey,
  defaultContentPreparation,
  captureContentPreset,
  inferContentArrangement,
  suggestContentPairs,
} from "@ubeeq/core";
import { prepareSourceFileIntake } from "@ubeeq/runtime/retained-preparation-host";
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
// Older private transfers can lack display and editor progress fields.
// They must remain readable after restoration and on the next export.
for (const omitted of [
  ["title"],
  ["checkpoint"],
  ["title", "checkpoint", "arrangementConfirmed", "collectionType"],
]) {
  const restored = {
    ...source,
    entry: { intent: "add", target: unit },
    units: [unit],
    operationIds: [],
  };
  for (const name of omitted) delete restored[name];
  await detail(restored);
  add(
    { command: "workflows", rows: drafts },
    { items: await service.list(creatorId) },
  );
  add(
    { command: "export", rows: drafts, presets: [] },
    await service.exportArchive(creatorId),
  );
}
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
// Compare responses, the two durable records and replay without a draft.
const beforeCommands = cases.length;
const now = "2026-03-02T03:00:00.000Z";
const standard = { expectedRevision: 2, operationId: "save_1" };
const setup = (
  id = "layout",
  type = { arrangement: "work", media: "any" },
  isDefault = true,
) =>
  captureContentPreset({
    creatorId,
    name: "Layout",
    settings,
    revision: 4,
    isDefault,
    id,
    applicability: type,
  });
const general = setup(),
  image = setup("image", { arrangement: "work", media: "image" }),
  article = setup("article", { arrangement: "work", media: "article" }),
  prepared = setup("preview", {
    arrangement: "work",
    media: "image",
    previewOrigin: "uploaded_prepared",
  }),
  typed = setup("album", {
    arrangement: "collection",
    collectionType: "collection",
    media: "any",
  });
const solo = { ...source, objects: [object("City.png", 3)] };
const preview = {
  ...solo,
  objects: [
    ...solo.objects,
    {
      ...object("City-preview.png", 4, "preview"),
      provenance: "uploaded_prepared",
    },
  ],
};
async function edit(action, opts = {}, status = 200) {
  const {
    row = source,
    body = standard,
    presets = [general],
    works = {},
    targets = {},
    manager = true,
    receipt,
    id = row?.id ?? "draft",
    captureSetup,
    file,
    current,
    objectId,
    local = true,
    assets = {},
    checksum = "9".repeat(64),
  } = opts;
  let reads = 0;
  const intake = action === "object" || action === "complete";
  const saveDraft = action === "accept-save";
  const presetEdit = action === "capture" || action === "revise";
  const command = {
    command:
      action === "stage"
        ? "stage"
        : intake
          ? "object"
          : presetEdit
            ? "preset-edit"
            : "edit",
    ...(action === "stage" ? { local, current } : {}),
    ...(saveDraft ? { defaults: defaultContentPreparation() } : {}),
    ...(intake ? { file, current, checksum, objectId, assets } : {}),
    ...(presetEdit
      ? {
          presetId: "new",
          workId: row?.units.find((r) => r.kind === "work")?.id,
          setup: captureSetup,
        }
      : {}),
    action,
    body,
    presets,
    works,
    targets,
    manager,
    receipt,
    row: row ?? undefined,
    id,
    now,
  };
  const writes = {};
  let previousVersion;
  let depth = 0;
  const accepted = Symbol("stop after durable acceptance");
  const storage = {
    ...atomic,
    async run(operation) {
      depth++;
      try {
        const result = await operation();
        // Interrupt after the first outer transaction, before the
        // service assembles a single child. Exercise nested reads too.
        if (saveDraft && depth === 1 && result?.state === "accepted") {
          assert.deepEqual(result, (receipt ?? writes.receipt).result);
          assert.deepEqual(writes.operation, receipt ? undefined : result);
          throw accepted;
        }
        return result;
      } finally {
        depth--;
      }
    },
    get: async (k, key) => {
      if (k === "content-workflow:tenant:author:receipt") {
        assert.equal(key, body.operationId);
        return receipt;
      }
      assert.equal(k, "content-workflow:tenant:author:draft");
      assert.equal(key, action === "revise" ? body.patch.workflowId : id);
      return row?.id === key ? structuredClone(row) : undefined;
    },
    list: async (k) => {
      assert.equal(k, "content-workflow:tenant:author:preset");
      return structuredClone(presets);
    },
    put: async (k, key, value) => {
      const bucket = k.split(":").at(-1);
      assert.equal(k, "content-workflow:tenant:author:" + bucket);
      if (presetEdit && bucket === "preset-version") {
        assert.equal(previousVersion, undefined);
        assert.equal(key, value.id + ":" + value.revision);
        previousVersion = structuredClone(value);
        return;
      }
      if (presetEdit && bucket === "preset") {
        assert.equal(value.id, key);
        assert.deepEqual(value, previousVersion);
        (writes.versions ??= []).push(previousVersion);
        previousVersion = undefined;
        return;
      }
      assert.ok(
        bucket === "draft" ||
          bucket === "receipt" ||
          (saveDraft && bucket === "operation"),
      );
      assert.equal(key, bucket === "draft" ? id : body.operationId);
      assert.equal(writes[bucket], undefined);
      writes[bucket] = structuredClone(value);
    },
  };
  const lookup = (t, kind, k) => {
    assert.equal(t, tenantId);
    assert.ok(Object.hasOwn(targets[kind], k));
    return targets[kind][k];
  };
  const service = new ContentWorkflowService(
    {
      publicationAtomic: storage,
      getSourceFileById: async (k) => {
        assert.ok(intake);
        if (file) assert.equal(file.fileId, k);
        return reads++ && current !== undefined ? current : file;
      },
      getCanonicalAsset: async (t, k) => {
        assert.equal(t, tenantId);
        assert.ok(intake && Object.hasOwn(assets, k));
        return assets[k];
      },
      getCreatorCollection: async (t, k) => lookup(t, "collection", k)?.profile,
      listCollectionWorks: async (t, k) =>
        lookup(t, "collection", k).order.map((workId) => ({ workId })),
      getCreatorById: async (c) => ({ creatorId: c, status: "active" }),
      getWork: async (t, k) => {
        if (action === "refresh" || intake || saveDraft)
          return lookup(t, "work", k)?.profile;
        assert.equal(t, tenantId);
        assert.ok(Object.hasOwn(works, k));
        return works[k] && { ...works[k], workId: k, tenantId, creatorId };
      },
      listCanonicalAssetsByWork: async (t, k) => {
        if (action === "refresh")
          return lookup(t, "work", k).order.map((assetId) => ({ assetId }));
        assert.equal(t, tenantId);
        return (works[k].components ?? []).map((kind) => ({ kind }));
      },
    },
    { tenantId },
    {
      ...host,
      canManageCollections: (id) => id === creatorId && manager,
      defaultSettings: () => {
        assert.ok(saveDraft);
        return defaultContentPreparation();
      },
      inspectOriginal: async (source) => {
        assert.ok(file);
        assert.deepEqual(source, file);
        return checksum;
      },
      captureSetup: (work) => {
        assert.ok(captureSetup);
        assert.equal(work.workId, command.workId);
        return structuredClone(captureSetup);
      },
    },
    () => now,
  );
  // Exercise the real intake primitive. Fix only its host-generated
  // timestamp, keeping all normalized metadata and conditional file writes.
  const prepare = async (fileId) => {
    assert.equal(action, "stage");
    assert.equal(receipt, undefined);
    return prepareSourceFileIntake(
      {
        getWork: async (t, k) => lookup(t, "work", k)?.profile,
        commitSourceFile: async ({ file, expected, audit }) => {
          assert.equal(expected, null);
          assert.equal(file.fileId, fileId);
          assert.equal(audit.action, "source_file.upload.prepared");
          assert.equal(audit.detail.fileId, fileId);
          assert.equal(writes.file, undefined);
          writes.file = structuredClone(file);
        },
      },
      {
        tenantId,
        localMediaDirectory: local ? "fixture" : undefined,
        externalContentMaxBytes: 1024,
        privateOriginalsBucket: "isolated",
      },
      { ...body.upload, creatorId, fileId },
      { actorUserId: "editor", isAdmin: false },
      async () => assert.equal(local, false),
      {
        originalCreatorPrefix: (id, privateStorage) =>
          (privateStorage ? "private-originals/" : "") + id + "/originals/",
        file: (original) => ({ ...original, createdAt: now, updatedAt: now }),
      },
    );
  };
  let expected;
  try {
    const value = saveDraft
      ? await service.saveDraft(
          creatorId,
          id,
          body.expectedRevision,
          body.operationId,
        )
      : action === "patch"
        ? await service.revise(
            creatorId,
            id,
            body.expectedRevision,
            body.operationId,
            body.patch,
          )
        : action === "stage"
          ? await service.stageUpload(
              creatorId,
              id,
              body.expectedRevision,
              body.operationId,
              body.upload,
              prepare,
            )
          : action === "object"
            ? await service.addObject(
                creatorId,
                id,
                body.expectedRevision,
                body.operationId,
                body.object,
              )
            : action === "complete"
              ? await service.completeUpload(
                  creatorId,
                  id,
                  objectId,
                  body.expectedRevision,
                  body.operationId,
                )
              : action === "capture"
                ? await service.capturePreset(
                    creatorId,
                    id,
                    body.expectedRevision,
                    body.operationId,
                    body.preset,
                  )
                : action === "revise"
                  ? await service.revisePreset(
                      creatorId,
                      id,
                      body.expectedRevision,
                      body.operationId,
                      body.patch,
                    )
                  : action === "cancel"
                    ? await service.cancel(
                        creatorId,
                        id,
                        body.expectedRevision,
                        body.operationId,
                      )
                    : action === "refresh"
                      ? await service.refreshReferences(
                          creatorId,
                          id,
                          body.expectedRevision,
                          body.operationId,
                        )
                      : await service.applyPreset(
                          creatorId,
                          id,
                          body.expectedRevision,
                          body.operationId,
                          body.presetId,
                          body.expectedPresetRevision,
                        );
    if (action === "capture") command.presetId = value.id;
    expected = { body: value, status: 200, ...writes };
    if (receipt) {
      assert.deepEqual(writes, {});
    } else {
      assert.deepEqual(
        presetEdit ? writes.versions.at(-1) : writes.draft,
        action === "stage" ? value.draft : value,
      );
      assert.deepEqual(
        writes.receipt.result,
        saveDraft ? { state: "saved_incomplete", draft: value } : value,
      );
    }
  } catch (e) {
    if (e === accepted) {
      const { state, draft, id } = (receipt ?? writes.receipt).result;
      if (receipt) assert.deepEqual(writes, {});
      else assert.equal(writes.draft.state, "accepted");
      expected = { status: 200, body: { state, draft, id }, ...writes };
    } else {
      assert.ok(e.code && e.code !== "ERR_ASSERTION", e.stack);
      expected = {
        status: e.status ?? (e.code === "revision_conflict" ? 409 : 400),
        body: { code: e.code, message: e.message },
      };
      assert.deepEqual(writes, {});
    }
  }
  assert.equal(depth, 0);
  assert.equal(
    expected.status,
    status,
    [cases.length, action, id, expected.body.message].join(" "),
  );
  assert.equal(previousVersion, undefined);
  add(command, expected);
  return writes.receipt;
}
const closed = await edit("cancel", {
  row: {
    ...source,
    review: { id: "prev" },
    operationIds: Array.from({ length: 125 }, (_, i) => "op" + i),
  },
});
assert.equal(closed.result.operationIds.length, 100);
assert.ok(!closed.result.review);
await edit("cancel", { receipt: closed, row: null });
await edit(
  "cancel",
  { receipt: closed, body: { ...standard, expectedRevision: 3 } },
  409,
);
await edit("apply", { receipt: closed }, 409);
await edit("cancel", { row: null }, 404);
await edit("cancel", { id: "bad.id" }, 404);
for (const patch of [{ tenantId: "other" }, { creatorId: "other" }])
  await edit("cancel", { row: { ...source, ...patch } }, 404);
for (const state of ["cancelled", "accepted", "completed"])
  await edit("cancel", { row: { ...source, state } }, 409);
for (const operationId of ["", "bad.key", "x".repeat(101), null, 33])
  await edit("cancel", { body: { ...standard, operationId } }, 400);
for (const expectedRevision of [null, undefined, 0, "2", 9.5, 3])
  await edit("cancel", { body: { ...standard, expectedRevision } }, 409);
await edit("cancel", { row: { ...source, settings, objects: examples[2] } });
await edit(
  "cancel",
  { row: { ...source, objects: [...solo.objects, ...solo.objects] } },
  400,
);
await edit(
  "cancel",
  {
    row: {
      ...source,
      objects: [{ ...solo.objects[0], filename: "🌅".repeat(128) }],
    },
  },
  400,
);
await edit(
  "cancel",
  {
    row: {
      ...source,
      objects: [{ ...solo.objects[0], text: "🌅".repeat(46000) }],
    },
  },
  400,
);
await edit(
  "cancel",
  {
    row: {
      ...source,
      objects: [{ ...preview.objects[1], targets: ["image-4"] }],
    },
  },
  400,
);
for (const patch of [
  { access: "hidden" },
  { previewMaxWidth: 63 },
  { publishDestinations: [{}] },
  { commerce: {} },
  { structure: {} },
  { metadata: { ...metadata, shared: { bad: true } } },
  { metadata: { ...metadata, titlePattern: "{invalid}" } },
  { announce: { ...settings.announce, destinationIds: ["one", "one"] } },
  { visibility: "secret" },
  { offerId: "" },
]) {
  await edit(
    "cancel",
    { row: { ...source, settings: { ...settings, ...patch } } },
    400,
  );
}
const legacy = await edit("apply", {
  row: preview,
  presets: [general, prepared, image],
});
assert.equal(legacy.result.preset.id, "preview");
assert.equal(legacy.result.settings.preview, "uploaded");
await edit("apply", { receipt: legacy, row: null, presets: [] });
await edit(
  "apply",
  { receipt: legacy, body: { ...standard, presetId: null } },
  409,
);
await edit(
  "apply",
  { receipt: legacy, body: { ...standard, expectedPresetRevision: 4 } },
  409,
);
await edit("apply", { row: solo, presets: [image, general, prepared] });
await edit("apply", {
  row: solo,
  presets: [general, image],
  body: { ...standard, presetId: "layout" },
});
const reviewed = { ...standard, presetId: "layout", expectedPresetRevision: 4 };
const bound = await edit("reviewed", { body: reviewed });
await edit("apply", { body: reviewed, receipt: bound, row: null, presets: [] });
await edit(
  "reviewed",
  { body: { ...reviewed, expectedPresetRevision: 3 } },
  409,
);
for (const expectedPresetRevision of [null, "4", 4.5, -1, 0]) {
  await edit(
    "reviewed",
    { body: { ...standard, expectedPresetRevision } },
    400,
  );
}
await edit("apply", { presets: [] }, 409);
await edit("apply", { presets: [general, setup("other")] }, 400);
await edit(
  "apply",
  { presets: [{ ...general, archived: true }], body: reviewed },
  400,
);
await edit(
  "apply",
  { presets: [general], body: { ...standard, presetId: "missing" } },
  400,
);
await edit("apply", {
  presets: [image, article, general],
  row: { ...source, units: [unit] },
  works: { asset: null },
});
for (const work of [
  { kind: "article" },
  { kind: "gallery", components: [] },
  { kind: "gallery", components: ["image"] },
  { kind: "gallery", components: ["image", "video"] },
]) {
  await edit("apply", {
    presets: [image, article, general],
    row: { ...source, units: [unit] },
    works: { asset: work },
  });
}
const collectionUnit = {
  ...source,
  objects: [object("one", 1), object("two", 2)],
};
const chosen = await edit("apply", {
  row: collectionUnit,
  presets: [
    typed,
    setup("untyped", { arrangement: "collection", media: "image" }),
  ],
});
assert.equal(chosen.result.preset.id, "album");
await edit(
  "apply",
  { row: { ...collectionUnit, settings }, presets: [typed] },
  409,
);
await edit("apply", {
  presets: [setup("mixed", { arrangement: "work", media: "mixed" })],
  row: { ...source, units: [unit, { ...unit, id: "other" }] },
  works: { asset: { kind: "audio" }, other: { kind: "article" } },
});

// Every location gets the same new revision. The editor may submit only
// the operation identity and expected draft revision.
const targetWork = (patch = {}, order = ["a", "b", "a"]) => ({
  profile: { workId: "asset", creatorId, tenantId, revision: 11, ...patch },
  order,
});
const targetVolume = (patch = {}, order = ["three", "two", "three"]) => ({
  profile: {
    collectionId: "book",
    creatorId,
    tenantId,
    revision: 17,
    ...patch,
  },
  order,
});
const targets = {
  work: { asset: targetWork() },
  collection: { book: targetVolume() },
};
const refreshable = {
  ...source,
  units: [unit, collection, unit],
  hierarchy: rich.hierarchy,
  entry: { intent: "work", target: unit },
  review: rich.review,
  previews: rich.previews,
  changes: { ...rich.changes, additions: ["b", "c", "c"] },
  objects: [
    {
      ...object("linked", 81),
      provenance: "existing",
      existingWork: unit,
      result: unit,
    },
    {
      ...object("book", 82),
      provenance: "existing",
      existingCollection: collection,
    },
  ],
};
const refreshed = await edit("refresh", {
  row: refreshable,
  targets,
  body: {
    ...standard,
    orderedIds: ["forged"],
    presetId: "wrong",
    expectedPresetRevision: -1,
  },
});
assert.deepEqual(refreshed.result.changes.orderedIds, ["a", "b", "c"]);
assert.equal(refreshed.result.objects[1].existingCollection.revision, 17);
assert.equal(refreshed.result.previews[0].target.revision, 11);
assert.equal(refreshed.result.previews[0].components[0].sourceRevision, "3");
assert.ok(
  !refreshed.result.review && !refreshed.result.previews[0].representationIds,
);
await edit("refresh", { row: null, receipt: refreshed });
await edit("refresh", { row: null, receipt: closed }, 409);
await edit("cancel", { receipt: refreshed }, 409);
await edit("refresh", { row: null }, 404);
await edit("refresh", { row: { ...source, state: "completed" } }, 409);
await edit(
  "refresh",
  { row: refreshable, body: { ...standard, expectedRevision: 0 } },
  409,
);
await edit("refresh", { row: refreshable, manager: false, targets }, 403);
await edit("refresh", { row: source, manager: false });
const children = await edit("refresh", {
  row: {
    ...refreshable,
    changes: {
      ...refreshable.changes,
      target: collection,
      additions: ["three", "last"],
    },
  },
  targets,
});
assert.deepEqual(children.result.changes.orderedIds, ["three", "two", "last"]);
const workRefresh = { ...source, entry: { intent: "work", target: unit } };
for (const [patch, status] of [
  [{}, 200],
  [{ revision: 0 }, 200],
  [{ revision: null }, 200],
  [{ revision: undefined }, 200],
  [{ revision: -1 }, 400],
  [{ revision: 1.2 }, 400],
  [{ revision: "3" }, 400],
  [{ revision: Number.MAX_SAFE_INTEGER + 1 }, 400],
  [{ tenantId: "other" }, 404],
  [{ creatorId: "other" }, 404],
  [{ deletedAt: now }, 404],
  [{ archivedAt: now }, 404],
  [{ status: "archived" }, 404],
  [{ status: "deleted" }, 404],
  [{ managementState: "archived" }, 404],
]) {
  await edit(
    "refresh",
    {
      row: workRefresh,
      manager: false,
      targets: { work: { asset: targetWork(patch) } },
    },
    status,
  );
}
await edit(
  "refresh",
  { row: workRefresh, targets: { work: { asset: null } } },
  404,
);
for (const [patch, status] of [
  [{}, 200],
  [{ revision: 0 }, 200],
  [{ creatorId: "other" }, 404],
  [{ managementState: "archived" }, 404],
]) {
  await edit(
    "refresh",
    {
      row: { ...source, hierarchy: rich.hierarchy },
      targets: { collection: { book: targetVolume(patch) } },
    },
    status,
  );
}
await edit(
  "refresh",
  {
    row: { ...source, hierarchy: rich.hierarchy },
    targets: { collection: { book: null } },
  },
  404,
);

console.log(
  "Compared",
  cases.length - beforeCommands,
  "draft commands including saved data and receipts.",
);
const beforePresets = cases.length;
const saved = { ...solo, arrangement: "work", units: [unit], settings };
const originalDefault = setup("other", image.applicability);
const catalogue = [general, image, article, prepared, typed, originalDefault];
const captureBody = {
  ...standard,
  preset: { name: "  My layout \ufeff", isDefault: true },
};
const save = (extra = {}, status = 200) =>
  edit(
    "capture",
    { row: saved, body: captureBody, presets: catalogue, ...extra },
    status,
  );
const captured = await save();
assert.deepEqual(
  expected.at(-1).versions.map((v) => [v.id, v.revision, v.isDefault]),
  [
    ["image", 5, false],
    ["other", 5, false],
    [captured.result.id, 1, true],
  ],
);
await save({ row: null, receipt: captured, presets: [] });
await save(
  { receipt: captured, body: { ...captureBody, preset: { name: "Other" } } },
  409,
);
const timed = structuredClone(rich);
for (const civil of [
  timed.settings.releaseTime,
  timed.settings.announce.timing.civilTime,
])
  civil.localDateTime += ":00";
await save({ row: timed });
const complex = structuredClone(timed);
const bulletin = complex.settings.announce;
const managed = {
  mode: "managed_previews",
  assets: [{ assetId: "old-media", altText: "Sunset" }],
};
bulletin.media = managed;
bulletin.followUp.media = managed;
bulletin.followUp.timing = {
  ...bulletin.timing,
  anchor: {
    mode: "parent_destination",
    destinationKey: announcementDestinationKey({
      provider: "validation",
      accountId: "feed",
      connectionId: "feed",
      targetId: "feed",
      postType: "announcement",
    }),
  },
};
bulletin.followUpDelayMs = 3600000;
const grouped = {
  id: "links",
  type: "paragraph",
  text: "Links",
  linkGroup: {
    heading: "Read",
    links: [
      {
        id: "current",
        source: { kind: "primary" },
        label: "Read this",
        required: true,
      },
      {
        id: "more",
        source: { kind: "publication", destinationKey: "feed" },
        label: "Details",
        appearance: "label",
        showCount: true,
        countUnit: "pages",
      },
    ],
  },
};
const note = { id: "note", type: "paragraph", text: "New" };
bulletin.template.blocks.push(grouped);
bulletin.template.presentation = { title: "automatic", discord: "message" };
bulletin.template.platformCustomizations = {
  feed: {
    order: ["links", "note"],
    blockOverrides: { note, links: null },
    presentation: { title: "body" },
  },
};
bulletin.followUp.template = {
  blocks: [note],
  destinationOverrides: { feed: [grouped] },
};
const richPreset = await save({ row: complex });
const reusable = richPreset.result.settings;
for (const key of ["releaseTime", "offerId", "commerceOffer"])
  assert.equal(Object.hasOwn(reusable, key), false);
for (const m of [reusable.announce, reusable.announce.followUp]) {
  assert.deepEqual(m.media, { mode: "none" });
  assert.equal(m.mediaRequirement, "select_managed_previews");
}
assert.equal(reusable.announce.timing.mode, "after_publication");
assert.equal(reusable.announce.followUp.timing.durationMs, 3600000);
await save({ row: null, id: complex.id, receipt: richPreset, presets: [] });
const altered = (patch) => {
  const next = structuredClone(complex);
  patch(next.settings.announce);
  return next;
};
await save({
  row: altered((a) => {
    delete a.followUpDelayMs;
  }),
});
for (const patch of [
  (a) => (a.template.fields.seriesName = "https://example.test"),
  (a) =>
    (a.template.platformCustomizations.feed.blockOverrides.note.text =
      "See hTtp://example.test"),
  (a) =>
    (a.followUp.template.destinationOverrides.feed[0].linkGroup.links[1].source.collectionId =
      "subject"),
  (a) =>
    (a.template.blocks[1].linkGroup.links[0].source = {
      kind: "url",
      url: "https://example.test/view",
    }),
  (a) => (a.template.blocks[0].assetId = "file"),
])
  await save({ row: altered(patch) }, 400);

const linked = {
  ...source,
  arrangement: "work",
  units: [unit],
  entry: { intent: "work", target: unit },
};
const workSetup = {
  profile: {
    shared: metadata.shared,
    overrides: [
      ...metadata.overrides,
      {
        publicationId: "ignore",
        destination: "published",
        values: { isMature: true },
      },
    ],
  },
  publicationSettings: [
    {
      destination: "gallery",
      accountId: "public",
      galleries: ["a", "b"],
      values: { noAi: true },
    },
    { destination: "local", values: { allowComments: true } },
  ],
};
for (const components of [[], ["image"], ["video", "image"]]) {
  const derived = await save({
    row: linked,
    works: { asset: { kind: "gallery", components } },
    captureSetup: workSetup,
  });
  assert.equal(derived.result.settings.metadata.overrides.length, 5);
}
await save({ row: linked, works: { asset: null } });
await save({
  row: { ...linked, objects: solo.objects },
  works: { asset: { kind: "article" } },
  captureSetup: workSetup,
});
await save({
  row: {
    ...saved,
    objects: [...solo.objects, { ...object("story", 2), media: "article" }],
    arrangementConfirmed: true,
  },
});
await save({
  row: {
    ...linked,
    arrangement: "collection",
    units: [collection],
    entry: { intent: "collection", target: collection },
  },
});
await save({
  row: { ...saved, arrangement: "collection", collectionType: "gallery" },
});
await save({
  body: { ...standard, preset: { name: "🟢".repeat(40), isDefault: 1 } },
});
for (const name of [42, "\ufeff  ", "🟢".repeat(41)])
  await save({ body: { ...standard, preset: { name } } }, 400);
await save({ row: null }, 404);
await save({ body: { ...captureBody, expectedRevision: 1 } }, 409);
await save({ body: { ...captureBody, operationId: "bad id" } }, 400);
for (const patch of [
  { units: [] },
  { objects: [] },
  { title: "  " },
  { objects: [{ ...solo.objects[0], state: "processing" }] },
  { objects: preview.objects },
  { settings: { ...settings, preview: "uploaded" } },
  {
    settings: {
      ...settings,
      announce: {
        ...settings.announce,
        mediaRequirement: "select_managed_previews",
      },
    },
  },
  {
    settings: altered(
      (a) => (a.followUp.media = { mode: "managed_previews", assets: [] }),
    ).settings,
  },
])
  await save({ row: { ...saved, ...patch } }, 409);

const revision = { ...standard, expectedRevision: 4 };
const revise = (patch, extra = {}, status = 200) =>
  edit(
    "revise",
    {
      row: saved,
      id: "image",
      body: { ...revision, patch },
      presets: catalogue,
      ...extra,
    },
    status,
  );
const promoted = await revise({ name: "Second", isDefault: true });
await revise(
  { name: "Second", isDefault: true },
  { receipt: promoted, row: null, presets: [] },
);
await revise({ name: "Other" }, { receipt: promoted, row: null }, 409);
await revise({ name: null });
await revise({ archived: true, isDefault: true });
await revise({ isDefault: false });
await revise(
  { archived: false, isDefault: true },
  {
    presets: [{ ...image, archived: true, isDefault: false }, originalDefault],
  },
);
const fresh = { workflowId: "rich", workflowRevision: 2 };
await revise(fresh, { row: timed });
await revise(fresh, { row: complex });
await revise(fresh, { row: complex, id: "album" }, 409);
await revise({ ...fresh, workflowRevision: 1 }, { row: complex }, 409);
await revise(fresh, { row: null }, 404);
await revise(fresh, { row: { ...rich, units: [] } }, 409);
await revise({}, { presets: [] }, 409);
await revise({}, { body: { ...standard, patch: {} } }, 409);
for (const patch of [
  undefined,
  null,
  { settings },
  { archived: "true" },
  { isDefault: 1 },
  { name: " " },
])
  await revise(patch, {}, 400);
console.log(
  "Compared",
  cases.length - beforePresets,
  "preset commands, versions and receipts.",
);
const beforeBegin = cases.length;
async function start(entry, options = {}, status = 200) {
  const input = {
    command: "begin",
    actor: "editor",
    now,
    manager: true,
    settings: defaultContentPreparation(),
    draftId: "unused",
    order: [],
    members: [],
    assets: [],
    catalogue: [],
    previous: [],
    body: { operationId: "start_1", entry },
    ...options,
  };
  const {
    body,
    actor,
    profile,
    previous,
    receipt,
    order,
    assets,
    catalogue,
    members,
    settings,
    creatorInitial,
    initial,
    manager,
    discovery,
  } = input;
  const draftKey = "content-workflow:tenant:author:draft";
  const receiptKey = "content-workflow:tenant:author:receipt";
  const writes = {};
  const storage = {
    ...atomic,
    get: async (k, id) => {
      if (k === receiptKey) {
        assert.equal(id, body.operationId);
        return receipt;
      }
      assert.equal(k, draftKey);
      return structuredClone(previous.find((d) => d.id === id));
    },
    list: async (k) => {
      assert.equal(k, draftKey);
      return structuredClone(previous);
    },
    put: async (k, id, value) => {
      if (k === draftKey) {
        assert.equal(id, value.id);
        assert.match(id, /^[a-f0-9-]{36}$/);
        assert.equal(writes.draft, undefined);
        writes.draft = structuredClone(value);
        input.draftId = id;
      } else {
        assert.equal(k, receiptKey);
        assert.equal(id, body.operationId);
        assert.deepEqual(writes.draft, value.result);
        assert.equal(writes.receipt, undefined);
        writes.receipt = structuredClone(value);
      }
    },
  };
  const matched = (tenant, id) => {
    assert.equal(tenant, tenantId);
    assert.equal(id, entry.target.id);
    return profile;
  };
  const service = new ContentWorkflowService(
    {
      publicationAtomic: storage,
      getCreatorById: async (id) => ({ creatorId: id, status: "active" }),
      getWork: async (t, id) => {
        if (entry.target.kind === "work") return matched(t, id);
        assert.equal(t, tenantId);
        return members.find((w) => w.workId === id);
      },
      getCreatorCollection: async (...args) => matched(...args),
      listCollectionWorks: async (...args) => {
        matched(...args);
        return order.map((workId) => ({ workId }));
      },
      listCanonicalAssetsByWork: async (...args) => {
        matched(...args);
        return assets;
      },
      getWorkDiscoveryParticipation: async (...args) => {
        matched(...args);
        return discovery === undefined
          ? undefined
          : { state: discovery ? "opted_in" : "opted_out" };
      },
      listCreatorCollections: async (t, c) => {
        assert.deepEqual([t, c], [tenantId, creatorId]);
        return catalogue;
      },
      getAnnouncementOrchestration: async (scope, kind, id) => {
        assert.deepEqual(scope, { tenantId, creatorId });
        assert.equal(kind, "preferences");
        if (id === "creator")
          return creatorInitial
            ? {
                value: { settings: { initial: { behaviour: creatorInitial } } },
              }
            : null;
        assert.equal(id, "collection:" + entry.target.id);
        return initial
          ? { value: { patch: { initial: { behaviour: initial } } } }
          : null;
      },
    },
    { tenantId },
    {
      ...host,
      canManageCollections: (id) => id === creatorId && manager,
      defaultSettings: () => structuredClone(settings),
      resolvedCollectionMembers: async (t, collection) => {
        assert.equal(t, tenantId);
        assert.deepEqual(collection, profile);
        return members.map((w) => ({ workId: w.workId }));
      },
    },
    () => now,
  );
  let result;
  try {
    const draft = await service.begin(
      creatorId,
      actor,
      body.operationId,
      body.entry,
    );
    if (receipt) assert.deepEqual(writes, {});
    else {
      assert.deepEqual(writes.draft, draft);
      assert.deepEqual(writes.receipt.result, draft);
    }
    result = { status: 200, body: draft, ...writes };
  } catch (e) {
    assert.ok(e.code && e.code !== "ERR_ASSERTION", e.stack);
    assert.deepEqual(writes, {});
    result = {
      status: e.status ?? (e.code === "revision_conflict" ? 409 : 400),
      body: { code: e.code, message: e.message },
    };
  }
  assert.equal(
    result.status,
    status,
    [cases.length, entry?.intent, result.body.message].join(" "),
  );
  add(input, result);
  return writes.receipt;
}
for (const intent of ["new", "work", "collection"]) {
  const entry = { intent, returnPath: "/studio/content?from=reader" };
  const receipt = await start(entry);
  assert.equal(receipt.result.arrangementConfirmed, intent !== "new");
  await start(entry, { receipt });
  await start(entry, { receipt, actor: "another" }, 409);
}
for (const entry of [
  null,
  {},
  { intent: "story" },
  { intent: "add" },
  { intent: "announce" },
  { intent: "preview" },
  { intent: "new", returnPath: "//outside" },
  { intent: "work", returnPath: "/studio/bad\\path" },
  { intent: "new", returnPath: "/studio/" + "🚀".repeat(997) },
])
  await start(entry, {}, 400);
await start({ intent: "new", returnPath: "/studio/" + "🚀".repeat(996) });
await start(
  { intent: "new" },
  { body: { entry: { intent: "new" }, operationId: "bad/key" } },
  400,
);
await start({ intent: "collection" }, { manager: false }, 403);
for (const patch of [
  { revision: -1 },
  { revision: 1.5 },
  { revision: undefined },
  { kind: "file" },
  { id: "bad/id" },
]) {
  await start({ intent: "work", target: { ...unit, ...patch } }, {}, 400);
}
const workStart = { intent: "add", target: unit };
const baseWork = {
  tenantId,
  creatorId,
  workId: unit.id,
  revision: unit.revision,
  primaryAssetId: "b",
  title: "River",
};
const workInput = {
  profile: baseWork,
  manager: false,
  assets: [
    { assetId: "b", attachment: { caption: "First", altText: "A bridge" } },
    { assetId: "a", attachment: {} },
  ],
};
for (const patch of [
  { creatorId: "somebody" },
  { tenantId: "elsewhere" },
  { status: "deleted" },
  { status: "archived" },
  { deletedAt: now },
  { archivedAt: now },
  { managementState: "archived" },
]) {
  await start(workStart, { profile: { ...baseWork, ...patch } }, 404);
}
await start(workStart, {}, 404);
await start(workStart, { profile: { ...baseWork, revision: 8 } }, 409);
const started = await start(workStart, workInput);
assert.deepEqual(started.result.changes.orderedIds, ["b", "a"]);
assert.equal(started.result.changes.componentMetadata.a.altText, "");
await start(workStart, { receipt: started });
await start({ ...workStart, intent: "preview" }, { receipt: started }, 409);
const last = { ...timed, id: "last", updatedAt: "2026-02-20T12:00:00.000Z" };
const others = [
  { ...timed, id: "unfinished", state: "draft", updatedAt: now },
  { ...timed, id: "unrelated", units: [collection], updatedAt: now },
  { ...timed, id: "old", settings: source.settings },
  last,
  { ...last, id: "tie", settings: source.settings },
];
for (const intent of ["new", "work", "preview", "announce"]) {
  const captured = await start(
    { intent, target: unit },
    { ...workInput, discovery: true, creatorInitial: "off", previous: others },
  );
  const row = captured.result;
  assert.equal(row.settings.discovery, true);
  assert.equal(row.settings.announce.mode, "off");
  assert.equal(row.settings.releaseTime, undefined);
  assert.deepEqual(row.previews, timed.previews);
  assert.deepEqual(row.preset, timed.preset);
  if (intent === "preview") assert.equal(row.settings.preview, "uploaded");
}
await start(workStart, {
  ...workInput,
  discovery: false,
  settings: { ...settings, discovery: true },
});
const bookEntry = { intent: "announce", target: collection };
const bookStart = {
  profile: {
    tenantId,
    creatorId,
    collectionId: collection.id,
    title: "Series",
    type: "series",
  },
  order: ["two", "one"],
  members: ["one", "two", "from-child"].map((workId, i) => ({
    tenantId,
    creatorId,
    workId,
    revision: i + 1,
  })),
  catalogue: [
    { tenantId, creatorId, collectionId: "other", volumeIds: ["elsewhere"] },
    { tenantId, creatorId, collectionId: "beta", volumeIds: ["book"] },
    {
      tenantId,
      creatorId,
      collectionId: "alpha",
      revision: 16,
      volumeIds: ["other", "book"],
    },
  ],
  settings,
};
await start(bookEntry, { manager: false }, 403);
await start(bookEntry, {}, 404);
await start(
  bookEntry,
  { ...bookStart, profile: { ...bookStart.profile, revision: 1 } },
  409,
);
const volumeStart = await start(bookEntry, {
  ...bookStart,
  creatorInitial: "off",
  initial: "draft",
});
assert.deepEqual(
  volumeStart.result.units.map((u) => u.id),
  ["book", "one", "two", "from-child"],
);
assert.deepEqual(volumeStart.result.changes.orderedIds, bookStart.order);
assert.deepEqual(
  volumeStart.result.hierarchy.children.map((c) => c.id),
  ["beta", "alpha"],
);
assert.equal(volumeStart.result.settings.announce.mode, "after_publication");
await start(bookEntry, { receipt: volumeStart });
for (const prefs of [
  { initial: "off" },
  { creatorInitial: "off" },
  { initial: "off", creatorInitial: "automatic" },
]) {
  const next = await start(bookEntry, { ...bookStart, ...prefs });
  assert.equal(next.result.settings.announce.mode, "off");
}
console.log(
  "Compared",
  cases.length - beforeBegin,
  "workflow starts, receipts and persisted drafts.",
);

async function compareObjectIntake() {
  // Object intake uses actual command receipts and complete persisted drafts.
  const article = {
    media: "article",
    text: "A winter morning",
    title: "Notes.v1",
    body: [
      null,
      { type: "hidden", assetId: "ignored" },
      {
        type: " section ",
        children: [
          { type: "heading", level: 7.8, text: "Heading", blockId: " fixed " },
          {
            type: "image",
            assetId: " illustration ",
            fileId: " page ",
            data: { fit: "contain" },
          },
          {
            type: "file",
            mediaId: "illustration",
            assetId: "ignored",
            payload: { a: 1 },
            data: { b: 2 },
            caption: "ok",
            blocks: [],
          },
          { type: "paragraph", text: "line" },
          { type: "link", url: "/local", label: "Home" },
        ],
      },
    ],
  };
  const illustration = { tenantId, creatorId, assetId: "illustration" };
  const withAsset = { assets: { illustration } };
  const appendObject = (object, options = {}, status = 200) =>
    edit("object", { body: { ...standard, object }, ...options }, status);
  const authoredReceipt = await appendObject(article, withAsset);
  await appendObject(article, { receipt: authoredReceipt, row: null });
  await appendObject(
    { ...article, title: "Changed" },
    { receipt: authoredReceipt },
    409,
  );
  for (const asset of [
    null,
    { ...illustration, creatorId: "other" },
    { ...illustration, deletedAt: now },
  ]) {
    await appendObject(article, { assets: { illustration: asset } }, 400);
  }
  for (const bad of [
    {},
    { media: "video", text: "video" },
    { media: "article", text: "\ufeff   \t" },
    { media: "literature", text: "x".repeat(100001) },
    { media: "article", text: "first", title: "a".repeat(256) },
  ]) {
    await appendObject(bad, {}, 400);
  }
  const emptyDraft = { ...source, title: "", review: { id: "old" } };
  for (const body of [
    undefined,
    null,
    [],
    {},
    [
      {
        type: "paragraph",
        level: -2,
        text: "a".repeat(20205),
        title: "b".repeat(301),
        author: "F".repeat(220),
        quote: "q".repeat(4010),
        url: "/".repeat(2049),
        caption: "x".repeat(2070),
        mimeType: "a".repeat(256),
        label: "c".repeat(400),
      },
    ],
  ]) {
    await appendObject(
      { media: "literature", text: "Draft", body },
      { row: emptyDraft },
    );
  }
  const objectTargets = {
    work: {
      asset: targetWork({ revision: 7, title: "Tree.png", kind: "image" }),
    },
    collection: { book: targetVolume({ revision: 0, title: "Archive" }) },
  };
  const fromProfile = { row: emptyDraft, targets: objectTargets };
  const attached = await appendObject({ work: unit }, fromProfile);
  await appendObject({ work: unit }, { receipt: attached, row: null });
  await appendObject({ work: { ...unit, revision: 4 } }, fromProfile, 409);
  await appendObject({ work: { ...unit, revision: -1 } }, fromProfile, 400);
  await appendObject({ work: collection }, fromProfile, 400);
  for (const patch of [
    { deletedAt: now },
    { archivedAt: now },
    { status: "deleted" },
    { creatorId: "other" },
    { tenantId: "else" },
    { managementState: "archived" },
  ]) {
    await appendObject(
      { work: unit },
      { targets: { work: { asset: targetWork(patch) } } },
      404,
    );
  }
  await appendObject({ collection }, fromProfile);
  await appendObject(
    { collection },
    { ...fromProfile, row: { ...source, entry: { intent: "work" } } },
  );
  await appendObject(
    { collection },
    {
      ...fromProfile,
      row: { ...source, hierarchy: { children: [collection], state: "draft" } },
    },
    400,
  );
  await appendObject({ collection }, { manager: false }, 403);
  await appendObject({ collection: unit }, {}, 400);
  await appendObject({ collection }, { row: workRefresh }, 400);
  await appendObject(
    { work: unit },
    { row: { ...source, state: "cancelled" } },
    409,
  );
  await appendObject({ work: unit }, { row: null }, 404);
  const originalFile = {
    fileId: "source",
    creatorId,
    uploadState: "ready",
    sourceKind: "image",
    originalFilename: "Spring.light.png",
    sizeBytes: 4,
  };
  const selectFile = {
    sourceFileId: "source",
    checksum: "user-supplied",
    work: unit,
  };
  const attachFile = { row: emptyDraft, file: originalFile };
  const uploaded = await appendObject(selectFile, attachFile);
  await appendObject(selectFile, { ...attachFile, receipt: uploaded });
  for (const sourceKind of ["audio", "video", "document", "other"]) {
    await appendObject(
      { ...selectFile, title: "Original.pdf" },
      {
        ...attachFile,
        file: { ...originalFile, sourceKind, originalFilename: "" },
      },
    );
  }
  const stagedObject = {
    ...uploaded.result.objects[0],
    id: "pending",
    state: "pending",
    role: "preview",
    provenance: "uploaded_prepared",
    targets: ["work-id"],
  };
  delete stagedObject.checksum;
  const completeInput = {
    ...attachFile,
    body: {
      ...standard,
      operationId: "done",
      checksum: "ignored",
      sourceFileId: "other",
    },
    row: { ...source, objects: [stagedObject] },
    objectId: "pending",
  };
  const completed = await edit("complete", completeInput);
  await edit("complete", {
    ...completeInput,
    row: completed.result,
    receipt: completed,
  });
  await edit("complete", { ...completeInput, objectId: "else" }, 409);
  await edit("complete", { ...completeInput, row: null }, 404);
  for (const file of [
    undefined,
    { ...originalFile, restricted: true },
    { ...originalFile, creatorId: "else" },
    { ...originalFile, uploadState: "pending" },
  ]) {
    await appendObject(selectFile, { ...attachFile, file }, 400);
    await edit("complete", { ...completeInput, file }, 409);
  }
  const alteredFile = { ...originalFile, originalFilename: "different.png" };
  await appendObject(selectFile, { ...attachFile, current: alteredFile }, 409);
  await edit("complete", { ...completeInput, current: alteredFile }, 409);
  await edit("object", {
    row: attached.result,
    body: {
      expectedRevision: attached.result.revision,
      operationId: "second",
      object: { media: "article", text: "Next" },
    },
  });
}
const beforeIntake = cases.length;
await compareObjectIntake();
console.log(
  "Compared",
  cases.length - beforeIntake,
  "object intake commands, receipts and persisted drafts.",
);

async function compareStagedUploads() {
  const before = cases.length;
  const row = { ...source, title: "", review: { id: "prior" } };
  const file = {
    originalFilename: "  My.file.PNG ",
    sizeBytes: 1024,
    mimeType: " image/png ",
    checksumSha256: "f".repeat(64),
    creatorId: "untrusted",
    fileId: "untrusted",
    storageKey: "untrusted",
  };
  const stage = (upload, options = {}, status = 200) =>
    edit("stage", { row, body: { ...standard, upload }, ...options }, status);
  const receipt = await stage(file);
  assert.equal(receipt.result.draft.title, "My.file");
  assert.equal(receipt.result.file.originalFilename, "My.file.PNG");
  assert.equal(receipt.result.file.creatorId, creatorId);
  assert.match(receipt.result.file.fileId, /^[0-9a-f]{40}$/);
  await stage(file, { receipt, row: null, current: receipt.result.file });
  await stage(
    { ...file, originalFilename: "other" },
    { receipt, current: receipt.result.file },
    409,
  );
  for (const mimeType of [
    "application/pdf",
    "text/plain",
    "audio/mpeg",
    "video/webm",
    "application/zip",
    undefined,
    "IMAGE/PNG",
  ]) {
    await stage({ ...file, mimeType, checksumSha256: undefined });
  }
  await stage({ ...file, sizeBytes: 5 * 1024 ** 3 }, { local: false });
  await stage({ ...file, sizeBytes: 5 * 1024 ** 3 + 1 }, { local: false }, 400);
  for (const bad of [
    { sizeBytes: 1.5 },
    { sizeBytes: 1025 },
    { sizeBytes: 0 },
    { sizeBytes: "10" },
    { mimeType: "image" },
    { mimeType: "image/png; charset=UTF-8" },
    { originalFilename: "a\nb" },
    { originalFilename: "a".repeat(256) },
    { originalFilename: " \ufeff" },
    { checksumSha256: null },
    { checksumSha256: "A".repeat(64) },
  ]) {
    await stage({ ...file, ...bad }, {}, 400);
  }
  await stage(file, { row: null }, 404);
  await stage(file, { row: { ...row, state: "completed" } }, 409);
  await stage(file, {
    row: { ...row, entry: { intent: "preview", target: unit } },
  });
  await stage(file, { row: { ...row, entry: { intent: "preview" } } });
  const linked = { ...file, publishingWorkId: "asset" };
  await stage(linked, { targets });
  for (const profile of [
    null,
    { ...targetWork().profile, deletedAt: now },
    { ...targetWork().profile, archivedAt: now },
    { ...targetWork().profile, creatorId: "someone" },
  ]) {
    await stage(linked, { targets: { work: { asset: { profile } } } }, 400);
  }
  console.log(
    "Compared",
    cases.length - before,
    "staged uploads, normalized files, drafts and receipts.",
  );
}
await compareStagedUploads();
async function compareDraftRevisions() {
  const before = cases.length;
  const images = [
    object("Park.png", 1),
    { ...object("Trees.jpg", 2), sourceFileId: "source-2" },
  ];
  const pair = { ...source, objects: images, review: { id: "prior" } };
  const revise = (patch, row = pair, status = 200, options = {}) =>
    edit("patch", { row, body: { ...standard, patch }, ...options }, status);
  const first = {
    title: "City Park",
    arrangement: "collection",
    arrangementConfirmed: true,
    checkpoint: "preview",
    settings: { ...source.settings, access: "free" },
    classifications: [{ id: "image-2", role: "preview", targets: ["image-1"] }],
    objectOrder: ["image-2", "image-1"],
  };
  const receipt = await revise(first);
  assert.equal(receipt.result.objects[0].provenance, "uploaded_prepared");
  assert.equal(receipt.result.review, undefined);
  await revise(first, null, 200, { receipt });
  await revise({ ...first, title: "Other" }, source, 409, { receipt });
  await revise(first, pair, 403, { manager: false });
  await revise(first, null, 404);
  await revise(first, { ...pair, state: "accepted" }, 409);
  await revise({}, source);
  await revise({ title: "" }, source, 200, { manager: false });
  await revise({ title: "🌳".repeat(150) });
  for (const value of [
    "content",
    "organize",
    "access",
    "preview",
    "publish",
    "announce",
    "review",
  ]) {
    await revise({ checkpoint: value });
  }
  for (const arrangement of ["separate_works", "work", "collection"]) {
    await revise({ arrangement, arrangementConfirmed: true });
    await revise({ arrangement }, solo);
  }
  const change = (id, role, targets = []) => ({ id, role, targets });
  for (const role of [
    "preview",
    "cover",
    "attachment",
    "original",
    "excluded",
  ]) {
    await revise({ classifications: [change("image-2", role, ["image-1"])] });
  }
  const targeted = {
    ...pair,
    entry: { intent: "add", target: unit },
    arrangement: "work",
  };
  await revise({ arrangement: "collection" }, targeted, 400);
  await revise(
    { classifications: [change("image-2", "cover", [unit.id])] },
    targeted,
  );
  await revise(
    { classifications: [change("image-2", "cover", [unit.id])] },
    { ...pair, units: [unit] },
  );
  await revise({ arrangement: "work" }, { ...targeted, units: [unit] });
  await revise(
    { arrangement: "collection" },
    { ...targeted, units: [unit] },
    409,
  );
  await revise(
    { classifications: [change("image-1", "excluded")] },
    { ...pair, objects: [{ ...images[0], result: unit }, images[1]] },
    409,
  );
  const collectionItem = {
    ...images[0],
    provenance: "existing",
    existingCollection: collection,
  };
  const child = { id: "child", revision: 4, kind: "collection" };
  const grouped = {
    ...pair,
    objects: [collectionItem, images[1]],
    hierarchy: { state: "saved", children: [child] },
  };
  for (const ids of [
    [child.id],
    [],
    [collection.id],
    [collection.id, child.id],
  ]) {
    await revise({ childCollectionIds: ids }, grouped);
  }
  await revise({ classifications: [change("image-1", "excluded")] }, grouped);
  await revise(
    { classifications: [change("image-1", "preview")] },
    grouped,
    400,
  );
  await revise(
    { childCollectionIds: [collection.id, collection.id] },
    grouped,
    400,
  );
  await revise({ childCollectionIds: ["missing"] }, grouped, 400);
  const changes = {
    id: "pending",
    target: unit,
    orderedIds: ["left", "right"],
    additions: ["later"],
    replacements: [],
    state: "applied",
    primaryId: "left",
    componentMetadata: {
      left: { altText: "old" },
      right: { caption: "existing" },
    },
  };
  const editing = { ...targeted, changes };
  const revised = await revise({ pendingOrder: ["right", "later"] }, editing);
  assert.equal(revised.result.changes.primaryId, "right");
  assert.deepEqual(revised.result.changes.componentMetadata, {
    right: { caption: "existing" },
  });
  await revise({ pendingOrder: [] }, editing);
  await revise({ primaryId: "right" }, editing);
  await revise(
    {
      pendingOrder: ["later", "left"],
      primaryId: "left",
      componentMetadata: {
        later: { altText: "new", caption: "z".repeat(2000) },
      },
    },
    editing,
  );
  const same = await revise(
    {
      pendingOrder: changes.orderedIds,
      primaryId: "left",
      componentMetadata: {
        right: changes.componentMetadata.right,
        left: changes.componentMetadata.left,
      },
    },
    editing,
  );
  assert.equal(same.result.changes.state, "applied");
  await revise({ componentMetadata: {} }, editing);
  for (const patch of [
    { pendingOrder: null },
    { pendingOrder: ["later", "later"] },
    { pendingOrder: ["foreign"] },
    { primaryId: "later" },
    { pendingOrder: [], primaryId: "right" },
    { componentMetadata: null },
    { componentMetadata: [] },
    { componentMetadata: { foreign: {} } },
    { componentMetadata: { left: { title: "wrong" } } },
    { componentMetadata: { left: { altText: 8 } } },
    { componentMetadata: { left: { caption: "z".repeat(2001) } } },
  ]) {
    await revise(patch, editing, 400);
  }
  for (const patch of [
    undefined,
    null,
    { unknown: true },
    { title: false },
    { title: "a".repeat(301) },
    { arrangement: "anything" },
    { checkpoint: "later" },
    { settings: {} },
    { settings: { ...source.settings, publishDestinations: [{}] } },
    { arrangementConfirmed: "yes" },
    { objectOrder: ["image-1"] },
    { objectOrder: ["image-2", "image-2"] },
    { objectOrder: ["image-1", "other"] },
    { classifications: {} },
    { classifications: [change("image-2", "unknown")] },
    { classifications: [change("other", "preview")] },
    {
      classifications: [
        change("image-1", "original"),
        change("image-1", "excluded"),
      ],
    },
    {
      classifications: [
        change("image-1", "excluded"),
        change("image-2", "preview", ["image-1"]),
      ],
    },
    {
      classifications: [
        change("image-2", "preview", ["image-1"]),
        change("image-1", "excluded"),
      ],
    },
    { classifications: [change("image-2", "preview", ["unknown"])] },
    { classifications: [{ id: "image-2", role: "original" }] },
    { pendingOrder: [] },
    { primaryId: "image-1" },
    { componentMetadata: {} },
  ]) {
    await revise(patch, pair, 400);
  }
  console.log(
    "Compared",
    cases.length - before,
    "workflow revisions, statuses, retained order and receipts.",
  );
}
await compareDraftRevisions();
async function compareSaveAcceptance() {
  const before = cases.length;
  const ready = {
    ...solo,
    arrangement: "work",
    arrangementConfirmed: true,
    review: { id: "reviewed" },
    operationIds: Array.from({ length: 100 }, (_, i) => "accepted-" + i),
  };
  const gallery = {
    ...collectionUnit,
    arrangement: "collection",
    arrangementConfirmed: true,
  };
  const paired = {
    ...preview,
    arrangement: "work",
    arrangementConfirmed: true,
    objects: [solo.objects[0], { ...preview.objects[1], targets: ["image-3"] }],
  };
  const save = (row = ready, extra = {}, status = 200) =>
    edit("accept-save", { row, presets: [], ...extra }, status);
  const incomplete = await save(source);
  assert.equal(incomplete.result.state, "saved_incomplete");
  const accepted = await save();
  assert.equal(accepted.result.state, "accepted");
  assert.equal(accepted.result.draft.revision, 2);
  assert.equal(accepted.result.draft.review.id, "reviewed");
  for (const receipt of [incomplete, accepted]) {
    await save(null, { receipt });
    await save(gallery, { receipt });
    await save(
      null,
      { receipt, body: { ...standard, expectedRevision: 4 } },
      409,
    );
  }
  await save(null, {}, 404);
  await save(ready, { body: {} }, 400);
  await save(ready, { body: { ...standard, operationId: "?" } }, 400);
  await save(ready, { body: { operationId: "no-revision" } }, 409);
  for (const state of ["cancelled", "accepted"])
    await save({ ...ready, state }, {}, 409);
  for (const title of ["", "  ", "\uFEFF", "\u0085"])
    await save({ ...ready, title });
  for (const state of ["pending", "processing", "failed", "reference"]) {
    await save({ ...ready, objects: [{ ...ready.objects[0], state }] });
  }
  for (const role of ["cover", "attachment", "excluded", "preview"]) {
    await save(
      { ...ready, objects: [{ ...ready.objects[0], role }] },
      {},
      ["attachment", "cover"].includes(role) ? 400 : 200,
    );
  }
  await save(gallery, { manager: false }, 403);
  await save({ ...source, arrangement: "collection" }, { manager: false }, 403);
  const album = await save(gallery);
  assert.equal(album.result.draft.collectionType, "gallery");
  await save({ ...gallery, arrangementConfirmed: false });
  await save({
    ...gallery,
    objects: [gallery.objects[0], { ...gallery.objects[1], media: "video" }],
  });
  await save({ ...gallery, arrangement: "separate_works" });
  for (const role of ["cover", "attachment", "preview"]) {
    await save({
      ...gallery,
      objects: [...gallery.objects, object("extra", 7, role)],
    });
    await save({
      ...gallery,
      objects: [
        ...gallery.objects,
        { ...object("extra", 7, role), targets: ["image-1"] },
      ],
    });
  }
  await save(
    { ...ready, objects: [ready.objects[0], ready.objects[0]] },
    {},
    400,
  );
  await save(
    {
      ...gallery,
      arrangement: "work",
      objects: [
        {
          ...gallery.objects[0],
          existingWork: unit,
          provenance: "existing",
          state: "reference",
        },
        gallery.objects[1],
      ],
    },
    {},
    409,
  );
  await save({
    ...gallery,
    objects: [
      {
        ...gallery.objects[0],
        existingCollection: collection,
        provenance: "existing",
        state: "reference",
      },
    ],
  });
  await save({
    ...ready,
    settings: { ...ready.settings, preview: "uploaded" },
  });
  await save({
    ...ready,
    settings: { ...ready.settings, preview: "uploaded" },
    previews: rich.previews,
  });
  const preferred = await save(ready, { presets: [general, image, article] });
  assert.equal(preferred.result.draft.preset.id, "image");
  await save(ready, { presets: [image, { ...image, id: "other" }] }, 400);
  await save(ready, { presets: [{ ...image, archived: true }, general] });
  await save(
    { ...ready, settings: { ...ready.settings, access: "free" } },
    { presets: [image] },
  );
  await save(
    { ...ready, preset: { id: "older", revision: 1, name: "Older" } },
    { presets: [general] },
  );
  await save(gallery, { presets: [typed] });
  await save(paired, { presets: [prepared] });
  const pairedPreset = await save(paired, { presets: [image, prepared] });
  assert.equal(pairedPreset.result.draft.preset.id, "image");
  assert.equal(pairedPreset.result.draft.settings.preview, "uploaded");
  const linked = {
    ...source,
    entry: { intent: "edit", target: unit },
    units: [unit],
  };
  for (const profile of [
    null,
    targetWork({ creatorId: "different" }),
    targetWork({ tenantId: "other" }),
    targetWork({ archivedAt: instant }),
    targetWork({ managementState: "archived" }),
    targetWork({ status: "deleted" }),
  ]) {
    await save(linked, { targets: { work: { asset: profile } } }, 404);
  }
  await save(linked, { targets }, 409);
  await save(linked, {
    targets: { work: { asset: targetWork({ revision: 7 }) } },
    presets: [image, general],
  });
  await save({ ...linked, units: [collection] }, { manager: false }, 403);
  await save(
    { ...linked, units: [collection] },
    { targets: { collection: { book: targetVolume({ revision: 0 }) } } },
  );
  console.log(
    "Compared",
    cases.length - before,
    "save decisions, accepted operations, incomplete drafts and retries.",
  );
}
await compareSaveAcceptance();
await compareChildren({ source, now, host, add, object, settings });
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
    "case " + i + ": " + JSON.stringify(cases[i]).slice(0, 224),
  ),
);
console.log(
  "Compared",
  actual.length,
  "content workflow, preset and archive fixtures.",
);
