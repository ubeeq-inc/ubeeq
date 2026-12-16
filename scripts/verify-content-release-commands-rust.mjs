// Compare the real lifecycle service at each persistence boundary. Stop
// before delivery and exercise callback loss without contacting a provider.
import assert from "node:assert/strict";
import { ContentReleaseService } from "../packages/runtime/dist/content-releases.js";

const copy = (v) => structuredClone(v);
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
const denied = failure(
  403,
  "access_denied",
  "Content preparation access denied.",
);
const unavailable = () => {
  throw Error("Unexpected delivery or storage operation");
};
const actor = "publisher";
const creator = "creator";
const fingerprint = "c".repeat(64);
const callbackLost = Error("Lost response");
const resource = {
  kind: "announcement",
  id: "native",
  revision: "v1",
  contentFingerprint: "b".repeat(64),
  destination: "primary",
};
const unneeded = [
  "isNativeDestination",
  "nativeWorkDestination",
  "nativeCollectionDestination",
  "nativeWorkAnnouncementBinding",
  "nativeCollectionAnnouncementBinding",
  "collection",
  "announcement",
  "resolvedContentOffer",
  "validateNativeCollectionOffer",
  "announcementRules",
  "announcementDestinations",
  "announcementKnownLinks",
  "parseAnnouncement",
  "validateAnnouncement",
  "announcementDocumentForDestination",
  "stageAnnouncementMedia",
  "pinCollectionAnnouncementMedia",
  "activateAnnouncementMedia",
  "readStagedAnnouncementMedia",
  "readAnnouncementFile",
  "readAnnouncementImage",
  "evaluatePublicationPolicy",
  "nativeWorkPublication",
  "resolvedCollectionMembers",
  "evaluateNativeCollectionPublication",
  "announcementPlans",
  "captureCollectionReleaseRequirements",
  "readOrchestrationValue",
];

export const unusedReleaseOperations = () =>
  Object.fromEntries(
    [...unneeded, "contentPublishing", "communityActorAllowed"].map((k) => [
      k,
      unavailable,
    ]),
  );

async function setup(fixture, overrides = {}) {
  const { service, store, atomic } = fixture();
  atomic.active = () => true;
  atomic.savePublication = unavailable;
  const d = await service.begin(creator, "owner", "open", { intent: "work" });
  const draft = {
    ...d,
    state: "accepted",
    revision: 4,
    review: { id: "review" },
  };
  const release = {
    id: "r",
    creatorId: creator,
    draftId: d.id,
    actorId: actor,
    reviewId: "review",
    state: "accepted",
    announcementActivationProtocol: 1,
    fingerprint,
    scheduledAt: "2026-11-20T11:12:13.000Z",
    outputs: [{ id: "out1" }, { id: "out2" }],
    completed: ["out1"],
    connected: [{ kind: "gallery", id: "retain-me" }],
    announcementActivation: {
      schemaVersion: 1,
      phase: "admission_accepted",
      resources: [resource],
      releaseFingerprint: fingerprint,
      ownership: { privateContent: "server-only" },
      activeMediaKeys: ["internal-location"],
    },
    ...overrides,
  };
  const dkey = service.kind(creator),
    rkey = service.kind(creator, "release");
  await atomic.put(dkey, d.id, draft);
  await atomic.put(rkey, release.id, release);
  const state = { authorized: true, manager: true, pause: true, calls: [] };
  const host = {
    ...unusedReleaseOperations(),
    communityActorAllowed: async (a, c) =>
      state.authorized && a === actor && c === creator,
    contentPublishing: () => ({
      async cancel(...args) {
        state.calls.push(copy(args));
        if (state.pause) throw callbackLost;
      },
    }),
  };
  store.getPlatformRoleAssignment = async () => undefined;
  store.listCreatorMembers = async () =>
    state.manager ? [{ userId: actor, role: "manager" }] : [];
  const collection = {
    tenantId: "tenant",
    creatorId: creator,
    collectionId: "c",
    revision: 3,
    status: "draft",
    type: "collection",
  };
  store.getCreatorCollection = async (t, id) =>
    t === "tenant" && id === "c" ? copy(collection) : undefined;
  const releases = new ContentReleaseService(service, unavailable, host, {
    full: unavailable,
    previews: unavailable,
    read: unavailable,
  });
  const read = async () => ({
    release: await atomic.get(rkey, "r"),
    draft: await atomic.get(dkey, d.id),
  });
  const change = async (patch) =>
    atomic.put(dkey, d.id, { ...(await read()).draft, ...patch });
  const request = async (verb, action = "", body = {}) => {
    const { release: row, draft: current } = await read();
    return {
      action: "http",
      method: verb,
      path: "/api/studio/content/releases/r" + action,
      query: creator,
      payload: JSON.stringify(body),
      home: "cell",
      active: true,
      editor: true,
      manager: true,
      enabled: false,
      originalActor: state.authorized ? actor : "none",
      originalManager: state.manager,
      draft: { [d.id]: current },
      release: { r: row },
      collection: { c: collection },
    };
  };
  return { releases, state, read, change, request };
}

