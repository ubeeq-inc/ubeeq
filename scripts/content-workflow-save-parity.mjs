// Compare the real service at each commit. Interrupt after the last
// child, resume by workflow ID, then replay after a later draft edit.
import assert from "node:assert/strict";
import { publicationIdentityHash as hash } from "@ubeeq/persistence";
import { ContentWorkflowService } from "@ubeeq/runtime/content-preparations";

export async function compareChildren({
  source,
  now,
  host,
  add,
  object,
  settings,
}) {
  const { creatorId, tenantId, id } = source;
  const body = {
    operationId: "private-save",
    expectedRevision: source.revision,
  };
  const finish = hash([body.operationId, "complete"]);
  let commits = 0,
    complete = 0,
    failures = 0,
    finished = 0,
    resumes = 0;
  const photo = (index, role = "original", targets = [], media = "image") => ({
    ...object("Café #" + index + ".jpg", index, role),
    targets,
    media,
    sourceFileId: "file-" + index,
    checksum: "c".repeat(64),
  });
  const article = (index, extra = {}) => ({
    ...object("Story " + index + ".txt", index),
    provenance: "authored",
    media: "article",
    text: "A private draft",
    ...extra,
  });
  const workId = (item) => hash([id, item]).slice(0, 40);
  const common = {
    creatorId,
    tenantId,
    revision: 5,
    status: "draft",
    title: "Existing",
    kind: "image",
    slug: "existing",
    slugHistory: ["existing"],
    createdAt: source.createdAt,
    updatedAt: source.updatedAt,
    tags: [],
    aiDisclosure: "none",
    contentRating: "general",
  };
  async function fixture(objects, options = {}) {
    const snapshot = {
      ...source,
      arrangement: "work",
      arrangementConfirmed: true,
      objects,
      ...options.patch,
    };
    let draft = structuredClone(snapshot),
      operation,
      receipt,
      current;
    const works = structuredClone(options.works ?? {}),
      assets = structuredClone(options.assets ?? {}),
      collections = structuredClone(options.collections ?? {});
    const files = {},
      children = {},
      ids = [],
      writes = [];
    for (const item of objects)
      if (item.sourceFileId) {
        const fileId = item.sourceFileId;
        files[fileId] = {
          fileId,
          creatorId,
          storageKey: creatorId + "/originals/" + fileId + "/source",
          sizeBytes: 23,
          checksumSha256: item.checksum,
          sourceKind: item.media,
          mimeType: "application/octet-stream",
          originalFilename: item.filename,
          uploadState: "ready",
          restricted: false,
          metadata: { label: "kept" },
        };
      }
    for (const [key, value] of Object.entries(options.file ?? {})) {
      files[key] = value ? { ...files[key], ...value } : null;
    }
    const stop = Symbol("end of children");
    let interrupted = false,
      finishedReceipt,
      organization,
      writesAfterSave = 0;
    const state = {
      revision: 7,
      mappings: [],
      pending: [],
      observations: [],
      workPublicationHistory: { old: now },
    };
    const result = () =>
      structuredClone({
        draft,
        operation,
        receipt: finishedReceipt,
        receiptId: finish,
        organization: organization ?? null,
      });

    const bucket = (k) => {
      assert.ok(
        k.startsWith("content-workflow:" + tenantId + ":" + creatorId + ":"),
      );
      return k.split(":").at(-1);
    };
    const input = () =>
      structuredClone({
        command: "save-child",
        now,
        body,
        receipt,
        children,
        draft,
        operation,
        works,
        assets,
        collections,
        files,
      });
    const atomic = {
      supportsConditionalTransactions: true,
      run: async (run) => run(),
      list: async (k) => {
        if (bucket(k) === "operation") return structuredClone([operation]);
        assert.equal(bucket(k), "preset");
        return [];
      },
      get: async (k, key) => {
        if (bucket(k) === "operation") {
          assert.equal(key, body.operationId);
          return structuredClone(operation);
        }
        if (bucket(k) === "draft") {
          assert.equal(key, id);
          return structuredClone(draft);
        }
        assert.equal(bucket(k), "receipt");
        if (key === body.operationId) {
          return structuredClone(receipt);
        }
        if (children[key]) return structuredClone(children[key]);
        if (key === finish && finishedReceipt)
          return structuredClone(finishedReceipt);
        assert.equal(current, undefined);
        if (key === finish) {
          if (!interrupted) {
            interrupted = true;
            throw stop;
          }
          if (snapshot.entry.target?.kind === "work") {
            ids.push(
              ...objects
                .filter(
                  (o) =>
                    o.role === "original" && !o.result && !o.existingCollection,
                )
                .map((o) => o.id),
            );
            ids.push(
              ...objects
                .filter(
                  (o) => ["cover", "attachment"].includes(o.role) && !o.result,
                )
                .map((o) => o.id),
            );
          }
          add(input(), { assembled: ids });
          complete++;
          current = { ...input(), stage: "complete", state };
          return;
        }
        assert.equal(children[key], undefined);
        current = input();
        return undefined;
      },
      put: async (k, key, value) => {
        const kind = bucket(k);
        if (finishedReceipt) writesAfterSave++;
        if (kind === "draft") {
          assert.equal(key, id);
          draft = structuredClone(value);
          return;
        }
        if (kind === "operation") {
          assert.equal(key, body.operationId);
          operation = structuredClone(value);
          return;
        }
        assert.equal(kind, "receipt");
        if (key === body.operationId) {
          assert.equal(value.result.state, "accepted");
          assert.deepEqual(value.result, operation);
          receipt = structuredClone(value);
          return;
        }
        if (key === finish) {
          assert.equal(operation.state, "completed");
          assert.deepEqual(value.result, draft);
          finishedReceipt = structuredClone(value);
          return;
        }
        const result = structuredClone({ draft, child: key, record: value });
        const item = objects.find(
          (o) => hash([body.operationId, o.id]) === key,
        );
        assert.ok(item);
        if (!item.existingCollection) {
          const workId = value.result.id;
          ids.push(workId);
          if (!item.existingWork) {
            result.work = structuredClone(works[workId]);
            result.assets = writes.splice(0);
          }
        }
        assert.equal(writes.length, 0);
        add(current, result);
        commits++;
        current = undefined;
        children[key] = structuredClone(value);
      },
    };
    const store = {
      publicationAtomic: atomic,
      getCreatorById: async () => ({ creatorId, status: "active" }),
      getWork: async (t, id) => {
        assert.equal(t, tenantId);
        return structuredClone(works[id]);
      },
      getCreatorCollection: async (t, id) => {
        assert.equal(t, tenantId);
        return structuredClone(collections[id]);
      },
      getCollectionOrganization: async (t, c) => {
        assert.equal(t, tenantId);
        assert.equal(c, creatorId);
        return structuredClone(state);
      },
      commitCollectionOrganization: async (data) => {
        assert.equal(organization, undefined);
        assert.equal(data.expectedRevision, state.revision);
        const key = data.collection.collectionId;
        assert.equal(
          data.expectedCollectionRevision,
          collections[key]?.revision ?? 0,
        );
        organization = structuredClone(data);
        collections[key] = structuredClone(data.collection);
      },
      listWorksByCreator: async () => Object.values(works),
      createWork: async (row) => {
        assert.ok(current);
        assert.equal(works[row.workId], undefined);
        works[row.workId] = structuredClone(row);
      },
      getSourceFileById: async (id) => files[id],
      listCanonicalAssetsByWork: async (t, id) => {
        assert.equal(t, tenantId);
        return assets[id] ?? [];
      },
      commitWorkRevision: async (row, prior) => {
        assert.equal(works[row.workId].revision, prior);
        assert.equal(row.revision, prior + 1);
        works[row.workId] = structuredClone(row);
      },
      commitAssetAttachment: async ({
        work,
        asset,
        attachment,
        previousRevision,
      }) => {
        await store.commitWorkRevision(work, previousRevision);
        (assets[work.workId] ??= []).push(asset);
        writes.push({ asset, attachment });
      },
    };
    const service = new ContentWorkflowService(
      store,
      { tenantId },
      {
        ...host,
        defaultSettings: () => structuredClone(source.settings),
        recordImageCompatibility: async (work, asset, actor) => {
          assert.equal(actor, snapshot.actorId);
          assert.deepEqual(writes.at(-1).asset, asset);
          writes.at(-1).compatibility = structuredClone(work);
        },
        contentMetadataWork: async (work, profile) => {
          assert.deepEqual(profile, settings.metadata);
          return { ...work, description: "Saved description" };
        },
      },
      () => now,
    );
    try {
      await service.saveDraft(
        creatorId,
        id,
        body.expectedRevision,
        body.operationId,
      );
      assert.fail("A complete save must reach the final transaction");
    } catch (error) {
      if (error === stop) {
        try {
          options.onResume?.(works);
          const response = await service.resume(creatorId, id);
          assert.equal(options.fail, undefined);
          assert.ok(finishedReceipt);
          assert.deepEqual(response, draft);
          add(current, result());
          finished++;
          current = undefined;
          const settled = structuredClone(response);
          draft.title = "An unrelated later edit";
          draft.revision++;
          const replay = await service.saveDraft(
            creatorId,
            id,
            body.expectedRevision,
            body.operationId,
          );
          assert.deepEqual(replay, settled);
          assert.equal(draft.title, "An unrelated later edit");
          assert.equal(writesAfterSave, 0);
          add(
            { ...input(), stage: "replay", completed: finishedReceipt },
            { response: replay },
          );
          resumes++;
          return;
        } catch (failure) {
          if (!options.fail) throw failure;
          error = failure;
        }
      }
      assert.ok(
        current && error.code && error.code === options.fail,
        error.stack,
      );
      add(current, {
        status: error.status ?? 409,
        code: error.code,
        message: error.message,
      });
      failures++;
    }
  }
  const one = photo(1),
    two = photo(2),
    work = workId("work");
  const separate = { arrangement: "separate_works" };
  await fixture([one]);
  await fixture([one, two]);
  await fixture([
    one,
    photo(2, "original", [], "video"),
    photo(3, "attachment", ["image-1"], "audio"),
  ]);
  await fixture([
    one,
    photo(3, "cover"),
    photo(4, "attachment", [], "article"),
  ]);
  await fixture([
    one,
    photo(3, "cover", [work]),
    photo(4, "attachment", ["image-1"]),
  ]);
  await fixture([one, photo(3, "preview", ["image-1"]), photo(4, "excluded")]);
  await fixture([one, photo(2, "original", [], "audio")], {
    patch: { arrangement: "collection" },
  });
  await fixture([one, two], { patch: separate });
  await fixture([one, two, photo(3, "cover", ["image-1", "image-2"])], {
    patch: separate,
  });
  await fixture([article(1)]);
  await fixture([
    article(2, {
      body: [
        { type: "paragraph", text: "one", blockId: "ignored" },
        { type: "paragraph", text: "two" },
      ],
    }),
  ]);
  await fixture([article(1), article(2), article(3)]);
  await fixture([article(1), photo(2, "attachment")]);
  await fixture([one], {
    patch: { settings: { ...source.settings, metadata: settings.metadata } },
  });
  for (const title of [
    "夏",
    "Ⅳ Café—Book",
    "x".repeat(139) + " α b",
    "Ｆｕｌｌ Width!",
  ])
    await fixture([one], { patch: { title } });
  const ref = { kind: "work", id: "prior", revision: 5 };
  const linked = {
    ...object("Linked", 4),
    provenance: "existing",
    state: "reference",
    existingWork: ref,
  };
  await fixture([linked], { works: { prior: { ...common, workId: "prior" } } });
  await fixture([linked, two], {
    patch: separate,
    works: { prior: { ...common, workId: "prior" } },
  });
  const collection = {
    ...object("Volume", 4),
    provenance: "existing",
    state: "reference",
    existingCollection: { kind: "collection", id: "book", revision: 5 },
  };
  await fixture([collection, one], {
    patch: {
      arrangement: "collection",
      settings: {
        ...source.settings,
        structure: { collectionType: "volume", cover: "none", order: "intake" },
      },
    },
    collections: { book: { ...common, collectionId: "book" } },
  });
  const edit = (target, more = {}) => ({
    entry: { intent: "add", target },
    units: [target],
    changes: {
      id: "changes",
      target,
      orderedIds: ["prior"],
      additions: [],
      state: "applied",
      replacements: [],
      ...more,
    },
  });
  const priorWork = { prior: { ...common, workId: "prior" } };
  await fixture([one, photo(2, "cover")], {
    patch: edit(ref),
    works: priorWork,
  });
  await fixture([one, photo(2, "cover"), photo(3, "attachment")], {
    patch: edit(ref, { primaryId: "prior", additions: [one.id] }),
    works: priorWork,
  });
  await fixture([{ ...one, result: ref }, photo(2, "attachment")], {
    patch: edit(ref),
    works: priorWork,
  });
  await fixture([one], {
    patch: edit(ref, { additions: [one.id] }),
    works: priorWork,
  });
  await fixture([one], {
    patch: edit(ref),
    works: priorWork,
    onResume: (dictionary) => delete dictionary.prior,
    fail: "not_found",
  });
  await fixture([one], {
    patch: edit(ref),
    works: priorWork,
    onResume: (dictionary) => dictionary.prior.revision++,
    fail: "revision_conflict",
  });
  const book = { kind: "collection", id: "book", revision: 5 };
  const books = { book: { ...common, collectionId: "book" } };
  await fixture([one, two], {
    patch: { ...edit(book), arrangement: "collection" },
    collections: books,
  });
  const group = workId("collection"),
    create = { arrangement: "collection", title: "Café 冬" };
  await fixture([one, two], { patch: create });
  await fixture([one, article(2)], { patch: create });
  await fixture([linked, { ...linked, id: "copy" }], {
    patch: create,
    works: priorWork,
  });
  const volume = {
    ...create,
    settings: {
      ...source.settings,
      structure: { collectionType: "volume", cover: "none", order: "intake" },
    },
    hierarchy: { state: "draft", children: [book] },
  };
  await fixture([collection, one], { patch: volume, collections: books });
  await fixture([{ ...collection, role: "excluded" }, one], {
    patch: volume,
    collections: books,
  });
  const existing = {
    ...common,
    collectionId: group,
    type: "collection",
    coverAssetId: "old",
    visibility: "private",
  };
  await fixture([one, two], {
    patch: create,
    collections: { [group]: existing },
  });
  await fixture([article(1)], {
    patch: create,
    collections: { [group]: existing },
  });
  await fixture([one], {
    patch: create,
    collections: { [group]: { ...existing, status: "published" } },
    fail: "revision_conflict",
  });

  const prior = { ...common, workId: work };
  await fixture([one], { works: { [work]: prior } });
  await fixture([article(1)], {
    works: {
      [work]: {
        ...prior,
        title: source.title,
        body: [{ blockId: "image-1", type: "paragraph", text: "preserved" }],
      },
    },
  });
  await fixture([one], {
    works: { [work]: { ...prior, title: source.title } },
    assets: {
      [work]: [
        {
          assetId: hash([work, one.sourceFileId]).slice(0, 40),
          tenantId,
          creatorId,
          status: "ready",
          metadata: { sourceFileId: one.sourceFileId },
          storage: { objectKey: creatorId + "/originals/file-1/source" },
          checksumSha256: one.checksum,
        },
      ],
    },
  });
  for (const patch of [
    null,
    { creatorId: "other" },
    { restricted: true },
    { uploadState: "pending" },
    { checksumSha256: "d".repeat(64) },
  ]) {
    await fixture([one], { file: { "file-1": patch }, fail: "content_held" });
    await fixture([one, photo(2, "cover")], {
      file: { "file-2": patch },
      fail: "content_held",
    });
  }
  await fixture([linked], { fail: "not_found" });
  await fixture([linked], {
    works: { prior: { ...common, workId: "prior", revision: 9 } },
    fail: "revision_conflict",
  });
  await fixture([one], {
    works: { [work]: { ...prior, status: "published" } },
    fail: "revision_conflict",
  });
  console.log(
    "Compared",
    commits,
    "save children,",
    complete,
    "assembled sequences,",
    finished,
    "completions,",
    resumes,
    "replays and",
    failures,
    "denials.",
  );
}
