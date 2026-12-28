// Compare public replies and private snapshots against the release service.
// All publisher and provider entry points fail the test if touched.
import assert from "node:assert/strict";
import sharp from "sharp";
import { compareAcceptance } from "./verify-release-acceptance-rust.mjs";
import {
  checkOffer,
  protect,
  offerOracle,
  compareProtected,
} from "./verify-protected-release-review-rust.mjs";
import {
  targetOracle,
  expectedTargets,
  compareTargets,
  configure as targets,
} from "./verify-release-targets-rust.mjs";
import { defaultCollectionAnnouncementPreferences } from "@ubeeq/core";
import { publicationIdentityHash } from "@ubeeq/persistence";
import { ContentReleaseService } from "../packages/runtime/dist/content-releases.js";
import { unusedReleaseOperations } from "./verify-content-release-commands-rust.mjs";
import {
  addImage,
  upload,
  representationFixture,
} from "./verify-content-representations-rust.mjs";

const creatorId = "creator",
  tenantId = "tenant",
  actorId = "owner";
const copy = structuredClone;
const reply = (body, status = 200) => ({
  body,
  status,
  headers: {
    "cache-control": "private, no-store",
    "content-type": "application/json; charset=utf-8",
  },
});
const failure = (status, code, message) => ({
  reply: reply({ code, message }, status),
  writes: [],
});
const unavailable = failure(
  503,
  "unavailable",
  "Content preparation is temporarily unavailable.",
);
const denied = failure(
  403,
  "access_denied",
  "Content preparation access denied.",
);
const conflict = failure(
  409,
  "revision_conflict",
  "This preparation changed. Reload its current draft before saving.",
);
const schedule = {
  instant: "2099-06-06T18:00:00.000Z",
  timeZone: "Etc/UTC",
  localDateTime: "2099-06-06T18:00:00",
  offsetMinutes: 0,
};
const target = (id) => ({ kind: "work", id, revision: 3 });
const live = {
  publicationId: "public",
  workId: "one",
  destination: "native",
  status: "live",
  visibility: "public",
  sync: { localRevision: 2 },
  metadataOverrides: { title: "Public title" },
};
const choosePreview = (v) => {
  v.d.settings.publishDestinations[0].representation = "preview";
};
function stored(v) {
  choosePreview(v);
  const subject = copy(v.d.units[0]);
  const row = {
    schemaVersion: 1,
    subject,
    kind: "preview",
    relationshipId: "text",
    assets: [],
    body: [{ blockId: "intro", type: "paragraph", text: "Reviewed excerpt" }],
  };
  row.id = publicationIdentityHash(row);
  v.representations[row.id] = row;
  v.d.previews = [
    {
      id: "text",
      revision: 1,
      target: subject,
      components: [],
      representationIds: [row.id],
    },
  ];
  return row;
}
function publishedPreview(v) {
  const manifest = stored(v);
  v.d.previews = [];
  v.representations = {};
  v.bindings.one = { manifest };
  v.publications.one = [
    { ...live, providerData: { contentRepresentation: v.bindings.one } },
  ];
}
function grouping(v) {
  const collection = { kind: "collection", id: "volume", revision: 4 };
  v.d.units.unshift(collection);
  v.d.arrangement = "collection";
  v.collection.section = {
    ...v.scope,
    collectionId: "section",
    slug: "section",
    status: "draft",
    type: "collection",
    revision: 2,
  };
  v.d.hierarchy = {
    state: "applied",
    children: [collection, { kind: "collection", id: "section", revision: 2 }],
  };
  for (const id of ["section", "b", "A", "a", "_", "-", "nested"]) {
    v.collection[id] = {
      ...v.collection.section,
      collectionId: id,
      slug: id,
      type: id === "b" ? "volume" : "collection",
      volumeIds: [id === "nested" ? "b" : "volume"],
    };
    v.children[id] = [
      { workId: "one", collectionId: id, position: 0, addedAt: v.d.createdAt },
    ];
  }
}
async function run(
  fixture,
  check,
  bytes,
  label,
  configure = () => {},
  expectedError,
  acceptance,
) {
  const { v, service, store, atomic, representations, input } =
    await representationFixture(fixture, bytes, async (v) => {
      v.d.settings.announce.mode = "off";
      v.d.settings.preview = "none";
      v.creator = {
        tenantId,
        creatorId,
        status: "active",
        slug: "art",
        name: "Artist",
      };
      v.rulesRevision = 5;
      v.publications = {};
      v.children = {};
      v.work.one.slug = "one";
      v.work.two.slug = "two";
      v.collection.volume.slug = "volume";
      v.actionName = "publish";
      await configure(v);
    });
  const d = v.d,
    at = d.createdAt;
  const payload = {
    action: v.actionName,
    expectedRevision: v.expectedRevision ?? d.revision,
    recipes: v.recipes,
    creatorId: "forged",
    actorId: "forged",
    reviewId: "forged",
    releaseId: "forged",
    destinations: ["forged"],
    scheduledAt: at,
  };
  const snapshot = {
    ...input(),
    nativeReview: true,
    ...(v.offers ? { offers: copy(v.offers) } : {}),
    at,
    path:
      (v.short ? "/studio" : "/api/studio") +
      "/content/workflows/" +
      d.id +
      "/review",
    payload: JSON.stringify(payload),
    context: { collections: Object.values(v.collection) },
  };
  const draftKey = service.kind(creatorId);
  const releaseKey = service.kind(creatorId, "release");
  const put = atomic.put.bind(atomic);
  const writes = [];
  atomic.put = async (kind, id, value) => {
    assert([draftKey, releaseKey].includes(kind), kind);
    writes.push(
      kind === draftKey ? { draft: copy(value) } : { release: copy(value) },
    );
    await put(kind, id, value);
  };
  Object.assign(store, {
    getCreatorById: async (id) => (id === creatorId ? copy(v.creator) : null),
    listPublicationsByWork: async (tenant, id) => {
      assert.equal(tenant, tenantId);
      return copy(v.publications[id] ?? []);
    },
    listCreatorCollections: async (tenant, id) => {
      assert.equal(id, creatorId);
      return copy(Object.values(v.collection));
    },
    listCollectionWorks: async (tenant, id) => copy(v.children[id] ?? []),
  });
  const trace = [];
  if (v.origin) service.config.appOrigin = v.origin;
  store.getCanonicalAsset = async (t, id) => copy(v.asset?.[id]);
  const host = {
    ...unusedReleaseOperations(),
    ...(v.offers ? offerOracle(v) : {}),
    isNativeDestination: (key) => key === "native",
    contentPublishing: () => undefined,
    announcementDestinations: async () => copy(v.destinations ?? []),
    announcementRules: async () => ({ revision: v.rulesRevision }),
    announcementKnownLinks: async () => ({
      links: v.primary ? [v.primary] : [],
    }),
    stageAnnouncementMedia: async (run) => ({
      value: await run(),
      files: copy(v.files ?? []),
    }),
    pinCollectionAnnouncementMedia: async () => ({
      blocks: copy(v.blocks ?? []),
    }),
    parseAnnouncement: (document, works) => {
      trace.push(["parse", copy(document), copy(works)]);
      return {
        ...copy(document),
        text: "Saved announcement text",
        ...(document.url ? { primary: { url: document.url } } : {}),
      };
    },
    validateAnnouncement: async (content, selected, id, rules) => {
      assert.equal(id, creatorId);
      trace.push(["validate", copy(content), copy(selected), rules]);
    },
    ...(v.targeted ? targetOracle(v, store, snapshot, trace) : {}),
    ...(v.activation
      ? {
          announcementActivation: {
            stageOwnership: assert.fail,
            prepare: assert.fail,
          },
          prepareAnnouncementMediaAcceptance: assert.fail,
        }
      : {}),
  };
  const releases = new ContentReleaseService(
    service,
    async (work) => work.workId !== v.held,
    host,
    representations,
  );
  let body;
  try {
    body = await releases.prepare(
      creatorId,
      d.id,
      payload.expectedRevision,
      payload.action,
      v.recipes,
      actorId,
    );
  } catch (error) {
    if (!expectedError || !error.status) throw error;
    assert.equal(error.code, expectedError, label);
    assert(!writes.some((row) => row.release));
    check(label, snapshot, failure(error.status, error.code, error.message));
    return;
  }
  assert(!expectedError, label);
  assert.deepEqual(
    writes.map((o) => Object.keys(o)[0]),
    ["draft", "draft", "release"],
  );
  // Coalesce the two draft updates into the final conditional commit.
  const [, final, { release }] = writes;
  assert.deepEqual(final.draft, body.draft);
  assert.equal(release.id, body.review.id);
  assert.equal(release.actorId, actorId);
  assert.equal(release.state, "prepared");
  assert(!("operationId" in release));
  assert(Number.isFinite(Date.parse(release.createdAt)));
  release.createdAt = at;
  snapshot.nonce = release.id;
  if (v.offers) checkOffer(v, body, release);
  if (v.targeted) expectedTargets(v, snapshot, body, release, trace);
  else if (d.settings.announce.mode === "draft") {
    const link = v.primary ?? {
      url:
        v.origin.replace(/\/$/, "") +
        "/creators/art/" +
        (d.units[0].kind === "collection" ? "collections/" : "works/") +
        d.units[0].id,
      label: "View content",
    };
    const spec = {
      template:
        d.settings.announce.template ??
        defaultCollectionAnnouncementPreferences("Etc/UTC").initial.template,
      values: {
        "collection.title": d.title,
        "collection.description": "",
        "creator.name": v.creator.name,
        "primaryLink.url": link.url,
        "primaryLink.label": link.label,
        "release.newWorkCount": d.units.filter((u) => u.kind === "work").length,
      },
    };
    snapshot.rendered = {
      base: trace[0][1].document.blocks.slice(
        0,
        trace[0][1].document.blocks.length - (v.blocks?.length ?? 0),
      ),
    };
    snapshot.expectedTrace = [["render", spec], ...trace];
    assert.equal(release.purpose, undefined);
    assert.equal(release.announcementTrigger.behaviour, "off");
    assert.equal(body.release.announcementPreviews.length, 1);
  }
  assert.doesNotMatch(
    JSON.stringify(body.release),
    /privateReceipt|objectKey|privateKey|providerData|storageKey|checksumSha256|fullOutputs|creatorFingerprint|private\//,
  );
  for (const out of release.outputs) {
    for (const asset of out.assets) {
      if (asset.recipe?.kind === "image" && out.kind === "preview")
        snapshot.renders[asset.id] = { recipe: asset.recipe, file: asset.file };
    }
  }
  check(label, snapshot, { reply: reply(body), writes: [final, { release }] });
  if (acceptance)
    await acceptance({
      atomic,
      service,
      releases,
      host,
      put,
      snapshot,
      check,
      v,
      body,
      release,
      failure,
      denied,
      unavailable,
    });
  return snapshot;
}
export async function compareNativeReleaseReviews({ fixture, check }) {
  const bytes = await sharp({
    create: { width: 4, height: 5, channels: 3, background: "orange" },
  })
    .png()
    .toBuffer();
  const example = (label, configure, code) =>
    run(fixture, check, bytes, "release review " + label, configure, code);
  await compareAcceptance({
    fixture,
    check,
    denied,
    stored,
    grouping,
    protect,
    targets,
    schedule,
    sample: (name, configure, accept) =>
      run(
        fixture,
        check,
        bytes,
        "acceptance review " + name,
        configure,
        undefined,
        accept,
      ),
  });
  const good = await example("full text");
  await compareProtected({
    example,
    grouping,
    stored,
    check,
    failure,
    unavailable,
    schedule,
    targets,
  });
  await compareTargets({
    example,
    image: (v) => addImage(v, bytes),
    grouping,
    check,
    conflict,
    unavailable,
  });
  const unsent = (v) => {
    v.d.settings.announce.mode = "draft";
    v.origin = "https://example.invalid/";
  };
  const draft = await example("default unsent announcement", unsent);
  await example(
    "unsent announcement with canonical link and generated preview",
    (v) => {
      unsent(v);
      v.primary = { url: "https://example.invalid/wiki", label: "Read" };
      choosePreview(v);
      v.d.settings.preview = "generated";
    },
  );
  await example("Work cover from the approved release", (v) => {
    unsent(v);
    addImage(v, bytes);
    v.d.settings.announce.media = { mode: "cover", altText: "Sky" };
    v.blocks = [
      {
        type: "image",
        id: "cover",
        mediaKey: "private/selected",
        alt: "Sky",
        sourceWorkId: "one",
      },
    ];
    v.files = [
      { mediaKey: "private/selected", privateKey: "private/physical" },
    ];
  });
  await example("schedule with retained cover", (v) => {
    unsent(v);
    grouping(v);
    v.actionName = "schedule";
    v.d.settings.releaseTime = schedule;
    v.d.settings.announce.media = { mode: "cover", altText: "Sky" };
    v.collection.volume.coverImage = { sourceKey: "private/cover" };
    v.blocks = [
      { type: "image", id: "cover", mediaKey: "private/cover", alt: "Sky" },
    ];
    v.files = [{ mediaKey: "private/cover", privateKey: "private/physical" }];
  });
  await example("unsent managed image preview", (v) => {
    unsent(v);
    v.d.settings.announce.media = {
      mode: "managed_previews",
      assets: [{ assetId: "image", altText: "Sky" }],
    };
    v.asset = {
      image: { ...v.scope, assetId: "image", status: "ready", revision: 7 },
    };
    v.blocks = [
      {
        type: "image",
        id: "image",
        mediaKey: "private/one",
        alt: "Sky",
        sourceAssetId: "image",
        sourceWorkId: "one",
      },
    ];
    v.files = [{ mediaKey: "private/one", privateKey: "private/physical" }];
  });
  await example(
    "missing announcement link",
    (v) => {
      v.d.settings.announce.mode = "draft";
    },
    "link_unavailable",
  );
  check("draft validator denied", { ...draft, reject: true }, unavailable);
  check(
    "draft unexpected private file",
    { ...draft, files: [{ privateKey: "private/unused" }] },
    unavailable,
  );
  const scheduled = await example("schedule and activation", (v) => {
    v.short = true;
    v.actionName = "schedule";
    v.d.settings.releaseTime = schedule;
    v.activation = true;
  });
  await example("two works and publication history", (v) => {
    v.d.units.push(target("two"));
    v.publications.one = [
      live,
      { ...live, publicationId: "other", destination: "external" },
      { ...live, publicationId: "private", visibility: "private" },
      { ...live, publicationId: "unlisted", visibility: "unlisted", sync: {} },
      { ...live, publicationId: "retired", status: "retired" },
    ];
    v.publications.two = [
      {
        ...live,
        publicationId: "another",
        workId: "two",
        metadataOverrides: {},
      },
    ];
  });
  await example("protected storage descriptors", (v) => {
    addImage(v, bytes);
  });
  await example("document attachment", (v) => {
    addImage(v, bytes);
    const [a] = v.assets.one;
    a.kind = "document";
    a.mimeType = v.fullFiles.image.mimeType = "application/pdf";
    a.originalFilename = v.fullFiles.image.filename = "Book.pdf";
  });
  await example("generated text preview", (v) => {
    choosePreview(v);
    v.d.settings.preview = "generated";
  });
  await example("generated image preview", (v) => {
    choosePreview(v);
    v.d.settings.preview = "generated";
    addImage(v, bytes);
    v.recipes.one = { kind: "image", maxWidth: 640, watermark: false };
  });
  await example("uploaded preview", (v) => {
    choosePreview(v);
    upload(v);
  });
  const existing = await example("approved saved preview", stored);
  const linked = await example("unchanged live preview", publishedPreview);
  await example("hierarchy with repeated child", grouping);
  await example("scoped two works", (v) => {
    v.d.units.push(target("two"));
    v.d.releaseScope = { workIds: ["one"] };
  });
  await example("entry target", (v) => {
    v.d.entry.target = target("one");
  });
  for (const [label, configure, code] of [
    ["draft revision", (v) => (v.expectedRevision = 9), "revision_conflict"],
    ["invalid action", (v) => (v.actionName = "deliver"), "invalid_input"],
    ["missing units", (v) => (v.d.units = []), "content_pending"],
    [
      "pending contents",
      (v) => (v.d.changes = { state: "draft" }),
      "changes_pending",
    ],
    [
      "pending references",
      (v) => (v.d.hierarchy = { state: "draft" }),
      "changes_pending",
    ],
    [
      "no destination",
      (v) => (v.d.settings.publishDestinations = []),
      "destination_required",
    ],
    [
      "no required destination",
      (v) => {
        v.d.settings.announce.mode = "after_publication";
        v.d.settings.publishDestinations[0].required = false;
      },
      "destination_required",
    ],
    [
      "no announcement target",
      (v) => (v.d.settings.announce.mode = "after_publication"),
      "destination_required",
    ],
    [
      "native link",
      (v) => (v.d.settings.publishDestinations[0].representation = "link"),
      "unsupported_operation",
    ],
    [
      "connected target",
      (v) => (v.d.settings.publishDestinations[0].targetId = "foreign"),
      "unsupported_operation",
    ],
    [
      "absent connector",
      (v) => (v.d.settings.publishDestinations[0].destination = "external"),
      "unsupported_operation",
    ],
    [
      "website schedule",
      (v) => {
        v.actionName = "schedule";
        v.d.settings.publishDestinations[0].destination = "website";
      },
      "unsupported_operation",
    ],
    ["members", (v) => (v.d.settings.access = "members"), "access_unresolved"],
    ["private", (v) => (v.d.settings.access = "private"), "access_unresolved"],
    [
      "unlisted discovery",
      (v) => {
        v.d.settings.visibility = "unlisted";
        v.d.settings.discovery = true;
      },
      "discovery_requires_public",
    ],
    ["missing instant", (v) => (v.actionName = "schedule"), "time_required"],
    [
      "elapsed",
      (v) =>
        (v.d.settings.releaseTime = {
          ...schedule,
          instant: "2020-02-19T06:00:00.000Z",
        }),
      "time_elapsed",
    ],
    [
      "premium gallery missing",
      (v) => (v.d.settings.access = "premium"),
      "preview_missing",
    ],
    ["held", (v) => (v.held = "one"), "content_held"],
    ["missing preview", choosePreview, "preview_missing"],
    [
      "no scoped output",
      (v) => (v.d.releaseScope = { workIds: ["two"] }),
      "content_pending",
    ],
    [
      "private evidence cap",
      (v) => {
        v.work.one.body = Array.from({ length: 20 }, (_, i) => ({
          type: "paragraph",
          blockId: "p" + i,
          text: "🌧".repeat(2000),
        }));
      },
      "preparation_too_large",
    ],
    [
      "hierarchy size",
      (v) => {
        grouping(v);
        for (let i = 0; i < 41; i++)
          v.collection["c" + i] = {
            ...v.collection.section,
            collectionId: "c" + i,
          };
      },
      "preparation_too_large",
    ],
    [
      "archived child",
      (v) => {
        grouping(v);
        v.collection.nested.status = "archived";
      },
      "review_stale",
    ],
    ["stale work", (v) => v.work.one.revision++, "revision_conflict"],
  ])
    await example(label, configure, code);
  for (const [label, seed, change, error] of [
    ["other Creator", good, (v) => (v.creator.creatorId = "elsewhere"), denied],
    [
      "cross-cell draft",
      good,
      (v) => (Object.values(v.draft)[0].cellId = "other"),
      denied,
    ],
    [
      "prior id",
      good,
      (v) => (v.release = { [v.nonce]: { id: v.nonce } }),
      conflict,
    ],
    ["current roles", good, (v) => (v.editor = false), denied],
    [
      "invalid local offset",
      scheduled,
      (v) =>
        (Object.values(v.draft)[0].settings.releaseTime.offsetMinutes = 60),
      failure(400, "invalid_input", "Invalid preparation."),
    ],
    [
      "duplicate Work",
      good,
      (v) => Object.values(v.draft)[0].units.push(target("one")),
      conflict,
    ],
    [
      "prior ownership",
      good,
      (v) => (v.publications.one = [{ ...live, workId: "two" }]),
      denied,
    ],
    [
      "stale excerpt",
      existing,
      (v) => (Object.values(v.representations)[0].body[0].text = "changed"),
      conflict,
    ],
    [
      "unavailable excerpt",
      linked,
      (v) => (v.stalePreview = true),
      unavailable,
    ],
    ["missing rules", good, (v) => delete v.rulesRevision, unavailable],
    ["invalid trigger", good, (v) => (v.invalidTrigger = true), unavailable],
    [
      "no partial plan",
      good,
      (v) => {
        v.connectedRuntime = true;
        Object.values(v.draft)[0].settings.publishDestinations.push({
          destination: "external",
          representation: "full",
          required: true,
        });
      },
      unavailable,
    ],
  ]) {
    const sample = copy(seed);
    change(sample);
    check("release review guard " + label, sample, error);
  }
}