export async function compareReleaseCommands({ fixture, check }) {
  for (const state of [
    "accepted",
    "needs_review",
    "completed",
    "prepared",
    "cancelled",
  ]) {
    const f = await setup(fixture, {
      state,
      error: "Private review required",
      announcementReleaseId: "link",
    });
    const current = await f.request("GET");
    const body = await f.releases.status(creator, "r");
    assert.deepEqual(body.announcementActivation, {
      phase: "admission_accepted",
      resources: [resource],
    });
    assert.equal(body.completed, 1);
    assert.equal(body.total, 2);
    check("release status " + state, current, {
      reply: reply(body),
      writes: [],
    });
    const safe = copy(current);
    safe.release.r.announcementActivation.resources[0].internal = "server-only";
    check("status resource projection", safe, {
      reply: reply(body),
      writes: [],
    });
    check("release access lost", { ...current, editor: false }, denied);
    for (const field of ["creatorId", "tenantId", "cellId", "id"]) {
      const input = copy(current);
      input.release.r[field] = "other";
      check(
        "release scope " + field,
        input,
        failure(404, "not_found", "Release not found."),
      );
    }
    const stale = await f.request("POST", "/cancel", { expectedRevision: 8 });
    if (state === "cancelled") {
      check("completed cancellation replay", stale, {
        reply: reply(await f.releases.cancel(creator, "r", 8)),
        writes: [],
      });
    } else {
      await assert.rejects(f.releases.cancel(creator, "r", 8), (e) => {
        check(
          "stale cancellation " + state,
          stale,
          failure(e.status, e.code, e.message),
        );
        return true;
      });
    }
  }
  for (const state of ["accepted", "needs_review"]) {
    const f = await setup(fixture, { state, error: "Preserved" });
    const request = () => f.request("POST", "/cancel", { expectedRevision: 4 });
    const begin = await request();
    await assert.rejects(
      f.releases.cancel(creator, "r", 4),
      (e) => e === callbackLost,
    );
    const saved = await f.read();
    assert.equal(saved.release.cancellationPending, true);
    assert.deepEqual(saved.release.completed, ["out1"]);
    assert.equal(saved.draft.review, undefined);
    assert.equal(saved.draft.revision, 5);
    check(
      "cancel " + state,
      { ...begin, at: saved.draft.updatedAt },
      { control: { step: "cancel", ...saved } },
    );
    check("cancel revoked", { ...begin, editor: false }, denied);
    await f.change({ title: "Edited after cancellation", revision: 6 });
    const pending = await request();
    check("cancel cleanup replay", pending, {
      control: { step: "cleanup", release: saved.release },
    });
    const ack = {
      ...pending,
      action: "acknowledgeCleanup",
      pending: saved.release,
    };
    f.state.pause = false;
    const later = await f.releases.cancel(creator, "r", 4);
    const done = await f.read();
    assert.equal(done.release.cancellationPending, false);
    assert.equal(later.title, "Edited after cancellation");
    assert.deepEqual(
      f.state.calls,
      Array.from({ length: 2 }, () => ["r", actor, saved.release.connected]),
    );
    check("acknowledge only the original release", ack, {
      release: done.release,
    });
    check(
      "release changed during callback",
      { ...ack, pending: { ...saved.release, actorId: "another" } },
      { code: "revision_conflict" },
    );
    check(
      "lost caller while cleaning up",
      { ...ack, active: false },
      { code: "access_denied" },
    );
    check("completed cancellation leaves later edit", await request(), {
      reply: reply(later),
      writes: [],
    });
  }
  const collection = await setup(fixture);
  await collection.change({
    units: [{ kind: "collection", id: "c", revision: 3 }],
  });
  const cm = await collection.request("POST", "/cancel", {
    expectedRevision: 4,
  });
  check(
    "caller lost collection management",
    { ...cm, manager: false },
    failure(
      403,
      "access_denied",
      "Collection management requires a Manager or administrator.",
    ),
  );
  cm.collection.c.revision = 5;
  check(
    "collection changed at cancellation",
    cm,
    failure(
      409,
      "revision_conflict",
      "The content changed. Refresh its preparation.",
    ),
  );

  async function resume(label, overrides = {}, configure = async () => {}) {
    const f = await setup(fixture, {
      state: "needs_review",
      error: "Held",
      ...overrides,
    });
    await configure(f);
    const before = await f.request("POST", "/resume", {
      actorId: "owner",
      isAdmin: true,
    });
    let accepted = false;
    f.releases.run = async (c, id) => {
      assert.equal(c, creator);
      assert.equal(id, "r");
      accepted = true;
      throw callbackLost;
    };
    await assert.rejects(
      f.releases.resumeAnnouncementActivation(creator, "r"),
      (e) => {
        if (e === callbackLost) return true;
        assert(e.code);
        check(label, before, failure(e.status, e.code, e.message));
        return true;
      },
    );
    const { release } = await f.read();
    if (accepted) {
      assert.equal(release.error, undefined);
      assert.equal(release.state, "accepted");
      check(label, before, { control: { step: "resume", release } });
    } else assert.deepEqual(release, before.release.r);
    check(label + " caller denied", { ...before, editor: false }, denied);
  }
  await resume("resume original phase");
  await resume("no activation yet", { announcementActivation: undefined });
  await resume("changed phase", {
    announcementActivation: { releaseFingerprint: "changed" },
  });
  await resume("phase missing", {
    announcementActivation: undefined,
    announcementReleaseId: "orphan",
  });
  await resume("obsolete protocol", {
    announcementActivationProtocol: undefined,
  });
  await resume("completed release", { state: "completed" });
  await resume("original actor revoked", {}, async (f) => {
    f.state.authorized = false;
  });
  await resume("draft changed", {}, (f) => f.change({ state: "draft" }));
  await resume("manager revoked", {}, async (f) => {
    f.state.manager = false;
    await f.change({ units: [{ kind: "collection", id: "c", revision: 3 }] });
  });
}
