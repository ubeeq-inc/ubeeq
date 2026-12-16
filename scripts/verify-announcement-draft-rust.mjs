// Compare the public authoring boundary with the existing coordinator.
// Capture the renderer inputs as well as the private and returned records.
// No dispatch gateway, queue, storage service or network access is installed.
import assert from "node:assert/strict";
import {
  defaultCollectionAnnouncementPreferences,
  renderAnnouncementTemplate,
} from "@ubeeq/core";
import { ContentReleaseService } from "../packages/runtime/dist/content-releases.js";
import { unusedReleaseOperations } from "./verify-content-release-commands-rust.mjs";
const copy = structuredClone;
const at = "2026-11-14T00:00:00.000Z";
const creatorId = "creator",
  tenantId = "tenant",
  actorId = "owner";
const reply = (body, status = 200) => ({
  body,
  status,
  headers: {
    "cache-control": "private, no-store",
    "content-type": "application/json; charset=utf-8",
  },
});
const fail = (status, code, message) => ({
  reply: reply({ code, message }, status),
  writes: [],
});
const unavailable = fail(
  503,
  "unavailable",
  "Content preparation is temporarily unavailable.",
);
const changed = fail(
  409,
  "revision_conflict",
  "This preparation changed. Reload its current draft before saving.",
);
const unexpected = () =>
  assert.fail("Unexpected effect during private announcement authoring");
const destination = (id) => ({
  communityDestinationId: id,
  destinationKey: "stream-" + id,
  displayName: "Feed " + id,
  available: true,
  binding: {
    provider: "local",
    connectionId: "con",
    accountId: "profile",
    targetId: id,
    postType: "announcement",
  },
});
const one = destination("alpha"),
  two = destination("beta");
const info = { creatorId, tenantId };
const work = {
  ...info,
  workId: "w",
  slug: "rain + snow/雪",
  revision: 3,
  status: "draft",
  kind: "image",
};
const collection = {
  ...info,
  collectionId: "c",
  slug: "series #3",
  revision: 4,
  status: "draft",
  type: "collection",
};
const w = { kind: "work", id: "w", revision: 3 },
  c = { kind: "collection", id: "c", revision: 4 };
const link = { url: "https://public.invalid/local", label: "Open" };
const asset = { ...info, assetId: "art", status: "ready", revision: 3 };
const defaults = defaultCollectionAnnouncementPreferences("Etc/UTC").initial;
const avatar = {
  type: "image",
  id: "photo",
  alt: "Rain",
  caption: "New",
  sourceAssetId: "art",
  sourceWorkId: "w",
  mediaKey: "private/image",
};
const attachment = {
  type: "file",
  id: "file",
  filename: "Guide.pdf",
  mime: "application/pdf",
  sizeBytes: 14,
  mediaKey: "private/guide",
};
const media = {
  mode: "managed_previews",
  assets: [{ assetId: "art", altText: "Rain" }],
};

