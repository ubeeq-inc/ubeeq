// Additional cases for admission and editing. The original preparation service
// is the only source of successful command results and effect order.
import { publicationIdentityHash as digest } from "@ubeeq/persistence";
import assert from "node:assert/strict";
import {
  contentWorkflowBlockers,
  inferContentArrangement,
  suggestContentPairs,
} from "@ubeeq/core";

const copy = (v) => JSON.parse(JSON.stringify(v));
function read(f, id) {
  const { service, host } = f;
  const data = {
    id,
    active: true,
    editor: true,
    manager: true,
    home: "cell",
    defaults: host.defaultSettings(),
    draft: {},
    receipt: {},
    operation: {},
    presets: [],
  };
  for (const [k, v] of f.rows) {
    const [kind, key] = JSON.parse(k);
    for (const group of ["draft", "operation", "receipt"]) {
      if (kind === service.kind("creator", group)) data[group][key] = v;
    }
    if (kind === service.kind("creator", "preset")) data.presets.push(v);
  }
  return copy(data);
}
const denied = {
  failure: {
    status: 403,
    code: "access_denied",
    message: "Content preparation access denied.",
  },
};
export async function compareCommands({ fixture, check, recordCommand }) {
  async function exercise(name, change, action = "save") {
    const f = fixture(),
      { service, atomic } = f;
    let draft = await service.begin("creator", "owner", "begin", {
      intent: "new",
    });
    draft = await change(f, draft);
    const { id, revision: expectedRevision } = draft;
    const request = { action, expectedRevision, op: "attempt" };
    const before = { ...read(f, id), ...request };
    const invoke = () =>
      service[action === "save" ? "saveDraft" : "cancel"](
        "creator",
        id,
        expectedRevision,
        request.op,
      );
    check(
      name + " blockers",
      { ...before, action: "blockers" },
      contentWorkflowBlockers(draft),
    );
    check(
      name + " picker",
      { ...before, action: "list" },
      { items: await service.list("creator") },
    );
    check(
      name + " inference",
      { ...before, action: "get" },
      { draft, inference: inferContentArrangement(draft.entry, draft.objects) },
    );
    const writes = recordCommand(service, atomic);
    atomic.put = ((put) => async (kind, key, v) => {
      await put(kind, key, v);
      if (kind === service.kind("creator", "operation"))
        f.afterCommit(() => f.revoke());
    })(atomic.put);
    try {
      await invoke();
    } catch (e) {
      if (e.code === "preset_incompatible") {
        check(name, before, {
          failure: { code: e.code, message: e.message, status: 400 },
        });
        assert.deepEqual(writes, []);
        return;
      }
      assert.equal(e.code, "access_denied", e.stack);
      f.allow();
    }
    const after = { ...read(f, id), ...request };
    const result = after.receipt.attempt.result;
    check(name, before, { result, writes });
    check(name + " replay", after, { result, writes: [] });
    check(
      name + " picker after",
      { ...after, action: "list" },
      { items: await service.list("creator") },
    );
    check(name + " revoked", { ...after, editor: false }, denied);
    check(name + " other cell", { ...before, home: "foreign" }, denied);
    const changed = { ...after, expectedRevision: expectedRevision + 1 };
    await assert.rejects(
      service[action === "save" ? "saveDraft" : "cancel"](
        "creator",
        id,
        changed.expectedRevision,
        request.op,
      ),
      (e) => {
        check(name + " conflicting operation", changed, {
          failure: { code: e.code, message: e.message, status: e.status },
        });
        return e.code === "revision_conflict";
      },
    );
    const corrupt = copy(after);
    const saved =
      action === "cancel"
        ? corrupt.receipt.attempt.result
        : corrupt.receipt.attempt.result.draft;
    saved.tenantId = "foreign";
    check(name + " foreign receipt", corrupt, {
      failure: {
        status: 409,
        code: "revision_conflict",
        message:
          "This preparation changed. Reload its current draft before saving.",
      },
    });
    return { before, after, result };
  }
  const nothing = (_, draft) => draft;
  const article = (f, draft, n = 1) =>
    f.service.addObject("creator", draft.id, draft.revision, "write-" + n, {
      media: "article",
      title: "Part " + n,
      text: "Private text",
    });
  const empty = await exercise("empty draft", nothing);
  assert.equal(empty.result.state, "saved_incomplete");
  const many = await exercise("pending choice", async (f, draft) =>
    article(f, await article(f, draft), 2),
  );
  assert.equal(many.result.state, "saved_incomplete");
  await exercise("cancel", article, "cancel");
  const presets = (items) => async (f, draft) => {
    const articleDraft = await article(f, draft);
    for (const [id, scope] of Object.entries(items))
      await f.atomic.put(f.service.kind("creator", "preset"), id, {
        id,
        revision: 1,
        name: id,
        creatorId: "creator",
        isDefault: true,
        settings: { ...f.host.defaultSettings(), access: "private" },
        applicability: { arrangement: "work", ...scope },
      });
    return articleDraft;
  };
  const typed = await exercise(
    "typed default",
    presets({
      any: { media: "any", collectionType: "collection" },
      article: { media: "article" },
      ignored: { media: "article", previewOrigin: "uploaded_original" },
    }),
  );
  assert.equal(typed.result.draft.preset.id, "any");
  const exact = await exercise(
    "exact default",
    presets({ any: { media: "any" }, article: { media: "article" } }),
  );
  assert.equal(exact.result.draft.preset.id, "article");
  await exercise(
    "ambiguous defaults",
    presets({ one: { media: "article" }, two: { media: "article" } }),
  );
  const stale = copy(exact.before);
  stale.draft[stale.id].revision++;
  check("stale draft revision", stale, {
    failure: {
      status: 409,
      code: "revision_conflict",
      message:
        "This preparation changed. Reload its current draft before saving.",
    },
  });
  check(
    "default lookup unavailable",
    { ...exact.before, failRead: "preset" },
    {
      failure: {
        status: 503,
        code: "unavailable",
        message: "Content preparation is temporarily unavailable.",
      },
    },
  );
  await editing({ fixture, check, recordCommand });
}

