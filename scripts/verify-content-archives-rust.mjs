// Compare each private archive transaction against the existing service,
// including snapshots taken between commits. No transport or delivery hooks.
import assert from "node:assert/strict";
const copy = (value) => JSON.parse(JSON.stringify(value));
const response = (body, status = 200) => ({
  reply: {
    body,
    status,
    headers: {
      "cache-control": "private, no-store",
      "content-type": "application/json; charset=utf-8",
    },
  },
  writes: [],
});
const failure = (status, code, message) => response({ code, message }, status);

export async function compareArchives({ fixture, check, recordCommand }) {
  const f = fixture(),
    { atomic, service, host } = f;
  host.captureSetup = async () => ({
    profile: { shared: { tags: ["subject"] }, overrides: [] },
  });
  const prepared = await f.authored();
  const saved = await service.saveDraft(
    "creator",
    prepared.id,
    prepared.revision,
    "private-save",
  );
  const setup = await service.capturePreset(
    "creator",
    saved.id,
    saved.revision,
    "capture",
    { name: "Saved setup", isDefault: true },
  );
  await service.revisePreset("creator", setup.id, setup.revision, "name", {
    name: "Later setup",
  });
  const stage = await service.begin("creator", "owner", "staged", {
    intent: "new",
  });
  const cancelled = await service.begin("creator", "owner", "discard", {
    intent: "new",
  });
  await service.cancel("creator", cancelled.id, cancelled.revision, "cancel");
  const edited = copy(saved);
  const setting = edited.settings;
  setting.offerId = "bound-offer";
  setting.commerceOffer = { id: "paid", environment: "live" };
  setting.releaseTime = {
    instant: "2027-02-28T11:12:00.000Z",
    localDateTime: "2027-02-28T11:12",
    timeZone: "UTC",
    offsetMinutes: 0,
  };
  setting.metadata = {
    shared: { tags: ["item"] },
    overrides: [
      {
        destination: "bound",
        accountId: "account",
        values: { tags: ["remove"] },
      },
      {
        destination: "target",
        targetIds: ["private"],
        values: { tags: ["remove"] },
      },
      { destination: "native", values: { tags: ["keep"] } },
    ],
  };
  Object.assign(setting.publishDestinations[0], {
    connectionId: "old-link",
    targetId: "old-target",
  });
  Object.assign(setting.announce, {
    mode: "after_publication",
    destinationIds: ["send"],
    followUpDelayMs: 900000,
    timing: { mode: "at_time", civilTime: setting.releaseTime },
    followUp: {
      destinationIds: ["send"],
      timing: {
        mode: "delay_after_parent",
        durationMs: 86400000,
        timeZone: "UTC",
        anchor: { mode: "corresponding_destination" },
      },
      media: { mode: "none" },
      latePolicy: "skip",
    },
    template: {
      blocks: [{ type: "paragraph", text: "A private draft", id: "intro" }],
      destinationOverrides: { send: {} },
      destinationCustomizations: { send: {} },
    },
  });
  edited.operationIds = ["no-replay"];
  edited.review = { id: "accepted-review" };
  edited.state = "completed";
  await atomic.put(service.kind("creator"), saved.id, edited);
  const file = {
    fileId: "source",
    tenantId: "tenant",
    creatorId: "creator",
    uploadState: "ready",
    checksumSha256: "a".repeat(64),
  };
  const object = {
    id: "selection",
    operationId: "origin",
    filename: "work.png",
    media: "image",
    state: "ready",
    role: "original",
    provenance: "uploaded_original",
    targets: [],
    sourceFileId: file.fileId,
    checksum: file.checksumSha256,
  };
  await atomic.put(service.kind("creator"), stage.id, {
    ...stage,
    objects: [object],
  });
  const writes = recordCommand(service, atomic);
  const state = (archive, restoreId = "import", files = {}) => {
    const input = {
      action: "http",
      home: "cell",
      editor: true,
      active: true,
      manager: true,
      method: archive ? "POST" : "GET",
      path: "/studio/content/" + (archive ? "restore" : "export"),
      query: "creator",
      payload: JSON.stringify(archive ? { archive, restoreId } : {}),
      work: Object.fromEntries(f.works.map((w) => [w.workId, w])),
      sourceFile: files,
      draft: {},
      draftOrder: [],
      versions: [],
      presets: [],
      receipt: {},
    };
    for (const [k, v] of f.rows) {
      const [kind, id] = JSON.parse(k);
      if (kind === service.kind("creator")) {
        input.draft[id] = v;
        input.draftOrder.push(id);
      }
      if (kind === service.kind("creator", "receipt")) input.receipt[id] = v;
      if (kind === service.kind("creator", "preset")) input.presets.push(v);
      if (kind === service.kind("creator", "preset-version"))
        input.versions.push(v);
    }
    return copy(input);
  };
  const exported = await service.exportArchive("creator");
  assert.equal(exported.drafts.length, 2);
  assert.equal(exported.presets.length, 2);
  assert.equal(
    exported.drafts[0].settings.announce.timing.mode,
    "after_publication",
  );
  assert.equal(exported.drafts[0].settings.metadata.overrides.length, 1);
  assert.equal(
    exported.presets.some((p) => p.isDefault),
    false,
  );
  for (const denied of [
    "bound-offer",
    "old-link",
    "old-target",
    "accepted-review",
    "no-replay",
    "destinationCustomizations",
    "followUp",
    "destinationOverrides",
  ]) {
    assert.equal(JSON.stringify(exported).includes(denied), false);
  }
  const initial = state();
  check("export working copies", initial, response(exported));
  check("HEAD archive", { ...initial, method: "HEAD" }, response(null));
  const denied = failure(
    403,
    "access_denied",
    "Content preparation access denied.",
  );
  for (const flags of [{ active: false }, { editor: false }, { home: "other" }])
    check(
      "export requires current home and permission",
      { ...initial, ...flags },
      denied,
    );
  const foreign = copy(initial);
  foreign.draft[saved.id].tenantId = "another";
  check("foreign export", foreign, denied);
  const absent = copy(initial);
  absent.versions = [];
  check(
    "missing setup history",
    absent,
    failure(
      409,
      "revision_conflict",
      "This preparation changed. Reload its current draft before saving.",
    ),
  );

  const archive = copy(exported);
  for (const d of archive.drafts) {
    d.creatorId = "origin";
    d.tenantId = "elsewhere";
  }
  for (const p of archive.presets) p.creatorId = "origin";
  archive.presets.reverse();
  const first = archive.drafts[0];
  first.actorId = "untrusted";
  first.operationIds = ["fake"];
  first.settings.offerId = "forged-offer";
  first.settings.publishDestinations[0].connectionId = "forged-link";
  first.settings.announce.mode = "after_publication";
  first.settings.announce.destinationIds = ["forged-send"];
  first.units[0].revision = 731;
  first.entry.target = copy(first.units[0]);
  first.changes = {
    id: "proposed",
    target: copy(first.units[0]),
    state: "accepted",
    orderedIds: [],
    additions: [],
    replacements: [],
  };
  first.previews = [
    {
      id: "preview",
      revision: 1,
      target: copy(first.units[0]),
      components: [],
    },
  ];
  const rejected = (
    mutate,
    message = "Choose a valid preparation archive.",
  ) => {
    const copyOf = copy(archive);
    mutate(copyOf);
    check(message, state(copyOf), failure(400, "invalid_input", message));
  };
  rejected((a) => a.presets.push(a.presets[0]));
  rejected((a) => a.drafts.push(a.drafts[0]));
  rejected((a) => (a.presets[0].creatorId = "other"));
  rejected((a) => (a.drafts.at(-1).tenantId = "other"));
  rejected((a) => (a.schemaVersion = 2));
  rejected((a) => (a.destinationBindingsRequireReview = false));
  for (const [key, value] of [
    ["title", null],
    ["title", { text: "unknown shape" }],
    ["arrangementConfirmed", null],
    ["arrangementConfirmed", "false"],
  ]) {
    rejected((a) => (a.drafts[0][key] = value), "Invalid portable preparation.");
  }
  rejected(
    (a) => (a.drafts.at(-1).review = { id: "send" }),
    "Invalid portable preparation.",
  );
  rejected(
    (a) => (a.drafts.at(-1).objects[0].storageKey = "bucket/secret"),
    "Invalid portable preparation.",
  );
  rejected(
    (a) => (a.drafts.at(-1).changes = "corrupt"),
    "Invalid portable preparation.",
  );
  rejected(
    (a) => (a.drafts.at(-1).hierarchy = "corrupt"),
    "Invalid portable preparation.",
  );
  rejected(
    (a) =>
      (a.drafts[0].previews[0].components = [
        { recipe: { kind: "image", signedUrl: "invalid" } },
      ]),
    "Invalid portable preparation.",
  );
  rejected(
    (a) => (a.drafts.at(-1).settings.publishDestinations[0].secret = "invalid"),
    "Invalid portable preparation.",
  );
  rejected(
    (a) => (a.drafts.at(-1).state = "accepted"),
    "Invalid portable preparation.",
  );
  check(
    "stable restore identity",
    state(archive, "bad/id"),
    failure(
      400,
      "invalid_input",
      "Choose a stable preparation restore identity.",
    ),
  );
  const pending = state(archive);
  pending.work = {};
  check(
    "missing canonical content",
    pending,
    failure(
      409,
      "content_pending",
      "Restore this preparation’s canonical content before its workflow.",
    ),
  );
  const collision = state(archive);
  collision.work[first.units[0].id].creatorId = "other";
  check(
    "different owner",
    collision,
    failure(
      409,
      "content_pending",
      "Restore this preparation’s canonical content before its workflow.",
    ),
  );
  rejected((a) => (a.presets = Array(1001).fill({})));
  rejected((a) => (a.drafts = Array(1001).fill({})));
  const grouped = copy(archive);
  grouped.drafts[0].hierarchy = {
    children: [{ kind: "collection", id: "child", revision: 1 }],
    state: "applied",
  };
  const graph = state(grouped, "grouped");
  check(
    "missing grouping",
    graph,
    failure(
      409,
      "content_pending",
      "Restore this preparation’s canonical content before its workflow.",
    ),
  );
  graph.collection = {
    child: {
      collectionId: "child",
      tenantId: "tenant",
      creatorId: "creator",
      revision: 3,
    },
  };
  check(
    "recheck manager for grouping",
    { ...graph, manager: false },
    failure(
      403,
      "access_denied",
      "Collection management requires a Manager or administrator.",
    ),
  );
  const oldState = state(archive);
  for (const failRead of ["receipt", "draft", "work"])
    check(
      "indeterminate " + failRead,
      { ...oldState, failRead },
      failure(
        503,
        "unavailable",
        "Content preparation is temporarily unavailable.",
      ),
    );
  const batches = [];
  const run = atomic.run.bind(atomic);
  let request = archive,
    identity = "import",
    files = {};
  atomic.run = async (operation) => {
    const before = state(request, identity, files),
      offset = writes.length;
    const result = await run(operation);
    const effects = copy(writes.slice(offset));
    if (effects.length) {
      const tx = { writes: effects, result };
      batches.push({ before, tx });
      check(identity + " restore one transaction", before, { restore: tx });
      check(
        identity + " revoked before next transaction",
        { ...before, editor: false },
        denied,
      );
    }
    return result;
  };
  async function restore(input, key, source) {
    request = input;
    identity = key;
    files = source ? { source } : {};
    f.store.getSourceFileById = async (id) => copy(files[id] ?? null);
    const offset = writes.length;
    const result = await service.restoreArchive(
      "creator",
      "owner",
      identity,
      input,
    );
    assert.deepEqual(result, {
      workflowIds: result.workflowIds,
      destinationBindingsRequireReview: true,
      publicationsActivated: false,
    });
    const completed = state(request, key, files);
    check(key + " complete and replay", completed, response(result));
    const modified = writes.length;
    assert.deepEqual(
      await service.restoreArchive("creator", "owner", identity, input),
      result,
    );
    assert.equal(writes.length, modified);
    if (input.drafts.length) assert(modified > offset);
    return result;
  }
  const restored = await restore(archive, "import");
  assert.equal(batches.length, 4);
  assert.equal(batches[0].tx.writes[0].value.creatorId, "creator");
  assert.equal(batches[0].tx.writes[0].value.changes.state, "draft");
  assert.equal(batches[1].tx.writes[0].value.objects[0].state, "failed");
  assert.equal(batches[2].tx.writes[0].value.revision, 1);
  assert.equal(batches[3].tx.writes[0].value.revision, 2);
  const altered = copy(archive);
  altered.drafts[0].title = "new intent";
  check(
    "same identity different request",
    state(altered),
    failure(
      409,
      "revision_conflict",
      "This operation identity was used with different content.",
    ),
  );
  const missing = state(archive);
  delete missing.draft[restored.workflowIds[0]];
  check(
    "receipt without draft",
    missing,
    failure(
      409,
      "revision_conflict",
      "This preparation changed. Reload its current draft before saving.",
    ),
  );
  const reused = state(archive);
  delete reused.receipt[batches[0].tx.writes.at(-1).id];
  check(
    "draft without receipt",
    reused,
    failure(
      409,
      "revision_conflict",
      "This preparation changed. Reload its current draft before saving.",
    ),
  );
  const one = { ...archive, drafts: archive.drafts.slice(1), presets: [] };
  await restore(one, "ready", file);
  await restore(one, "pending", { ...file, uploadState: "pending" });
  await restore(one, "different-hash", {
    ...file,
    checksumSha256: "b".repeat(64),
  });
  await restore(one, "other-owner", { ...file, creatorId: "someone" });
  await restore({ ...one, drafts: [] }, "empty");
  // Preserve historical omissions in both the receipt hash and draft.
  for (const fields of [["title"], ["arrangementConfirmed"], ["title", "arrangementConfirmed"]]) {
    const older = copy(one);
    for (const field of fields) delete older.drafts[0][field];
    await restore(older, "legacy-" + fields.join("-"), file);
    for (const field of fields)
      assert.equal(Object.hasOwn(batches.at(-1).tx.writes[0].value, field), false);
  }
  const item = batches[4];
  for (const fields of [
    { cellId: "other" },
    { tenantId: "another" },
    { restricted: true },
  ]) {
    const before = copy(item.before);
    Object.assign(before.sourceFile.source, fields);
    const tx = copy(item.tx);
    tx.writes[0].value.objects[0] = copy(
      batches[5].tx.writes[0].value.objects[0],
    );
    check("rebind restricted or out of scope file", before, { restore: tx });
  }
}