async function example(fixture, check, label, review, options = {}) {
  const { service, store, atomic } = fixture();
  atomic.active = () => true;
  atomic.savePublication = unexpected;
  const d = await service.begin(creatorId, actorId, "open", { intent: "work" });
  const {
    units = [w],
    destinations = [],
    settings = {},
    blocks = [],
    files = [],
    origin,
    entry,
    previews = [],
  } = options;
  const announce = {
    ...d.settings.announce,
    mode: "draft",
    destinationIds: [],
    ...settings,
  };
  const draft = {
    ...d,
    title: "The sky at dusk",
    units,
    previews,
    settings: { ...d.settings, announce },
    ...(entry ? { entry } : {}),
    ...options.draft,
  };
  const draftKey = service.kind(creatorId);
  await atomic.put(draftKey, d.id, copy(draft));
  const creator = {
    creatorId,
    status: "active",
    slug: "artists & writers",
    name: "Artist",
  };
  const authority = {
    creator,
    provider: "discord",
    origin,
    link: options.link,
    destinations,
    blocks,
    files,
    rulesRevision: 5,
    activation: Boolean(options.activation),
    rendered: {},
  };
  const input = {
    action: "http",
    method: "POST",
    path:
      (options.short ? "/studio" : "/api/studio") +
      "/content/workflows/" +
      d.id +
      "/announcement-draft" +
      (review ? "/review" : ""),
    query: creatorId,
    payload: JSON.stringify({
      expectedRevision: options.expected ?? draft.revision,
      releaseId: "client-supplied",
      actorId: "unrelated",
      document: { blocks: [avatar] },
    }),
    home: "cell",
    active: true,
    editor: true,
    manager: true,
    at,
    draft: { [d.id]: copy(draft) },
    work: { w: work },
    collection: { c: collection },
    asset: { art: asset },
    host: authority,
  };
  const writes = [],
    trace = [];
  const put = atomic.put.bind(atomic);
  atomic.put = async (kind, id, value) => {
    if (kind === draftKey) writes.push({ draft: copy(value) });
    else if (kind === service.kind(creatorId, "release"))
      writes.push({ release: copy(value) });
    else unexpected();
    await put(kind, id, value);
  };
  Object.assign(store, {
    getCreatorById: async (id) => (id === creatorId ? copy(creator) : null),
    getWork: async (t, id) => (t === tenantId ? copy(input.work[id]) : null),
    getCreatorCollection: async (t, id) =>
      t === tenantId ? copy(input.collection[id]) : null,
    getCanonicalAsset: async (t, id) =>
      t === tenantId ? copy(input.asset[id]) : null,
    listPublicationsByWork: async () => [],
    getAnnouncementPublication: async (id) =>
      authority.existing?.announcementPublicationId === id
        ? copy(authority.existing)
        : undefined,
    claimAnnouncementPublication: async (_prior, row) => {
      writes.push({ publication: copy(row) });
      return true;
    },
  });
  if (origin) service.config.appOrigin = origin;
  const host = {
    ...unusedReleaseOperations(),
    announcement: copy,
    announcementKnownLinks: async () => ({
      links: options.link ? [options.link] : [],
    }),
    announcementRules: async () => ({ revision: authority.rulesRevision }),
    announcementDestinations: async () => copy(destinations),
    stageAnnouncementMedia: async (run) => ({
      value: await run(),
      files: copy(files),
    }),
    pinCollectionAnnouncementMedia: async () => ({ blocks: copy(blocks) }),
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
    announcementDocumentForDestination: (document, id) => {
      trace.push(["destination", copy(document), id]);
      return copy(document);
    },
    ...(options.activation
      ? {
          announcementActivation: {
            stageOwnership: unexpected,
            prepare: unexpected,
          },
          prepareAnnouncementMediaAcceptance: unexpected,
        }
      : {}),
  };
  const releases = new ContentReleaseService(service, unexpected, host, {
    full: unexpected,
    previews: unexpected,
    read: unexpected,
  });
  async function issue() {
    const revision = options.expected ?? draft.revision;
    return review
      ? releases.prepareAnnouncementDraft(creatorId, d.id, revision, actorId)
      : releases.announcementDraft(creatorId, d.id, revision, actorId);
  }
  let body;
  try {
    body = await issue();
  } catch (error) {
    if (!options.error || (!error.status && error.code !== "LINK_NOT_READY"))
      throw error;
    assert.equal(error.code, options.error, label);
    check(label, input, fail(error.status ?? 409, error.code, error.message));
    return;
  }
  assert.ok(!options.error, label);
  const release = writes.find((row) => row.release)?.release;
  if (review) {
    input.nonce = body.review.id;
    assert.equal(release.id, input.nonce);
    // The reference workflow uses the fixture clock. Its release record
    // uses wall time. Normalize that one field to the same server clock.
    assert.ok(Number.isFinite(Date.parse(release.createdAt)));
    release.createdAt = at;
    trace.push(["trigger", release.announcementTrigger]);
  } else {
    assert.equal(body.createdAt, body.updatedAt);
    input.at = body.createdAt;
  }
  const parsed = trace[0][1];
  const primary =
    options.link ??
    (parsed.url ? { url: parsed.url, label: "View content" } : undefined);
  const spec = {
    template: announce.template ?? defaults.template,
    values: {
      "collection.title": draft.title,
      "collection.description": "",
      "creator.name": creator.name,
      "primaryLink.url": primary?.url ?? "",
      "primaryLink.label": primary?.label ?? "View content",
      "release.newWorkCount": units.filter((v) => v.kind === "work").length,
    },
  };
  const specs = [spec];
  if (review)
    for (const option of destinations.filter((o) =>
      announce.destinationIds.includes(o.communityDestinationId),
    )) {
      specs.push({
        ...spec,
        destinationKey: option.destinationKey,
        platform: option.binding.provider,
      });
    }
  for (const row of specs)
    authority.rendered[row.destinationKey ?? "base"] =
      renderAnnouncementTemplate(row);
  trace.unshift(...specs.map((row) => ["render", row]));
  if (review) assert.ok(!JSON.stringify(body.release).includes("private/"));
  check(label, input, { reply: reply(body), writes, trace });
  if (options.onReview)
    await options.onReview({
      atomic,
      service,
      releases,
      host,
      put,
      snapshot: { ...input, ...authority },
      check,
      body,
      release,
      failure: fail,
      unavailable,
    });
  if (!review) {
    authority.existing = copy(body);
    const count = writes.length;
    const again = await issue();
    assert.equal(writes.length, count);
    check(label + " retry", input, {
      reply: reply(again),
      writes: [],
      trace: trace.slice(0, specs.length + 1),
    });
    check(
      label + " conflicting owner",
      {
        ...input,
        host: {
          ...authority,
          existing: { ...body, creatorIdentityId: "elsewhere" },
        },
      },
      changed,
    );
  }
  return input;
}

export async function sampleAnnouncement(fixture, check, onReview) {
  await example(fixture, check, "review exact unsent media", true, {
    link,
    entry: { intent: "work", target: w },
    activation: true,
    settings: { media },
    blocks: [avatar, attachment],
    files: [{ mediaKey: "private/image", receipt: { version: 1 } }],
    onReview,
  });
}

