// Replay reviewed, atomic edits using the original service as the oracle.
// Each case starts from private catalogue records and an authenticated user.
import assert from "node:assert/strict";
import {
  resolvedCollectionMembers,
  validateCollectionVolumes,
} from "../packages/runtime/dist/retained-preparation-host.js";

const copy = (value) => JSON.parse(JSON.stringify(value));
const now = "2026-11-14T00:00:00.000Z";
const scoped = { tenantId: "tenant", creatorId: "creator" };
const reply = (body, status = 200) => ({
  body,
  status,
  headers: {
    "cache-control": "private, no-store",
    "content-type": "application/json; charset=utf-8",
  },
});
const error = (code, message, status = 409) => ({
  reply: reply({ code, message }, status),
  writes: [],
});
const collection = (id, type = "collection", parents = []) => ({
  ...scoped,
  collectionId: id,
  status: "draft",
  type,
  volumeIds: parents,
  revision: 7,
  title: "Current " + id,
});
const ref = (id) => ({ kind: "collection", id, revision: 7 });
const image = (id) => ({
  ...scoped,
  workId: id,
  revision: 9,
  title: "Work " + id,
  kind: "image",
  status: "draft",
  body: [],
});
const original = (id, n) => ({
  ...scoped,
  assetId: id,
  status: "ready",
  kind: "image",
  attachment: {
    assetId: id,
    workId: "root",
    position: n,
    role: n ? "content" : "primary",
  },
});
const selection = {
  id: "fresh",
  operationId: "upload",
  role: "attachment",
  provenance: "uploaded_prepared",
  sourceFileId: "source",
  media: "image",
  state: "ready",
  targets: [],
  filename: "image.png",
  checksum: "a".repeat(64),
};
const paragraph = {
  id: "paragraph",
  operationId: "write",
  role: "original",
  provenance: "authored",
  media: "article",
  state: "ready",
  targets: [],
  filename: "",
  text: "New text",
};
export async function compareReviewedEdits({ fixture, check, recordCommand }) {
  async function run(name, kind, prepare, rejected) {
    const { service, host, atomic, store } = fixture();
    const work = Object.fromEntries(
      ["root", "direct", "other", "deep", "child", "new"].map((id) => [
        id,
        image(id),
      ]),
    );
    work.root.primaryAssetId = "primary";
    const assets = {
      root: [
        original("primary", 0),
        original("retained", 1),
        original("removed", 2),
      ],
    };
    const asset = Object.fromEntries(
      assets.root.map(({ attachment, ...a }) => [a.assetId, a]),
    );
    const sourceFile = {
      source: {
        ...scoped,
        fileId: "source",
        sourceKind: "image",
        checksumSha256: selection.checksum,
        sizeBytes: 120,
        originalFilename: "image.png",
        mimeType: "image/png",
        storageKey: "private/original",
        uploadState: "ready",
        metadata: { width: 6 },
      },
    };
    const collections = {
      root: collection("root", "volume"),
      a: collection("a", "volume", ["root"]),
      b: collection("b"),
      c: collection("c", "gallery", ["a"]),
    };
    const members = {
      root: ["direct", "other"],
      a: ["child", "direct"],
      b: ["new"],
      c: ["deep"],
    };
    let organization = { revision: 4, folders: [] };
    const canonical = [];
    const record = (op, data) => canonical.push(copy({ op, ...data }));
    Object.assign(store, {
      getWork: async (t, id) => copy(work[id] ?? null),
      getCreatorCollection: async (t, id) => copy(collections[id] ?? null),
      listCreatorCollections: async () => copy(Object.values(collections)),
      getCollectionOrganization: async () => copy(organization),
      getSourceFileById: async (id) => copy(sourceFile[id] ?? null),
      getCanonicalAsset: async (t, id) => copy(asset[id] ?? null),
      listCanonicalAssetsByWork: async (t, id) =>
        copy(assets[id] ?? []).sort(
          (a, b) => a.attachment.position - b.attachment.position,
        ),
      listCollectionWorks: async (t, id) =>
        (members[id] ?? []).map((workId, position) => ({
          workId,
          position,
          collectionId: id,
        })),
      async commitWorkRevision(next, previousRevision) {
        assert.equal(work[next.workId].revision, previousRevision);
        record("reviseWork", { work: next, previousRevision });
        work[next.workId] = copy(next);
      },
      async createCanonicalAsset(a) {
        assert.equal(asset[a.assetId], undefined);
        asset[a.assetId] = copy(a);
        record("createAsset", { asset: a });
      },
      async attachAssetToWork(t, attachment) {
        const { assetId, workId } = attachment;
        const list = assets[workId];
        const item = list.find((a) => a.assetId === assetId);
        if (item) item.attachment = copy(attachment);
        else list.push({ ...asset[assetId], attachment: copy(attachment) });
        record("attach", { attachment });
      },
      async detachAssetFromWork(t, workId, assetId) {
        assets[workId] = assets[workId].filter((a) => a.assetId !== assetId);
        assert(asset[assetId]);
        record("detach", { workId, assetId });
      },
      async commitCollectionOrganization(input) {
        const id = input.collection.collectionId;
        assert.equal(input.expectedRevision, organization.revision);
        assert.equal(
          input.expectedCollectionRevision,
          collections[id].revision,
        );
        record("organize", { input });
        organization = copy(input.state);
        collections[id] = copy(input.collection);
        if (input.members) members[id] = input.members.map((m) => m.workId);
      },
    });
    const volume = { conflict: (message) => Error(message) };
    host.validateCollectionVolumes = (graph, updated) =>
      validateCollectionVolumes(graph, updated, volume);
    host.resolvedCollectionMembers = (t, parent) =>
      resolvedCollectionMembers(store, t, parent, volume);
    const entry = {
      intent: "add",
      target: { kind, id: "root", revision: kind === "work" ? 9 : 7 },
    };
    const d = await service.begin("creator", "owner", "open", entry);
    d.title = "After review";
    d.changes.state = "draft";
    prepare({ d, work, collections, members, asset, assets, sourceFile });
    await atomic.put(service.kind("creator"), d.id, d);
    const { draft, review } = await service.review(
      "creator",
      d.id,
      d.revision,
      "save",
    );
    assert.deepEqual(review.blockers, [], name);
    const intent = {
      operationId: "reviewed",
      reviewId: review.id,
      expectedRevision: d.revision,
      fingerprint: review.fingerprint,
    };
    const writes = recordCommand(service, atomic);
    const state = () =>
      copy({
        action: "http",
        path: "/studio/content/workflows/" + d.id + "/apply-changes",
        method: "POST",
        query: "creator",
        home: "cell",
        active: true,
        editor: true,
        manager: true,
        payload: JSON.stringify(intent),
        draft: { [draft.id]: draft },
        receipt: {},
        work,
        collection: collections,
        asset,
        assets,
        sourceFile,
        context: { collections: Object.values(collections) },
        members,
        organization,
      });
    const before = state();
    const apply = () =>
      service.applyChanges(
        "creator",
        d.id,
        d.revision,
        "reviewed",
        review.id,
        review.fingerprint,
      );
    if (rejected) {
      await assert.rejects(apply(), (err) => {
        assert.equal(err.code, rejected, err.stack);
        check(name, before, error(err.code, err.message, err.status));
        return true;
      });
      assert.deepEqual(writes, []);
      return;
    }
    const result = copy(await apply());
    assert.equal(result.review, undefined);
    assert.equal(result.changes.state, "applied");
    check(name, before, { reply: reply(result), writes, canonical });
    const replay = state();
    replay.receipt.reviewed = writes.at(-1).value;
    replay.draft[d.id] = result;
    assert.deepEqual(copy(await apply()), result);
    check(name + " retry", replay, {
      reply: reply(result),
      writes: [],
      canonical: [],
    });
    for (const v of [before, replay]) {
      check(
        name + " revoked",
        { ...v, editor: false },
        error("access_denied", "Content preparation access denied.", 403),
      );
      if (kind === "collection")
        check(
          name + " lost role",
          { ...v, manager: false },
          error(
            "access_denied",
            "Collection management requires a Manager or administrator.",
            403,
          ),
        );
    }
    const stale = error(
      "review_stale",
      "Review the current content changes before applying them.",
    );
    const invalid = (edit) => {
      const input = copy(before);
      edit(input.draft[d.id]);
      check(name + " stale review", input, stale);
    };
    invalid((r) => (r.title = "Another edit"));
    invalid((r) => (r.review.expiresAt = now));
    invalid((r) => r.review.blockers.push({ code: "held" }));
    invalid((r) => r.review.workflowRevision++);
    invalid((r) => delete r.review);
    check(
      name + " wrong request",
      { ...before, payload: JSON.stringify({ ...intent, reviewId: "wrong" }) },
      stale,
    );
    check(
      name + " operation identity conflict",
      {
        ...replay,
        payload: JSON.stringify({ ...intent, fingerprint: "conflict" }),
      },
      error(
        "revision_conflict",
        "This operation identity was used with different content.",
      ),
    );
    const changed = copy(before);
    changed[kind].root.revision++;
    check(
      name + " target changed",
      changed,
      error(
        "revision_conflict",
        "The content changed. Refresh its preparation.",
      ),
    );
    return {
      result,
      canonical,
      before,
      expected: { reply: reply(result), writes, canonical },
    };
  }
  const w = (name, edit, rejected) => run(name, "work", edit, rejected);
  const c = (name, edit, rejected) => run(name, "collection", edit, rejected);
  const edit = ({ d }) => {
    d.changes.orderedIds = ["retained", "primary"];
    d.changes.primaryId = "retained";
    d.changes.componentMetadata.retained = {
      caption: "Lead",
      altText: "Portrait",
    };
  };
  const reordered = await w("Work order, removal, metadata and cover", edit);
  assert.equal(reordered.canonical.at(-1).work.kind, "gallery");
  assert.equal(reordered.canonical.at(-1).work.primaryAssetId, "retained");
  await w("remove all components", ({ d }) => {
    d.changes.orderedIds = [];
    delete d.changes.primaryId;
  });
  const add = ({ d }) => {
    d.objects = copy([selection, paragraph]);
    d.changes.additions = ["fresh", "paragraph", "ignored"];
    d.changes.orderedIds = ["fresh", "paragraph", "retained"];
    d.changes.primaryId = "fresh";
  };
  const added = await w("staged attachment and writing", add);
  assert.equal(added.canonical[0].op, "createAsset");
  assert.deepEqual(added.result.releaseScope, {
    workIds: ["root"],
    componentIds: ["fresh", "paragraph"],
  });
  assert.equal(added.canonical.at(-1).work.body[0].text, "New text");
  const hold = error(
    "content_held",
    "A staged component is unavailable or changed.",
  );
  for (const tweak of [
    (source) => delete source.checksumSha256,
    (source) => (source.cellId = "another"),
    (source) => (source.tenantId = "another"),
    (source) => (source.fileId = "different"),
  ]) {
    const state = copy(added.before);
    tweak(state.sourceFile.source);
    check("source binding changed", state, hold);
  }
  const observed = copy(added.before);
  delete observed.sourceFile.source.checksumSha256;
  observed.inspected = { source: copy(observed.sourceFile.source) };
  observed.observations = { source: selection.checksum };
  check(
    "current byte inspection without source hash",
    observed,
    added.expected,
  );
  const abandoned = copy(observed);
  abandoned.inspected.source.storageKey = "previous";
  check("old inspection of another object", abandoned, hold);
  const mismatched = copy(observed);
  mismatched.observations.source = "b".repeat(64);
  check("different bytes at inspection", mismatched, hold);
  const retained = copy(added.before);
  const created = added.canonical[0].asset;
  retained.asset[created.assetId] = created;
  check("verified prior source keeps its asset", retained, {
    ...added.expected,
    canonical: added.canonical.slice(1),
  });
  const conflicting = copy(retained);
  conflicting.asset[created.assetId].metadata.sourceFileId = "other";
  check(
    "existing asset has a different source",
    conflicting,
    error("content_held", "A component changed or is unavailable."),
  );
  await w("ordered rich writing", (values) => {
    add(values);
    values.d.objects[1].body = [
      { type: "paragraph", text: "First" },
      { type: "paragraph", text: "Next" },
    ];
  });
  await w(
    "held nested reference",
    (values) => {
      edit(values);
      values.work.root.body = [
        { type: "grouping", children: [{ type: "image", assetId: "removed" }] },
      ];
    },
    "content_held",
  );
  await w(
    "stored nested reference",
    (values) => {
      edit(values);
      values.work.root.body = [
        {
          type: "section",
          blocks: [{ type: "image", mediaId: "removed", assetId: "primary" }],
        },
      ];
    },
    "content_held",
  );
  await w("unrecognized node is outside body model", (values) => {
    edit(values);
    values.work.root.body = [
      { type: "group", children: [{ type: "image", assetId: "removed" }] },
    ];
  });
  await w(
    "restricted original",
    (values) => {
      add(values);
      values.sourceFile.source.restricted = true;
    },
    "content_held",
  );
  await w(
    "changed original",
    (values) => {
      add(values);
      values.sourceFile.source.checksumSha256 = "d".repeat(64);
    },
    "content_held",
  );
  await w(
    "withdrawn asset",
    (values) => {
      edit(values);
      values.assets.root[1].status = "pending";
    },
    "content_held",
  );
  await c("direct order and nested contents", ({ d }) => {
    d.changes.orderedIds = ["other", "direct"];
  });
  const grouping = await c("reviewed hierarchy replacement", ({ d }) => {
    d.hierarchy = { state: "draft", children: [ref("b")] };
    d.changes.orderedIds = ["other"];
  });
  assert.deepEqual(grouping.result.releaseScope, { workIds: ["other", "new"] });
  assert.equal(grouping.canonical.length, 3);
  await c(
    "self cycle",
    ({ d }) => {
      d.hierarchy = { state: "draft", children: [ref("root")] };
    },
    "hierarchy_cycle",
  );
  await c(
    "missing volume selection",
    ({ d }) => {
      d.settings.structure.collectionType = "gallery";
      d.hierarchy.state = "draft";
    },
    "hierarchy_required",
  );
}
