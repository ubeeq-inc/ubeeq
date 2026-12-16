// Match the real HTTP handler and release readers without a live provider.
// The host doubles accept only the exact private keys in this read set.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import sharp from "sharp";
import { publicationIdentityHash } from "@ubeeq/persistence";
import { registerContentPreparationRoutes } from "../packages/runtime/dist/content-preparation-http.js";
import { ContentReleaseService } from "../packages/runtime/dist/content-releases.js";
import { ContentRepresentations } from "../packages/runtime/dist/content-representations.js";
import { ContentPreparationError } from "../packages/runtime/dist/content-preparations.js";
import { unusedReleaseOperations } from "./verify-content-release-commands-rust.mjs";

const fail = () => {
  throw Error("Unexpected operation");
};
const copy = (v) => structuredClone(v);
const digest = (bytes) => createHash("sha256").update(bytes).digest("hex");
const scope = { creatorId: "creator", tenantId: "tenant", cellId: "cell" };
const expiresAt = "2099-01-01T00:00:00.000Z";
const path = (id, review, output, component) =>
  "/api/studio/content/workflows/" +
  encodeURIComponent(id) +
  "/reviews/" +
  encodeURIComponent(review) +
  "/images/" +
  encodeURIComponent(output) +
  "/" +
  encodeURIComponent(component);
const privateReply = (status, body) => ({
  writes: [],
  reply: {
    status,
    body,
    headers: {
      "cache-control": "private, no-store",
      "content-type": "application/json; charset=utf-8",
    },
  },
});
const hidden = privateReply(404, {
  message: "The reviewed image is unavailable. Prepare a fresh review.",
});
const stale = privateReply(404, {
  code: "review_stale",
  message: "Prepare the current exact release to inspect this media.",
});
const denied = privateReply(403, {
  code: "access_denied",
  message: "Content preparation access denied.",
});

function response(method) {
  const reply = { status: 200, headers: {}, body: null };
  return {
    reply,
    status(status) {
      reply.status = status;
      return this;
    },
    setHeader(k, v) {
      reply.headers[k.toLowerCase()] = v;
      return this;
    },
    type(t) {
      return this.setHeader("content-type", t);
    },
    attachment(n) {
      assert.match(n, /^[a-z0-9.-]+$/i);
      return this.setHeader(
        "content-disposition",
        'attachment; filename="' + n + '"',
      );
    },
    json(body) {
      this.type("application/json; charset=utf-8");
      if (method !== "HEAD") reply.body = body;
    },
    send(bytes) {
      assert(Buffer.isBuffer(bytes));
      this.setHeader("content-length", String(bytes.length));
      if (method !== "HEAD") reply.body = [...bytes];
    },
  };
}

