// The original handler owns the fixture results. Test each interrupted
// store separately, then compare the final draft and gallery transaction.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import sharp from "sharp";
import { publicationIdentityHash } from "@ubeeq/persistence";
import { ContentReleaseService } from "../packages/runtime/dist/content-releases.js";
import { ContentRepresentations } from "../packages/runtime/dist/content-representations.js";
import { unusedReleaseOperations } from "./verify-content-release-commands-rust.mjs";
const tenantId = "tenant",
  creatorId = "creator",
  scope = { tenantId, creatorId };
const copy = (x) => structuredClone(x);
const fail = () => {
  throw Error("Unexpected external operation");
};
const work = (id) => ({
  ...scope,
  workId: id,
  revision: 3,
  kind: "article",
  title: id,
  status: "draft",
  body: [
    { blockId: "a", type: "paragraph", text: "Rain 🌧 and cloud" },
    { blockId: "b", type: "quote", quote: "The next line" },
  ],
});
const target = (id) => ({ kind: "work", id, revision: 3 });
const group = { kind: "collection", id: "volume", revision: 4 };
const example = { kind: "text", start: 2, end: 21 };
const error = (status, code, message) => ({
  reply: {
    body: { code, message },
    status,
    headers: {
      "cache-control": "private, no-store",
      "content-type": "application/json; charset=utf-8",
    },
  },
  writes: [],
});
const checksum = (bytes) => createHash("sha256").update(bytes).digest("hex");
const picture = {
  id: "selected",
  role: "preview",
  targets: ["one"],
  operationId: "upload",
  sourceFileId: "photo",
  checksum: "b".repeat(64),
  state: "ready",
  provenance: "uploaded_prepared",
  filename: "sample.png",
  media: "image",
};
const promotional = {
  id: "promotion",
  role: "preview",
  targets: ["one"],
  operationId: "existing",
  existingWork: target("two"),
  state: "ready",
  provenance: "existing_work",
  filename: "writing",
  media: "article",
};
const galleryKey = (id) =>
  publicationIdentityHash([id, "preview-gallery"]).slice(0, 40);