async function editing({ fixture, check, recordCommand }) {
  const work = { kind: "work", id: "work", revision: 3 },
    collection = { kind: "collection", id: "album", revision: 5 };
  const owned = { tenantId: "tenant", creatorId: "creator" };
  const file = (fileId, sourceKind = "image") => ({
    ...owned,
    fileId,
    sourceKind,
    originalFilename: fileId + ".bin",
    uploadState: "ready",
    restricted: false,
    downloadable: false,
    premium: false,
    revision: 1,
    checksumSha256: digest([fileId]),
    storageKey: "original/" + fileId + "/source",
    mimeType: "image/png",
    sizeBytes: 32,
  });
  function sample() {
    const f = fixture(),
      { atomic, store, host, service } = f;
    const domain = {
      work: {
        work: {
          ...owned,
          workId: "work",
          kind: "article",
          revision: 3,
          title: "Private Work",
          primaryAssetId: "first",
          body: [{ text: "The start" }, { quote: "😀" }, {}],
        },
        other: {
          ...owned,
          workId: "other",
          kind: "image",
          revision: 4,
          title: "Another Work",
        },
        spare: {
          ...owned,
          workId: "spare",
          kind: "image",
          revision: 1,
          title: "Independent",
        },
        foreign: {
          ...owned,
          creatorId: "foreign",
          workId: "foreign",
          revision: 1,
          title: "Foreign",
        },
      },
      collection: {
        album: {
          ...owned,
          collectionId: "album",
          title: "Set",
          revision: 5,
          type: "gallery",
        },
        group: {
          ...owned,
          collectionId: "group",
          title: "Child",
          type: "collection",
          revision: 2,
          volumeIds: ["album"],
        },
      },
      assets: {
        work: ["first", "second"].map((assetId, i) => ({
          ...owned,
          assetId,
          attachment: {
            workId: "work",
            assetId,
            position: i,
            ...(i ? { caption: "Example" } : { altText: "A picture" }),
          },
        })),
      },
      asset: {
        image: { ...owned, assetId: "image" },
        hidden: { ...owned, assetId: "hidden", creatorId: "other" },
        gone: { ...owned, assetId: "gone", deletedAt: "yesterday" },
      },
      context: {
        resolved: ["work", "other", "foreign"],
        direct: ["other", "work"],
        collections: [],
        discovery: { state: "opted_in" },
        creatorPreference: {
          value: { settings: { initial: { behaviour: "off" } } },
        },
        unitPreference: {
          value: { patch: { initial: { behaviour: "draft" } } },
        },
      },
      sourceFile: {
        original: file("original"),
        book: file("book", "document"),
        locked: { ...file("locked"), restricted: true },
      },
    };
    const c = domain.context;
    c.collections = Object.values(domain.collection);
    store.listWorksByCreator = async (_, id) =>
      copy(Object.values(domain.work).filter((w) => w.creatorId === id));
    store.getWork = async (_, id) => structuredClone(domain.work[id]);
    store.getCreatorCollection = async (_, id) =>
      structuredClone(domain.collection[id]);
    store.listCreatorCollections = async () => copy(c.collections);
    store.listCollectionWorks = async () =>
      c.direct.map((workId) => ({ workId }));
    store.getAnnouncementOrchestration = async (_scope, _kind, id) =>
      copy(id === "creator" ? c.creatorPreference : c.unitPreference);
    store.getWorkDiscoveryParticipation = async () => copy(c.discovery);
    store.listCanonicalAssetsByWork = async (_, id) =>
      copy(domain.assets[id] ?? []);
    store.getCanonicalAsset = async (_, id) =>
      structuredClone(domain.asset[id]);
    store.getSourceFileById = async (id) =>
      structuredClone(domain.sourceFile[id]);
    host.resolvedCollectionMembers = async () =>
      c.resolved.map((workId) => ({ workId }));
    host.inspectOriginal = async (row) => row.checksumSha256;
    const writes = recordCommand(service, atomic);
    let current,
      seq = 0;
    async function run(action, extra = {}, expectedFailure) {
      writes.length = 0;
      const id = action === "begin" ? "fresh-id" : current.id;
      const request = {
        action,
        op: "edit-" + ++seq,
        expectedRevision: current?.revision ?? 0,
        ...extra,
      };
      const frame = () =>
        copy({
          ...read(f, id),
          ...domain,
          inspected: domain.sourceFile,
          ...request,
        });
      const before = frame();
      const args = ["creator", id, request.expectedRevision, request.op];
      const invoke = () => {
        switch (action) {
          case "begin":
            return service.begin("creator", "owner", request.op, request.entry);
          case "object":
            return service.addObject(...args, request.input);
          case "revise":
            return service.revise(...args, request.patch);
          case "refresh":
            return service.refreshReferences(...args);
          case "stage":
            return service.stageUpload(
              ...args,
              request.input,
              async (fileId) => {
                const row = {
                  ...file(fileId),
                  uploadState: "pending",
                  originalFilename: request.input.originalFilename,
                };
                domain.sourceFile[fileId] = row;
                before.prepared = copy(row);
                writes.push({ kind: "insertSource", value: copy(row) });
                return row;
              },
            );
          case "complete":
            return service.completeUpload(
              "creator",
              id,
              request.objectId,
              request.expectedRevision,
              request.op,
            );
          default:
            throw Error("unexpected command");
        }
      };
      const label = action + " " + (request.entry?.intent ?? request.op);
      if (expectedFailure) {
        await assert.rejects(invoke(), (e) => {
          assert.equal(e.code, expectedFailure, e.stack);
          check(label + " " + expectedFailure, before, {
            failure: {
              code: e.code,
              status: e.status ?? 400,
              message: e.message,
            },
          });
          return true;
        });
        assert.deepEqual(writes, []);
        return;
      }
      const result = copy(await invoke());
      current = action === "stage" ? result.draft : result;
      if (action === "begin") before.id = current.id;
      check(label, before, { result, writes });
      const after = frame();
      const count = writes.length;
      assert.deepEqual(copy(await invoke()), result);
      assert.equal(writes.length, count);
      check(label + " retry", after, { result, writes: [] });
      check(
        label + " authority withdrawn",
        { ...after, editor: false },
        denied,
      );
      if (
        (action === "object" && request.input.sourceFileId) ||
        action === "complete"
      ) {
        const changed = copy(before),
          key =
            action === "complete"
              ? current.objects.find((o) => o.id === request.objectId)
                  .sourceFileId
              : request.input.sourceFileId;
        changed.sourceFile[key].storageKey = "unexpected";
        check(label + " fenced original", changed, {
          failure: {
            status: 409,
            code: "revision_conflict",
            message:
              "This preparation changed. Reload its current draft before saving.",
          },
        });
      }
      return result;
    }
    async function inspect() {
      const { id, revision } = current;
      const frame = copy({ ...read(f, id), ...domain });
      const draft = await service.get("creator", id);
      check(
        "current detail",
        { ...frame, action: "detail" },
        {
          draft,
          inference: inferContentArrangement(draft.entry, draft.objects),
          pairSuggestions: suggestContentPairs(draft.objects),
        },
      );
      check(
        "current contents",
        { ...frame, action: "contents" },
        await service.contents("creator", id),
      );
      check(
        "standalone",
        { ...frame, action: "standalone" },
        await service.standaloneImages("creator"),
      );
      check(
        "collection choices",
        { ...frame, action: "choices" },
        await service.collectionChoices("creator"),
      );
      check(
        "editor choices",
        { ...frame, action: "choices", manager: false },
        { items: [] },
      );
      if (draft.entry.target?.kind === "collection")
        check(
          "editor contents denied",
          { ...frame, action: "contents", manager: false },
          {
            failure: {
              status: 403,
              code: "access_denied",
              message: "Collection access denied.",
            },
          },
        );
      writes.length = 0;
      const result = await service.review("creator", id, revision, "save");
      current = result.draft;
      const request = {
        ...frame,
        action: "review",
        expectedRevision: revision,
        reviewId: result.review.id,
      };
      check("save review", request, { result, writes });
      check("review requires authority", { ...request, active: false }, denied);
    }
    return { run, domain, f, inspect };
  }
  for (const entry of [
    { intent: "new", returnPath: "/studio/work" },
    { intent: "work" },
    { intent: "collection" },
    { intent: "preview", target: work },
    { intent: "announce", target: collection },
    { intent: "add", target: work },
  ]) {
    const { run, inspect } = sample();
    await run("begin", { entry });
    await inspect();
    await inspect();
    await run("revise", { patch: { checkpoint: "content" } });
  }
  for (const entry of [
    { intent: "add" },
    { intent: "preview" },
    { intent: "unknown" },
    { intent: "new", returnPath: "/outside" },
    { intent: "new", returnPath: "/studio/a\\b" },
    { intent: "announce", target: { ...work, revision: 1 } },
    { intent: "add", target: { ...work, id: "foreign", revision: 1 } },
  ]) {
    await sample().run(
      "begin",
      { entry },
      entry.target
        ? entry.target.id === "foreign"
          ? "not_found"
          : "revision_conflict"
        : "invalid_input",
    );
  }
  {
    const { run, domain, inspect } = sample();
    await run("begin", { entry: { intent: "new" } });
    const article = {
      media: "article",
      text: "Private",
      body: [
        null,
        { type: "ignored" },
        {
          type: " section ",
          id: "  top ",
          children: [
            { type: "heading", level: 8.7, text: "Title" },
            {
              type: "image",
              assetId: " image ",
              caption: "A",
              data: { draft: true },
            },
            { type: "file", fileId: "not-an-asset" },
            {
              type: "paragraph",
              blockId: "kept",
              text: "A".repeat(140),
              url: "local",
              unknown: "omit",
            },
            { type: "divider", children: [] },
          ],
        },
      ],
    };
    for (const assetId of ["hidden", "gone", "missing"])
      await run(
        "object",
        {
          input: {
            ...article,
            body: [
              {
                type: "grouping",
                blocks: [{ type: "image", mediaId: assetId }],
              },
            ],
          },
        },
        "content_held",
      );
    await run(
      "object",
      { input: { media: "article", text: "\uFEFF " } },
      "invalid_input",
    );
    await run(
      "object",
      { input: { sourceFileId: "locked" } },
      "missing_original",
    );
    await run("object", { input: article });
    await run("object", { input: { sourceFileId: "original" } });
    await run("object", { input: { sourceFileId: "book" } });
    await run(
      "object",
      { input: { title: "a".repeat(256), media: "article", text: "Private" } },
      "invalid_input",
    );
    const d = await run("object", { input: { work } });
    const [a, b, c, w] = d.objects.map((o) => o.id);
    await run("revise", {
      patch: {
        title: "Edited",
        arrangement: "separate_works",
        arrangementConfirmed: true,
        checkpoint: "organize",
        classifications: [
          { id: b, role: "preview", targets: [a] },
          { id: c, role: "excluded", targets: [] },
        ],
        objectOrder: [w, b, a, c],
      },
    });
    await run("revise", {
      patch: {
        settings: { ...d.settings, access: "private", preview: "uploaded" },
      },
    });
    for (const patch of [
      { settings: {} },
      {
        classifications: [
          { id: b, role: "preview", targets: [a] },
          { id: a, role: "attachment", targets: [] },
        ],
      },
      { secret: "no" },
      { title: "x".repeat(301) },
      { checkpoint: "bad" },
      { objectOrder: [a, c, w, w] },
      { primaryId: "unknown" },
      { arrangementConfirmed: 1 },
      { arrangement: "other" },
      { classifications: [{ id: a, role: "original", targets: ["unknown"] }] },
      { classifications: [{ id: "unknown", targets: [] }] },
      { classifications: [{ id: a }, { id: a }] },
    ]) {
      await run("revise", { patch }, "invalid_input");
    }
    domain.work.work.revision++;
    await run("refresh");
    for (const name of [
      "Book-original.jpg",
      "book Preview-01.png",
      "Book.thumb.jpg",
      "BOOK_WATERMARKED3.jpg",
      "Book-thumb_2.jpg",
      "book.png",
      "Book-cover.gif",
      "other-SAMPLE.png",
    ]) {
      const key = "part" + Object.keys(domain.sourceFile).length;
      domain.sourceFile[key] = { ...file(key), originalFilename: name };
      await run("object", { input: { sourceFileId: key } });
    }
    await inspect();
  }
  {
    const { run, domain, f } = sample();
    const old = await run("begin", {
      entry: { intent: "preview", target: work },
    });
    for (const [key, changes] of Object.entries({
      past: {},
      older: { updatedAt: "2020-01-01", settings: f.host.defaultSettings() },
    })) {
      await f.atomic.put(f.service.kind("creator"), key, {
        ...old,
        id: key,
        state: "completed",
        preset: { name: "Snapshot", id: "snap", revision: 1 },
        settings: {
          ...old.settings,
          access: "premium",
          releaseTime: "2030-02-03T00:00:00Z",
        },
        ...changes,
      });
    }
    await run("begin", { entry: { intent: "add", target: work } });
    await run("object", { input: { collection } }, "unsupported_operation");
    await run(
      "revise",
      { patch: { arrangement: "collection" } },
      "revision_conflict",
    );
    await run("revise", {
      patch: {
        pendingOrder: ["second", "first"],
        primaryId: "second",
        componentMetadata: {
          first: { caption: "New" },
          second: { altText: "Additional" },
        },
      },
    });
    await run("revise", { patch: { pendingOrder: ["first"] } });
    for (const patch of [
      { pendingOrder: ["second"] },
      { primaryId: "removed" },
      { componentMetadata: { first: { unexpected: "no" } } },
      { componentMetadata: [] },
    ])
      await run("revise", { patch }, "invalid_input");
    domain.work.work.revision++;
    await run("refresh");
    await run("revise", { patch: { pendingOrder: [] } });
    await f.atomic.put(f.service.kind("creator"), "foreign", {
      ...old,
      id: "foreign",
      state: "completed",
      tenantId: "foreign",
      updatedAt: "2099-01-01",
    });
    await run(
      "begin",
      { entry: { intent: "add", target: { ...work, revision: 4 } } },
      "not_found",
    );
  }
  {
    const { run, domain } = sample();
    await run("begin", { entry: { intent: "new" } });
    await run("object", { input: { collection } });
    await run("object", { input: { collection } }, "invalid_input");
    await run(
      "revise",
      { patch: { childCollectionIds: ["missing"] } },
      "invalid_input",
    );
    await run("revise", { patch: { childCollectionIds: [] } });
    await run("revise", { patch: { childCollectionIds: ["album"] } });
    domain.collection.album.revision++;
    await run("refresh");
    await run("begin", {
      entry: { intent: "announce", target: { ...collection, revision: 6 } },
    });
    domain.collection.group.revision++;
    await run("refresh");
  }
  for (const entry of [
    { intent: "new" },
    { intent: "preview", target: work },
  ]) {
    const { run, domain } = sample();
    await run("begin", { entry });
    const { file, objectId } = await run("stage", {
      input: {
        originalFilename: "Private.file.png",
        sizeBytes: 32,
        mimeType: "image/png",
      },
    });
    await run("complete", { objectId }, "processing_pending");
    domain.sourceFile[file.fileId].uploadState = "ready";
    await run("complete", { objectId });
  }
}