export async function compareReviewMedia({ fixture, check }) {
  const { service, store, atomic } = fixture();
  atomic.active = () => true;
  atomic.savePublication = fail;
  const d = await service.begin("creator", "owner", "open", { intent: "work" });
  const fingerprint = publicationIdentityHash({ ...d, review: undefined });
  d.review = {
    id: "review",
    workflowRevision: d.revision,
    fingerprint,
    expiresAt,
    blockers: [],
  };
  const png = await sharp({
    create: { width: 3, height: 2, channels: 3, background: "#6a7544" },
  })
    .png()
    .toBuffer();
  const pdf = Buffer.from("%PDF-1.4\nfixture\n%%EOF\n");
  const file = (key, bytes, mime, filename) => ({
    objectKey: key,
    sizeBytes: bytes.length,
    mimeType: mime,
    filename,
    checksumSha256: digest(bytes),
  });
  const image = file("private/approved", png, "image/png", "picture.png");
  const document = file(
    "private/document",
    pdf,
    "application/pdf",
    "notes.pdf",
  );
  const manifest = {
    schemaVersion: 1,
    subject: { kind: "work", id: "one", revision: 3 },
    kind: "full",
    assets: [
      {
        id: "image",
        kind: "image",
        sourceAssetId: "asset",
        sourceFileId: "file",
        sourceChecksum: digest(png),
        file: image,
      },
      {
        id: "document",
        kind: "document",
        sourceFileId: "attachment",
        sourceChecksum: digest(pdf),
        file: document,
      },
    ],
  };
  manifest.id = publicationIdentityHash(manifest);
  const output = manifest.id,
    announcement = "announcement-initial-news/board",
    connected = "connected-external";
  const release = {
    id: "review",
    draftId: d.id,
    revision: d.revision,
    reviewId: "review",
    creatorId: "creator",
    actorId: "owner",
    state: "prepared",
    fingerprint,
    outputs: [manifest],
    connected: [
      { id: "external", reviewed: { "chapter 1": "private/connected" } },
    ],
    announcementMedia: {
      initial: {
        "news/board": [
          { id: "staged", type: "image", mediaKey: "staged" },
          { id: "approved", type: "image", mediaKey: "known" },
          {
            id: "notes",
            type: "file",
            filename: "review.pdf",
            mediaKey: "manual",
          },
          { id: "text", type: "paragraph", mediaKey: "known" },
        ],
      },
    },
    announcementMediaFiles: [
      {
        mediaKey: "staged",
        privateKey: "private/staged",
        sizeBytes: png.length,
        mime: "image/png",
        checksum: digest(png),
      },
    ],
  };
  const raw = (bytes, mime = "image/png", filename) => ({
    bytes: [...bytes],
    mime,
    filename,
  });
  const source = (fileId, descriptor) => ({
    ...scope,
    fileId,
    uploadState: "ready",
    checksumSha256: descriptor.checksumSha256,
  });
  const base = {
    action: "http",
    home: "cell",
    editor: true,
    active: true,
    enabled: false,
    query: "creator",
    method: "GET",
    path: path(d.id, "review", output, "image"),
    draft: { [d.id]: d },
    release: { review: release },
    work: { one: { ...scope, workId: "one", revision: 3, status: "draft" } },
    asset: {
      asset: {
        ...scope,
        assetId: "asset",
        status: "ready",
        checksumSha256: digest(png),
        metadata: { sourceFileId: "file" },
      },
    },
    sourceFile: {
      file: source("file", image),
      attachment: source("attachment", document),
    },
    aliases: { known: "private/known", manual: "private/manual" },
    files: {
      [image.objectKey]: raw(png),
      [document.objectKey]: raw(pdf, "application/pdf"),
      "private/staged": raw(png),
      "private/known": raw(png),
      "private/connected": raw(png),
      "private/manual": raw(pdf, "application/pdf", "original.pdf"),
    },
  };
  let current,
    reads = 0;
  const read = (key) => {
    reads++;
    const row = current.files[key];
    if (!row) throw Error("private object is missing");
    return { ...row, bytes: Buffer.from(row.bytes) };
  };
  Object.assign(store, {
    getWork: async (t, id) => copy(current.work[id]),
    getCanonicalAsset: async (t, id) => copy(current.asset[id]),
    getSourceFileById: async (id) => copy(current.sourceFile[id]),
  });
  const representations = new ContentRepresentations(
    store,
    { tenantId: "tenant" },
    {
      isNativeDestination: fail,
      prepareImageRenditions: fail,
      readPublishingSource: fail,
      originalFile: fail,
      inspectOriginal: fail,
      creatorWatermark: fail,
      watermarkOverlay: fail,
      writePrivate: fail,
      file: fail,
      canReadRepresentation: async (work, ids) => {
        assert.equal(work.workId, "one");
        assert(ids.length);
        return !current.deny;
      },
      readPrivate: async (key, size, hash) => {
        const { bytes } = read(key);
        if (bytes.length !== size || digest(bytes) !== hash)
          throw Error("mismatch");
        return bytes;
      },
    },
  );
  const host = {
    ...unusedReleaseOperations(),
    readAnnouncementFile: async (key) => read(current.aliases[key]),
    readAnnouncementImage: async (key, max, mimes, allow) => {
      assert.equal(max, 10485760);
      assert.equal(allow, true);
      const row = read(current.aliases[key]);
      assert(mimes.includes(row.mime));
      return row;
    },
    readStagedAnnouncementMedia: async (row) => read(row.privateKey).bytes,
    contentPublishing: () => ({
      async media(commands, id, component) {
        const key = commands.find((row) => "connected-" + row.id === id)
          ?.reviewed[component];
        if (!key)
          throw new ContentPreparationError(
            "not_found",
            "The reviewed connected image is unavailable.",
            404,
          );
        const { bytes, mime } = read(key);
        return { bytes, file: { mimeType: mime } };
      },
    }),
  };
  const releaseService = new ContentReleaseService(
    service,
    fail,
    host,
    representations,
  );
  let handle;
  registerContentPreparationRoutes(
    {
      register(method, pattern, handler) {
        if (
          method === "get" &&
          pattern.endsWith("/images/:representationId/:componentId")
        )
          handle = handler;
      },
    },
    {
      actorId: () => "owner",
      access: async (req, res, id) =>
        current.active && current.editor && id === "creator",
      createService: (req, res, purpose) => {
        assert.equal(purpose, "review-media");
        return service;
      },
      createRelease: () => releaseService,
      enabled: () => false,
      durableDrafts: () => true,
      offerings: fail,
      announcementDestinations: fail,
      destinations: fail,
      managementUrl: fail,
    },
  );
  async function compare(
    name,
    id = output,
    component = "image",
    patch = () => {},
    status = 200,
    expectedReads = status === 200 ? 1 : 0,
  ) {
    current = copy(base);
    current.path = path(d.id, "review", id, component);
    patch(current);
    await atomic.put(service.kind("creator"), d.id, current.draft[d.id]);
    await atomic.put(
      service.kind("creator", "release"),
      "review",
      current.release.review,
    );
    const res = response(current.method);
    reads = 0;
    await handle(
      {
        query: { creatorId: current.query },
        params: {
          id: d.id,
          reviewId: "review",
          representationId: id,
          componentId: component,
        },
      },
      res,
    );
    assert.equal(res.reply.status, status, name);
    assert.equal(reads, expectedReads, name + " physical reads");
    assert(!JSON.stringify(res.reply).includes("private/"));
    check("review media " + name, current, { reply: res.reply, writes: [] });
  }
  function shared(v) {
    const row = v.release.review;
    const binding = (destinationId) => ({ settings: { destinationId } });
    row.announcementTrigger = {
      destinations: [binding("news/board"), binding("second")],
      followUp: { enabled: true, destinations: [binding("news/board")] },
    };
    const image = copy(row.announcementMedia.initial["news/board"][0]);
    row.announcementMedia.initial.second = [
      { ...image, alt: "Other destination" },
    ];
    row.announcementMedia.follow_up = {
      "news/board": [{ ...image, caption: "Reminder" }],
    };
    const file = row.announcementMediaFiles[0];
    row.announcementMediaFiles.push(copy(file), copy(file));
  }
  for (const id of [
    announcement,
    "announcement-initial-second",
    "announcement-follow_up-news/board",
  ]) {
    await compare("shared staged image " + id, id, "staged", shared);
    await compare("shared staged HEAD " + id, id, "staged", (v) => {
      shared(v);
      v.method = "HEAD";
    });
  }
  for (const [label, id, part] of [
    ["original", output, "image"],
    ["document", output, "document"],
    ["connected", connected, "chapter 1"],
    ["staged", announcement, "staged"],
    ["known", announcement, "approved"],
    ["attachment", announcement, "notes"],
  ]) {
    await compare(label, id, part);
    await compare(label + " HEAD", id, part, (v) => {
      v.method = "HEAD";
      v.path = v.path.slice(4) + "/";
    });
  }
  await compare("accepted review", output, "image", (v) => {
    v.draft[d.id].state = "accepted";
    v.draft[d.id].operationIds.push("accepted");
    v.release.review.state = "accepted";
  });
  for (const [name, id, part] of [
    ["missing output", "missing", "image"],
    ["missing component", output, "other"],
    ["unknown alias", announcement, "absent"],
    ["text block", announcement, "text"],
    ["connected missing", connected, "other"],
    ["connected unknown", "connected-none", "chapter 1"],
  ]) {
    await compare(name, id, part, undefined, 404);
  }
  for (const [name, patch] of [
    ["replaced review", (v) => (v.draft[d.id].review.id = "other")],
    [
      "expired",
      (v) => (v.draft[d.id].review.expiresAt = "2001-01-01T00:00:00.000Z"),
    ],
    ["release moved", (v) => (v.release.review.draftId = "other")],
    ["withheld", (v) => (v.deny = true)],
    ["missing work", (v) => (v.work = {})],
    ["asset transferred", (v) => (v.asset.asset.creatorId = "other")],
    ["asset processing", (v) => (v.asset.asset.status = "processing")],
    ["asset deleted", (v) => (v.asset.asset.deletedAt = "2026-11-01")],
    ["asset changed", (v) => (v.asset.asset.checksumSha256 = "b".repeat(64))],
    [
      "file changed",
      (v) => (v.sourceFile.file.checksumSha256 = "b".repeat(64)),
    ],
    ["file held", (v) => (v.sourceFile.file.restricted = true)],
    ["file not ready", (v) => (v.sourceFile.file.uploadState = "failed")],
    ["file transferred", (v) => (v.sourceFile.file.creatorId = "other")],
    [
      "HEAD error",
      (v) => {
        v.method = "HEAD";
        v.asset = {};
      },
    ],
  ])
    await compare(name, output, "image", patch, 404);
  await compare(
    "lost authority",
    output,
    "image",
    (v) => (v.editor = false),
    403,
  );
  await compare(
    "unrelated creator",
    output,
    "image",
    (v) => (v.query = "other"),
    403,
  );
  await compare(
    "missing storage",
    output,
    "image",
    (v) => (v.files = {}),
    404,
    1,
  );
  await compare(
    "changed storage",
    output,
    "image",
    (v) => (v.files[image.objectKey].bytes[0] ^= 1),
    404,
    1,
  );

  // Deliberately fail closed on damaged retained records and on races
  // after host I/O. These are additional Rust invariants.
  for (const [label, patch, expected = hidden] of [
    ...[
      [
        "different receipt",
        (r) => (r.announcementMediaFiles[2].checksum = "0".repeat(64)),
      ],
      [
        "other private key",
        (r) => (r.announcementMediaFiles[0].privateKey = "private/known"),
      ],
      ["other cell", (r) => (r.announcementMediaFiles[1].cellId = "elsewhere")],
      ["missing use", (r) => delete r.announcementMedia.initial.second],
      ["missing copy", (r) => r.announcementMediaFiles.pop()],
      ["unbound use", (r) => r.announcementTrigger.destinations.pop()],
      [
        "ambiguous binding",
        (r) =>
          r.announcementTrigger.destinations.push(
            copy(r.announcementTrigger.destinations[0]),
          ),
      ],
      [
        "wrong type",
        (r) => (r.announcementMedia.initial.second[0].type = "file"),
      ],
      [
        "duplicate block",
        (r) =>
          r.announcementMedia.initial["news/board"].push(
            copy(r.announcementMedia.initial["news/board"][0]),
          ),
      ],
    ].map(([label, alter]) => [
      "shared staged " + label,
      (v) => {
        v.path = path(d.id, "review", announcement, "staged");
        shared(v);
        alter(v.release.review);
      },
    ]),
    ["lost home", (v) => (v.home = "other"), denied],
    ["draft moved", (v) => (v.draft[d.id].cellId = "other"), stale],
    [
      "cross creator release",
      (v) => (v.release.review.creatorId = "other"),
      stale,
    ],
    [
      "cross tenant release",
      (v) => (v.release.review.tenantId = "other"),
      stale,
    ],
    ["wrong cell release", (v) => (v.release.review.cellId = "other"), stale],
    [
      "malformed expiry",
      (v) => (v.draft[d.id].review.expiresAt = "not a date"),
      stale,
    ],
    ["expiry during read", (v) => (v.after = expiresAt), stale],
    ["altered draft", (v) => (v.draft[d.id].title = "changed"), stale],
    ["changed workflow revision", (v) => v.draft[d.id].revision++, stale],
    ["wrong release revision", (v) => v.release.review.revision++, stale],
    [
      "ambiguous staging",
      (v) => {
        v.path = path(d.id, "review", announcement, "staged");
        v.release.review.announcementMediaFiles = {};
      },
    ],
    [
      "fingerprint mismatch",
      (v) => (v.release.review.fingerprint = "b".repeat(64)),
      stale,
    ],
    ["review mismatch", (v) => (v.release.review.reviewId = "other"), stale],
    ["cross tenant work", (v) => (v.work.one.tenantId = "other")],
    ["archived work", (v) => (v.work.one.archivedAt = "today")],
    ["cross cell asset", (v) => (v.asset.asset.cellId = "other")],
    ["asset replaced", (v) => (v.asset.asset.replacedByAssetId = "other")],
    ["source rebound", (v) => (v.asset.asset.metadata.sourceFileId = "other")],
    ["cross tenant file", (v) => (v.sourceFile.file.tenantId = "other")],
    ["cross cell file", (v) => (v.sourceFile.file.cellId = "other")],
    [
      "manifest tampering",
      (v) =>
        (v.release.review.outputs[0].assets[0].file.objectKey =
          "private/known"),
    ],
    [
      "duplicate manifest",
      (v) => v.release.review.outputs.push(copy(manifest)),
    ],
    ["host limit", (v) => (v.maximum = png.length - 1)],
    ["changed MIME", (v) => (v.files[image.objectKey].mime = "image/gif")],
    [
      "staged checksum",
      (v) => {
        v.path = path(d.id, "review", announcement, "staged");
        v.files["private/staged"].bytes[0] ^= 1;
      },
    ],
    [
      "staged collision",
      (v) => {
        v.path = path(d.id, "review", announcement, "staged");
        v.release.review.announcementMediaFiles.push(
          copy(release.announcementMediaFiles[0]),
        );
      },
    ],
    [
      "unsafe filename",
      (v) => {
        v.path = path(d.id, "review", announcement, "notes");
        v.release.review.announcementMedia.initial["news/board"][2].filename =
          "bad\r\nName";
      },
    ],
    [
      "unsafe type",
      (v) => {
        v.path = path(d.id, "review", announcement, "approved");
        v.files["private/known"].mime = "image/svg+xml";
      },
    ],
    [
      "untrusted header",
      (v) => {
        v.path = path(d.id, "review", announcement, "notes");
        v.files["private/manual"].mime = "text/plain\nBad";
      },
    ],
  ]) {
    const v = copy(base);
    patch(v);
    check("review media " + label, v, expected);
  }
  for (const bad of [
    (v) => (v.method = "POST"),
    (v) => (v.path += "/unexpected"),
    (v) => (v.path = v.path.replace("/images/", "/files/")),
  ]) {
    const v = copy(base);
    bad(v);
    check("unrelated path", v, { handled: false });
  }
}