export async function compareAnnouncementDrafts({ fixture, check }) {
  const direct = (label, options) =>
    example(fixture, check, label, false, options);
  const review = (label, options) =>
    example(fixture, check, label, true, options);
  await direct("unsent default template requires URL", {
    error: "LINK_NOT_READY",
  });
  await direct("unsent Work without public URL", {
    short: true,
    settings: {
      template: {
        blocks: [
          { id: "note", type: "paragraph", text: "About {{collection.title}}" },
        ],
      },
    },
  });
  await direct("unsent Collection", {
    units: [w, c],
    link,
    settings: { destinationIds: ["alpha"] },
  });
  await direct("explicit entry", {
    units: [],
    entry: { intent: "work", target: w },
    link,
  });
  await direct("direct draft requires media review", {
    settings: { media },
    error: "review_required",
  });
  await direct("direct draft stale", {
    expected: 23,
    error: "revision_conflict",
  });
  await direct("direct no subject", { units: [], error: "content_pending" });
  await review("review no subject", { units: [], error: "content_pending" });
  await review("review no URL", { error: "link_unavailable" });
  await review("review stale", { expected: 81, error: "revision_conflict" });
  await review("review missing destination", {
    link,
    settings: { destinationIds: ["absent"] },
    error: "destination_unavailable",
  });
  await review("review inactive destination", {
    link,
    destinations: [{ ...one, available: false }],
    settings: { destinationIds: ["alpha"] },
    error: "destination_unavailable",
  });
  await review("review fallback link", { origin: "https://public.invalid/" });
  await review("review fallback collection", {
    origin: "https://public.invalid",
    units: [w, c],
    short: true,
  });
  await review("review no destinations with files", {
    link,
    settings: { media },
    blocks: [avatar, attachment],
    files: [{ mediaKey: "private/image", receipt: { version: 1 } }],
  });
  const request = await review("review selected destinations", {
    link,
    units: [w, c],
    destinations: [one, two],
    activation: true,
    settings: {
      destinationIds: ["beta", "alpha"],
      media,
      delayMs: 3600000,
      followUpDelayMs: 7200000,
    },
    blocks: [avatar, attachment],
    files: [{ mediaKey: "private/image", receipt: { version: 1 } }],
  });
  await review("review explicit follow-up", {
    link,
    destinations: [one, two],
    settings: {
      destinationIds: ["alpha", "beta"],
      followUp: {
        destinationIds: ["alpha"],
        media: { mode: "none" },
        timing: {
          mode: "delay_after_parent",
          durationMs: 7200000,
          timeZone: "Etc/UTC",
          anchor: { mode: "corresponding_destination" },
        },
        latePolicy: defaults.latePolicy,
      },
    },
  });
  const stale = { ...request, work: { w: { ...work, revision: 8 } } };
  check(
    "work changed before commit",
    { ...request, finalView: stale },
    fail(
      409,
      "revision_conflict",
      "The content changed. Refresh its preparation.",
    ),
  );
  check(
    "review ID collision",
    { ...request, release: { [request.nonce]: {} } },
    changed,
  );
  for (const override of [
    { reject: true },
    { invalidTrigger: true },
    { rulesRevision: null },
  ]) {
    check(
      "host validation required",
      { ...request, host: { ...request.host, ...override } },
      unavailable,
    );
  }
  const denied = fail(
    403,
    "access_denied",
    "Content preparation access denied.",
  );
  check(
    "revoked during preparation",
    { ...request, finalView: { ...request, active: false } },
    denied,
  );
  check(
    "foreign creator",
    { ...request, host: { ...request.host, creator: { creatorId: "other" } } },
    denied,
  );
  check(
    "held media source",
    { ...request, asset: { art: { ...asset, status: "archived" } } },
    unavailable,
  );
  check(
    "announcement staging exceeds the private record budget",
    {
      ...request,
      host: { ...request.host, files: [{ privateData: "雪".repeat(100001) }] },
    },
    fail(
      409,
      "preparation_too_large",
      "Reduce the selected announcement media before reviewing.",
    ),
  );
  check(
    "staged media cannot cross a cell",
    { ...request, asset: { art: { ...asset, cellId: "other" } } },
    unavailable,
  );
  check(
    "a client-supplied release cannot authorize a new draft",
    { ...request, path: request.path.replace(/\/review$/, "") },
    fail(
      409,
      "review_required",
      "Review the selected announcement media before creating its authoring draft.",
    ),
  );
  check(
    "missing creator binding",
    { ...request, host: { ...request.host, creator: {} } },
    denied,
  );
  check(
    "creator home changed",
    {
      ...request,
      host: {
        ...request.host,
        creator: { ...request.host.creator, homeCellId: "other" },
      },
    },
    denied,
  );
  check(
    "unrelated staged file",
    {
      ...request,
      host: { ...request.host, files: [{ creatorId: "elsewhere" }] },
    },
    unavailable,
  );
  check(
    "private data on a public link block",
    {
      ...request,
      host: {
        ...request.host,
        blocks: [
          {
            type: "link",
            id: "extra",
            url: "https://example.invalid",
            mediaKey: "private/image",
          },
        ],
      },
    },
    unavailable,
  );
}