function upload(v) {
  v.d.objects = [copy(picture)];
  const file = {
    objectKey: "private/sample.png",
    sizeBytes: 20,
    mimeType: "image/png",
    filename: "sample.png",
    checksumSha256: picture.checksum,
  };
  v.sourceFile.photo = {
    ...scope,
    storageKey: file.objectKey,
    originalFilename: file.filename,
    sourceKind: "image",
    sizeBytes: file.sizeBytes,
    mimeType: file.mimeType,
    fileId: "photo",
    uploadState: "ready",
    checksumSha256: picture.checksum,
  };
  v.uploadsById.photo = { ...file, privateReceipt: { revision: 3 } };
}
function addImage(v, bytes, id = "one") {
  const file = {
    objectKey: "private/picture",
    sizeBytes: bytes.length,
    mimeType: "image/png",
    filename: "Original.png",
    checksumSha256: checksum(bytes),
  };
  v.fullFiles.image = file;
  v.assets[id] = [
    {
      ...scope,
      assetId: "image",
      originalFilename: file.filename,
      storage: { objectKey: file.objectKey },
      kind: "image",
      status: "ready",
      mimeType: file.mimeType,
      sizeBytes: file.sizeBytes,
      checksumSha256: file.checksumSha256,
      attachment: {
        assetId: "image",
        workId: id,
        role: "content",
        altText: "Leaf",
        caption: "Lime",
      },
    },
  ];
  v.work[id].kind = "image";
  v.work[id].primaryAssetId = "image";
}
const premium = (v) => {
  v.d.settings.access = "premium";
  v.d.units.unshift(group);
};
const revoked = error(
  403,
  "access_denied",
  "Content preparation access denied.",
);
async function setup(fixture, bytes, configure) {
  const { service, store, atomic } = fixture();
  atomic.active = () => true;
  atomic.savePublication = fail;
  const d = await service.begin(creatorId, "owner", "start", {
    intent: "work",
  });
  d.settings.preview = "generated";
  d.units = [target("one")];
  d.title = "Draft";
  d.review = { id: "prior" };
  const v = {
    d,
    scope,
    work: { one: work("one"), two: work("two") },
    collection: {
      volume: {
        ...scope,
        collectionId: "volume",
        status: "draft",
        revision: 4,
        type: "volume",
      },
    },
    assets: { one: [], two: [] },
    sourceFile: {},
    uploadsById: {},
    fullFiles: {},
    renders: {},
    bindings: {},
    representations: {},
    organization: { revision: 5, folders: [] },
    recipes: { one: example, two: example },
    writes: [],
  };
  await configure(v);
  const repKey = service.kind(creatorId, "representation");
  for (const manifest of Object.values(v.representations))
    await atomic.put(repKey, manifest.id, manifest);
  await atomic.put(service.kind(creatorId), d.id, d);
  const storePut = atomic.put.bind(atomic);
  atomic.put = async (kind, id, value) => {
    if (kind === repKey) v.writes.push(copy(value));
    return storePut(kind, id, value);
  };
  Object.assign(store, {
    getWork: async (t, id) => copy(v.work[id]),
    getCreatorCollection: async (t, id) => copy(v.collection[id]),
    getCollectionOrganization: async () => copy(v.organization),
    getSourceFileById: async (id) => copy(v.sourceFile[id]),
    listCanonicalAssetsByWork: async (t, id) => copy(v.assets[id]),
    listPublicationsByWork: async (t, id) =>
      v.bindings[id]
        ? [
            {
              destination: "native",
              providerData: { contentRepresentation: copy(v.bindings[id]) },
            },
          ]
        : [],
    commitCollectionOrganization: async (input) => {
      assert.equal(v.commit, undefined);
      v.commit = copy(input);
      v.collection[input.collection.collectionId] = copy(input.collection);
    },
  });
  const privateBytes = new Map();
  const host = {
    isNativeDestination: (key) => key === "native",
    prepareImageRenditions: async () => [],
    inspectPublishingSource: async (a) => assert(v.fullFiles[a.assetId]),
    readPublishingSource: async (a) => {
      assert.equal(a.checksumSha256, checksum(bytes));
      return bytes;
    },
    originalFile: (a) => copy(v.fullFiles[a.assetId]),
    inspectOriginal: async (f) => v.uploadsById[f.fileId].checksumSha256,
    file: (f) => {
      const supplied = Object.values(v.uploadsById).find(
        (u) => u.objectKey === f.objectKey,
      );
      if (supplied) return { ...f, privateReceipt: supplied.privateReceipt };
      assert.equal(checksum(privateBytes.get(f.objectKey)), f.checksumSha256);
      return f;
    },
    creatorWatermark: async () => undefined,
    watermarkOverlay: fail,
    writePrivate: async (k, b, mime) => {
      assert.equal(mime, "image/png");
      privateBytes.set(k, b);
    },
    readPrivate: fail,
    canReadRepresentation: fail,
  };
  const representations = new ContentRepresentations(store, { tenantId }, host);
  const releases = new ContentReleaseService(
    service,
    fail,
    { ...unusedReleaseOperations(), collection: (c) => c },
    representations,
  );
  const input = () => {
    const { d, recipes, scope, writes, ...rest } = v;
    return copy({
      ...rest,
      home: "cell",
      editor: true,
      manager: true,
      active: true,
      draft: { [d.id]: d },
      action: "http",
      path: "/api/studio/content/workflows/" + d.id + "/previews",
      method: "POST",
      query: creatorId,
      payload: JSON.stringify({ expectedRevision: d.revision, recipes }),
    });
  };
  return { v, input, releases, representations, service, atomic, store };
}

export { setup as representationFixture, addImage, upload };

export async function compareRepresentations({ fixture, check }) {
  const bytes = await sharp({
    create: { width: 9, height: 3, channels: 3, background: "#234567" },
  })
    .png()
    .toBuffer();
  const run = async (name, configure, denied) => {
    const { v, input, releases } = await setup(fixture, bytes, configure);
    const data = input();
    const { d } = v;
    const send = () =>
      releases.preparePreviews(creatorId, d.id, d.revision, v.recipes);
    if (denied) {
      await assert.rejects(send(), (e) => {
        assert.equal(e.code, denied, e.stack);
        for (const output of v.writes) {
          if (!data.representations[output.id]) {
            check(name + " verified private output before rejection", data, {
              preview: { step: "store", representation: output },
            });
            data.representations[output.id] = output;
          }
        }
        check(name, data, error(e.status ?? 400, e.code, e.message));
        return true;
      });
      return;
    }
    const result = await send();
    assert.equal(result.review, undefined);
    assert.equal(result.revision, d.revision + 1);
    data.at = result.updatedAt;
    for (const output of v.writes) {
      for (const image of output.assets.filter(
        (a) => a.recipe.kind === "image",
      )) {
        // The renderer is a host port. Give Rust the inspected
        // private output receipt, never a client file descriptor.
        data.renders[image.sourceAssetId] = {
          recipe: image.recipe,
          file: image.file,
        };
      }
      if (!data.representations[output.id]) {
        check(name + " private store", data, {
          preview: { step: "store", representation: output },
        });
        check(
          name + " before commit access lost",
          { ...data, active: false },
          revoked,
        );
        data.representations[output.id] = output;
      }
    }
    const organization = v.commit ?? null;
    if (organization) {
      // Normalize only the two real clock samples in the same commit.
      const at = organization.collection.updatedAt;
      assert.equal(new Date(at).toISOString(), at);
      assert(Date.parse(at) <= Date.parse(result.updatedAt));
      for (const m of organization.members) {
        assert.equal(m.addedAt, at);
        m.addedAt = result.updatedAt;
      }
      if (!organization.expectedCollectionRevision)
        organization.collection.createdAt = result.updatedAt;
      organization.collection.updatedAt = result.updatedAt;
    }
    check(name + " after restart", data, {
      preview: { step: "apply", draft: result, organization },
    });
    check(name + " renewed authority", { ...data, editor: false }, revoked);
    const advanced = copy(data);
    advanced.draft[d.id] = result;
    check(
      name + " stale submission",
      advanced,
      error(
        409,
        "revision_conflict",
        "Save the current content unit before preparing previews.",
      ),
    );
    const conflict = copy(data);
    conflict.work.one.revision++;
    check(
      name + " stale Work",
      conflict,
      error(
        409,
        "revision_conflict",
        "A preview source changed. Refresh its content.",
      ),
    );
    return { data, result };
  };

  const plain = await run("UTF-16 excerpt across lines", () => {});
  await run("two excerpts", (v) => v.d.units.push(target("two")));
  await run("linked Work absent from direct units", (v) => {
    v.d.entry = { intent: "add", target: target("one") };
    v.d.units = [target("two")];
  });
  await run(
    "unmapped source",
    (v) => (v.d.settings.preview = "uploaded"),
    "preview_missing",
  );
  await run("stale source", (v) => v.work.one.revision++, "revision_conflict");
  await run(
    "foreign source",
    (v) => (v.work.one.creatorId = "other"),
    "revision_conflict",
  );
  await run("no saved units", (v) => (v.d.units = []), "revision_conflict");
  await run(
    "empty excerpt",
    (v) => (v.recipes.one = { kind: "text", start: 1, end: 1 }),
    "invalid_input",
  );
  await run(
    "excerpt crosses end",
    (v) => (v.recipes.one = { kind: "text", start: 1, end: 500 }),
    "invalid_input",
  );
  await run(
    "bad image bounds",
    (v) =>
      (v.recipes.one = { kind: "image", watermark: false, maxWidth: 10001 }),
    "invalid_input",
  );
  await run(
    "bad time range",
    (v) => (v.recipes.one = { kind: "time_range", startMs: 100, endMs: 1 }),
    "invalid_input",
  );
  await run(
    "time range unavailable",
    (v) => (v.recipes.one = { kind: "time_range", startMs: 100, endMs: 300 }),
    "unsupported_operation",
  );
  await run(
    "unsupported processor",
    (v) => (v.recipes.one = { kind: "unknown" }),
    "invalid_input",
  );
  await run(
    "no inferred independent generation",
    (v) => (v.recipes.one = { kind: "independent", regenerable: true }),
    "invalid_input",
  );
  const protectedGallery = await run("linked premium preview", premium);
  assert.equal(
    protectedGallery.result.units.at(-1).id,
    galleryKey(protectedGallery.result.id),
  );
  check(
    "manager lost before gallery commit",
    { ...protectedGallery.data, manager: false },
    error(
      403,
      "access_denied",
      "Collection management requires a Manager or administrator.",
    ),
  );
  const existing = (v, status = "draft") => {
    premium(v);
    const id = galleryKey(v.d.id);
    v.collection[id] = {
      ...scope,
      collectionId: id,
      type: "gallery",
      title: "Before",
      category: "free_preview",
      status,
      revision: 9,
      visibility: "private",
      createdAt: "2025-09-01T00:00:00.000Z",
      slug: "first",
      slugHistory: ["first"],
      relationships: { premiumCollectionIds: ["volume"] },
    };
    return v.collection[id];
  };
  await run("revise private gallery", existing);
  await run("live gallery remains unchanged", (v) => existing(v, "published"));
  await run(
    "wrong gallery owner",
    (v) => (existing(v).creatorId = "other"),
    "preview_missing",
  );
  await run(
    "wrong premium relationship",
    (v) => (existing(v).relationships.premiumCollectionIds = ["previous"]),
    "preview_missing",
  );
  const selected = await run("exact prepared upload", upload);
  await run("upload by intake identity", (v) => {
    upload(v);
    v.d.objects[0].targets = ["intake"];
    v.d.objects.push({ id: "intake", result: target("one"), role: "original" });
  });
  await run("preview aimed at collection", (v) => {
    upload(v);
    v.d.entry = { intent: "add", target: group };
    v.d.objects[0].targets = ["volume"];
  });
  await run("implicit target for an existing Work", (v) => {
    upload(v);
    v.d.entry = { intent: "add", target: target("one") };
    v.d.objects[0].targets = [];
  });
  for (const field of ["premium", "restricted"]) {
    await run(
      "blocked " + field,
      (v) => {
        upload(v);
        v.sourceFile.photo[field] = true;
      },
      "content_held",
    );
  }
  await run(
    "upload bytes changed",
    (v) => {
      upload(v);
      v.uploadsById.photo.checksumSha256 = "f".repeat(64);
    },
    "content_held",
  );
  await run(
    "prepared video",
    (v) => {
      upload(v);
      v.sourceFile.photo.mimeType = "video/mp4";
    },
    "unsupported_operation",
  );
  await run("independent writing", (v) => (v.d.objects = [promotional]));
  await run("independent image", (v) => {
    v.d.objects = [promotional];
    addImage(v, bytes, "two");
  });
  for (const empty of [false, true]) {
    await run("independent image with " + (empty ? "empty" : "absent") + " body", (v) => {
      v.d.objects = [promotional];
      if (empty) v.work.two.body = [];
      else delete v.work.two.body;
      addImage(v, bytes, "two");
    });
  }
  await run(
    "archived independent Work",
    (v) => {
      v.d.objects = [promotional];
      v.work.two.status = "archived";
    },
    "content_held",
  );
  const generated = await run("selected PNG", (v) => {
    addImage(v, bytes);
    v.recipes.one = {
      kind: "image",
      maxWidth: 4,
      maxHeight: 4,
      blur: 0.4,
      watermark: false,
    };
  });
  await run("default PNG", (v) => {
    addImage(v, bytes);
    v.recipes = {};
  });
  await run(
    "image processor on a document",
    (v) => {
      addImage(v, bytes);
      v.assets.one[0].kind = "document";
      v.recipes = {};
    },
    "unsupported_operation",
  );
  await run("saved upload on the same revision", (v) => {
    v.d.previews = copy(selected.result.previews);
    v.representations = copy(selected.data.representations);
    v.recipes = {};
  });
  const damaged = copy(plain.data);
  Object.values(damaged.representations)[0].body[0].text = "changed";
  check(
    "existing manifest digest collision",
    damaged,
    error(
      409,
      "revision_conflict",
      "This preparation changed. Reload its current draft before saving.",
    ),
  );
  const other = copy(selected.data);
  other.sourceFile.photo.cellId = "other";
  check(
    "foreign source cell",
    other,
    error(409, "content_held", "A prepared preview is unavailable or changed."),
  );
  const stale = error(
    409,
    "revision_conflict",
    "A preview source changed. Refresh its content.",
  );
  check(
    "Work moved to another cell",
    {
      ...plain.data,
      work: {
        ...plain.data.work,
        one: { ...plain.data.work.one, cellId: "another" },
      },
    },
    stale,
  );
  const transferred = copy(protectedGallery.data);
  transferred.collection.volume.cellId = "another";
  check("full collection moved to another cell", transferred, revoked);
  const foreignAttachment = copy(generated.data);
  foreignAttachment.assets.one[0].attachment.creatorId = "someone-else";
  check(
    "foreign attachment",
    foreignAttachment,
    error(409, "content_held", "A content component is unavailable."),
  );
  const untrusted = copy(generated.data);
  untrusted.renders.image.file.objectKey =
    untrusted.assets.one[0].storage.objectKey;
  check(
    "original in place of a rendered preview",
    untrusted,
    error(409, "content_held", "A prepared preview is unavailable or changed."),
  );
  const excess = copy(generated.data);
  excess.renders.image.file.width = 5;
  check(
    "oversized private rendition",
    excess,
    error(409, "content_held", "A prepared preview is unavailable or changed."),
  );
  const protectedSource = (v) => {
    addImage(v, bytes);
    const asset = v.assets.one[0];
    asset.metadata = { sourceFileId: "file" };
    v.sourceFile.file = {
      ...scope,
      fileId: "file",
      premium: true,
      uploadState: "ready",
      checksumSha256: asset.checksumSha256,
    };
  };
  const protectedPlacement = (v) =>
    (v.bindings.one = {
      manifest: { schemaVersion: 1, kind: "preview" },
      placements: { member: { kind: "full" } },
    });
  async function full(name, configure, protectedOutput = false, denied) {
    const { v, input, representations } = await setup(
      fixture,
      bytes,
      configure,
    );
    const data = {
      ...input(),
      action: "fullRepresentation",
      reference: target("one"),
      protected: protectedOutput,
    };
    const get = () => representations.full(v.work.one, protectedOutput);
    if (denied) {
      await assert.rejects(get(), (e) => {
        assert.equal(e.code, denied, e.stack);
        check(name, data, {
          code: e.code,
          message: e.message,
          status: e.status,
        });
        return true;
      });
      return;
    }
    const output = await get();
    check(name, data, { output });
    check(
      name + " foreign authority",
      { ...data, active: false },
      {
        code: "access_denied",
        message: "Content preparation access denied.",
        status: 403,
      },
    );
  }
  await full("body only", () => {});
  await full("verified original", (v) => addImage(v, bytes));
  await full("source-only attachment", (v) => {
    addImage(v, bytes);
    v.assets.one[0].attachment.role = "source";
  });
  await full("premium original", protectedSource, false, "access_unresolved");
  await full("approved premium output", protectedSource, true);
  await full(
    "protected placement",
    protectedPlacement,
    false,
    "access_unresolved",
  );
  await full(
    "missing body media",
    (v) => (v.work.one.body = [{ type: "image", assetId: "unknown" }]),
    false,
    "content_held",
  );
  await full(
    "deleted asset",
    (v) => {
      addImage(v, bytes);
      v.assets.one[0].deletedAt = "earlier";
    },
    false,
    "content_held",
  );
  await full(
    "unsupported image type",
    (v) => {
      addImage(v, bytes);
      v.assets.one[0].mimeType = "image/tiff";
    },
    false,
    "unsupported_operation",
  );
  await full(
    "unsupported movie",
    (v) => {
      addImage(v, bytes);
      v.assets.one[0].kind = "video";
    },
    false,
    "unsupported_operation",
  );
}
