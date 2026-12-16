// Compare only the conditional acceptance transaction. Stop the coordinator
// at its run boundary. The durable driver needs separate execution proofs.
import assert from "node:assert/strict";
import { publicationIdentityHash as digest } from "@ubeeq/persistence";

import { sampleAnnouncement } from "./verify-announcement-draft-rust.mjs";
import { asset } from "./verify-release-targets-rust.mjs";
import { mock } from "node:test";
import { galleryFixtures } from "./verify-native-gallery-execution-rust.mjs";
import { compareWorkSteps } from "./verify-native-work-execution-rust.mjs";
const clone = structuredClone;
const creator = "creator";
export async function compareAcceptance({
  fixture,
  check,
  denied,
  sample,
  stored,
  grouping,
  protect,
  targets,
  schedule,
}) {
  // Align wall-clock decisions with the fixture's injected workflow clock.
  mock.timers.enable({
    apis: ["Date"],
    now: Date.parse("2026-11-14T00:00:00.000Z"),
  });
  try {
    await sampleAnnouncement(fixture, check, (ctx) =>
      compare("unsent", { ...ctx, denied }),
    );
    for (const [name, configure] of [
      ["blocked", () => {}],
      ["native", () => {}],
      [
        "two works",
        (v) => {
          v.d.units.push({ kind: "work", id: "two", revision: 3 });
          v.d.settings.discovery = true;
        },
      ],
      [
        "existing",
        (v) => {
          v.d.settings.visibility = "unlisted";
          v.publications.one = [
            {
              workId: "one",
              destination: "native",
              publicationId: "preserved",
              sync: { localRevision: 2 },
              status: "live",
              visibility: "public",
            },
          ];
        },
      ],
      [
        "scheduled",
        (v) => {
          v.actionName = "schedule";
          v.d.settings.releaseTime = schedule;
          v.activation = true;
        },
      ],
      ["saved preview", stored],
      ["grouping", grouping],
      ...galleryFixtures(grouping, schedule),
      ["protected", (v) => protect(v, stored, grouping)],
      ["destinations", targets],
      [
        "media",
        (v) => {
          targets(v);
          v.activation = true;
          v.d.settings.announce.media = {
            mode: "managed_previews",
            assets: [{ assetId: "image", altText: "By {{creator.name}}" }],
          };
          v.asset = {
            image: {
              ...v.scope,
              assetId: "image",
              status: "ready",
              revision: 7,
            },
          };
          v.media = {
            initial: asset("image", "By Artist", undefined, {
              sourceAssetId: "image",
              sourceWorkId: "one",
            }),
          };
        },
      ],
      [
        "cover",
        (v) => {
          targets(v);
          grouping(v);
          v.d.settings.announce.media = {
            mode: "cover",
            altText: "By {{creator.name}}",
            caption: "{{collection.title}}",
          };
          v.collection.volume.coverImage = { sourceKey: "private/cover" };
          v.media = { initial: asset("cover", "By Artist", v.d.title) };
        },
      ],
      [
        "follow-up",
        (v) => {
          targets(v);
          v.d.settings.announce.followUpDelayMs = 600000;
          v.activation = true;
        },
      ],
    ]) {
      await sample(
        name,
        async (v) => {
          await configure(v);
          if (name !== "blocked") v.d.entry.target = clone(v.d.units[0]);
        },
        async (ctx) => compare(name, ctx),
      );
    }
  } finally {
    mock.timers.reset();
  }
}

async function compare(
  name,
  {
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
  },
) {
  const d = body.draft;
  if (name === "unsent")
    releases.allowed = async (work) =>
      work.workId === "w" && work.creatorId === creator;
  const receiptKey = service.kind(creator, "release-receipt");
  const releaseKey = service.kind(creator, "release");
  const draftKey = service.kind(creator);
  const operationId = "accept-" + name.replaceAll(" ", "-");
  const request = {
    expectedRevision: d.revision,
    reviewId: release.id,
    fingerprint: d.review.fingerprint,
    operationId,
    actorId: "forged",
    state: "completed",
    approved: true,
    scope: "other",
    hosted: true,
  };
  const input = {
    ...clone(snapshot),
    nativeReview: false,
    releaseAcceptance: true,
    path: snapshot.path.replace(/(announcement-draft\/)?review$/, "release"),
    payload: JSON.stringify(request),
    draft: { [d.id]: clone(d) },
    release: { [release.id]: clone(release) },
    guardedReview: release.id,
    guardedFiles: clone(release.announcementMediaFiles),
    releaseReceipts: {},
  };
  const writes = [];
  let run,
    inTransaction = false;
  const transact = atomic.run.bind(atomic);
  atomic.active = () => inTransaction;
  atomic.run = async (operation) => {
    const previous = inTransaction;
    try {
      return await transact(async (tx) => {
        inTransaction = true;
        return await operation(tx);
      });
    } finally {
      inTransaction = previous;
    }
  };
  atomic.put = async (kind, id, value) => {
    const key = new Map([
      [receiptKey, "receipt"],
      [releaseKey, "release"],
      [draftKey, "draft"],
    ]).get(kind);
    assert(key);
    writes.push(
      key === "receipt"
        ? { receipt: clone(value), operation: id }
        : { [key]: clone(value) },
    );
    await put(kind, id, value);
  };
  host.prepareAnnouncementMediaAcceptance = async (files) => {
    assert(!inTransaction);
    assert.deepEqual(files, input.guardedFiles);
    return {
      async enlist() {
        assert(inTransaction);
      },
    };
  };
  const drive = releases.run.bind(releases);
  releases.run = async (owner, id) => {
    assert(!inTransaction);
    assert.equal(owner, creator);
    assert.equal(id, release.id);
    assert(
      ["accepted", "completed"].includes(
        (await atomic.get(releaseKey, id)).state,
      ),
    );
    assert(!run);
    run = id;
  };
  const key = "acceptance " + name + " ";
  const attempt = async (label, seed, params = {}, error) => {
    const p = { ...request, ...params };
    const test = clone(seed);
    test.payload = JSON.stringify(p);
    writes.length = 0;
    run = undefined;
    try {
      await releases.accept(
        creator,
        d.id,
        p.expectedRevision,
        p.operationId,
        p.reviewId,
        p.fingerprint,
      );
    } catch (e) {
      if (!error || !e.status) throw e;
      assert.equal(e.code, error, key + label);
      assert.equal(run, undefined);
      assert.deepEqual(writes, []);
      check(key + label, test, failure(e.status, e.code, e.message));
      return;
    }
    assert(!error, key + label);
    assert.equal(run, release.id);
    check(key + label, test, { run, writes: clone(writes) });
  };
  if (name === "blocked") {
    assert.equal(d.review.blockers[0].code, "missing_original");
    return attempt("missing original", input, {}, "review_stale");
  }
  assert.deepEqual(d.review.blockers, [], name);
  if (name === "native") {
    await attempt(
      "invalid operation",
      input,
      { operationId: "unsafe/key" },
      "invalid_input",
    );
    await attempt(
      "empty operation",
      input,
      { operationId: "" },
      "invalid_input",
    );
    await attempt(
      "long operation",
      input,
      { operationId: "a".repeat(101) },
      "invalid_input",
    );
    await attempt(
      "changed revision",
      input,
      { expectedRevision: d.revision + 1 },
      "review_stale",
    );
    await attempt(
      "wrong digest",
      input,
      { fingerprint: "forged" },
      "review_stale",
    );
    await attempt(
      "missing review",
      input,
      { reviewId: "absent" },
      "review_stale",
    );
    const previousCreator = clone(v.creator);
    v.creator.name = "Changed";
    await attempt(
      "creator changed",
      { ...input, creator: v.creator },
      {},
      "review_stale",
    );
    v.creator = previousCreator;
    const prior = v.rulesRevision;
    v.rulesRevision++;
    await attempt(
      "rules changed",
      { ...input, rulesRevision: v.rulesRevision },
      {},
      "review_stale",
    );
    v.rulesRevision = prior;
    const changed = { ...d, title: "Changed" };
    await put(draftKey, d.id, changed);
    await attempt(
      "edited draft",
      { ...input, draft: { [d.id]: changed } },
      {},
      "review_stale",
    );
    const expired = clone(d);
    expired.review.expiresAt = "2000-01-01T00:00:00.000Z";
    await put(draftKey, d.id, expired);
    await attempt(
      "expired",
      { ...input, draft: { [d.id]: expired } },
      {},
      "review_stale",
    );
    await put(draftKey, d.id, d);
    v.publications.one = [
      { publicationId: "later", workId: "one", destination: "native" },
    ];
    await attempt(
      "publication changed",
      { ...input, publications: v.publications },
      {},
      "review_stale",
    );
    delete v.publications.one;
  }
  if (name === "grouping") {
    const prior = clone(v.children);
    v.children.section[0].position++;
    await attempt(
      "membership changed",
      { ...input, children: v.children },
      {},
      "review_stale",
    );
    v.children = prior;
  }
  if (name === "protected") {
    const offer = v.offers[d.settings.offerId].snapshot.offer,
      minor = offer.amountMinor;
    offer.amountMinor++;
    await attempt(
      "price changed",
      { ...input, offers: v.offers },
      {},
      "offering_terms_changed",
    );
    offer.amountMinor = minor;
    offer.version++;
    await attempt(
      "version changed",
      { ...input, offers: v.offers },
      {},
      "review_stale",
    );
    offer.version--;
  }
  if (name === "media") {
    assert.equal(input.guardedFiles.length, 2);
    v.asset.image.revision++;
    await attempt(
      "asset changed",
      { ...input, asset: v.asset },
      {},
      "review_stale",
    );
    v.asset.image.revision--;
  }
  if (name === "unsent") {
    const before = snapshot.work.w.slug;
    snapshot.work.w.slug = "updated";
    await attempt(
      "source changed",
      { ...input, work: snapshot.work },
      {},
      "review_stale",
    );
    snapshot.work.w.slug = before;
    const allowed = releases.allowed;
    releases.allowed = async () => false;
    await attempt("source hold", { ...input, held: "w" }, {}, "content_held");
    releases.allowed = allowed;
  }
  if (name === "cover") {
    v.collection.volume.coverImage.sourceKey = "changed";
    await attempt(
      "changed cover",
      {
        ...input,
        collection: v.collection,
        context: { collections: Object.values(v.collection) },
      },
      {},
      "review_stale",
    );
    v.collection.volume.coverImage.sourceKey = "private/cover";
  }
  if (name === "destinations") {
    const old = clone(v.destinations);
    v.destinations[0].available = false;
    await attempt(
      "lost destination",
      { ...input, destinations: v.destinations },
      {},
      "review_stale",
    );
    v.destinations = clone(old);
    v.destinations[0].destinationKey = "new-key";
    await attempt(
      "swapped account",
      { ...input, destinations: v.destinations },
      {},
      "review_stale",
    );
    v.destinations = old;
  }
  await attempt("first commit", input);
  assert.equal(writes.length, 3);
  const [{ receipt }, { release: accepted }, { draft: reserved }] = writes;
  assert.deepEqual(receipt, {
    digest: digest([d.id, d.revision, release.id, request.fingerprint]),
    reviewId: release.id,
  });
  assert.equal(accepted.state, "accepted");
  assert.equal(reserved.state, "accepted");
  assert.equal(reserved.operationIds.at(-1), operationId);
  const retry = {
    ...input,
    draft: { [d.id]: reserved },
    release: { [release.id]: accepted },
    releaseReceipts: { [operationId]: receipt },
  };
  await attempt("lost commit response", retry);
  assert.deepEqual(writes, []);
  await attempt(
    "changed request on replay",
    retry,
    { fingerprint: "forged" },
    "revision_conflict",
  );
  await attempt("new request for accepted review", retry, {
    operationId: "distinct",
  });
  assert.deepEqual(writes, []);
  const complete = { ...accepted, state: "completed" };
  await put(releaseKey, release.id, complete);
  await attempt("completed replay", {
    ...retry,
    release: { [release.id]: complete },
  });
  assert.deepEqual(writes, []);

  // The pure planner must also reject unsupported or inconsistent host
  // evidence, even when it came from an internal store.
  const guard = (label, change, result = unavailable) => {
    const test = clone(input);
    change(test, test.release[release.id]);
    check(key + label, test, result);
  };
  guard(
    "disconnected media evidence",
    (test) => (test.guardedReview = "another"),
  );
  guard("missing operation authority", (test) => (test.receiptOffline = true));
  guard("other cell", (test) => (test.home = "other"), denied);
  guard("unrelated editor", (test) => (test.editor = false), denied);
  guard(
    "lost access after commit",
    (test) => Object.assign(test, retry, { active: false }),
    denied,
  );
  guard("review owner revoked", (_, r) => (r.actorId = "former"), denied);
  const stale = failure(
    409,
    "review_stale",
    "Review the current exact release before publishing.",
  );
  guard(
    "receipt without commit",
    (test) => (test.releaseReceipts = retry.releaseReceipts),
    stale,
  );
  if (name === "native") {
    guard("missing output", (_, r) => (r.outputs = []), stale);
    guard("other tenant", (_, r) => (r.tenantId = "foreign"), stale);
    guard(
      "missing publication",
      (_, r) => (r.publicationFingerprints = {}),
      stale,
    );
    guard(
      "inconsistent manifest",
      (_, r) => (r.outputs[0].body = []),
      failure(
        409,
        "revision_conflict",
        "This preparation changed. Reload its current draft before saving.",
      ),
    );
    guard(
      "active hold",
      (test) => (test.held = "one"),
      failure(
        423,
        "content_held",
        "A selected Work has an active publication hold.",
      ),
    );
  }
  if (name === "protected")
    guard("exposed original", (_, r) => (r.outputs = r.fullOutputs), stale);
  if (name === "media") {
    guard(
      "file changed",
      (_, r) => (r.announcementMediaFiles[0].privateKey = "another"),
    );
    guard("duplicate use lost", (_, r) => r.announcementMediaFiles.pop());
  }
  if (name === "destinations")
    guard(
      "silenced trigger",
      (_, r) => (r.announcementTrigger.behaviour = "off"),
      failure(
        409,
        "review_stale",
        "An announcement account or target changed after review. Review its exact destination again.",
      ),
    );
  guard(
    "mixed command",
    (_, r) => (r.connected = [{ destination: "connected" }]),
  );
  guard("activation mismatch", (test) => (test.activation = !test.activation));
  await compareWorkSteps({
    name,
    drive,
    host,
    service,
    v,
    check,
    retry,
    atomic,
    put,
    releaseKey,
    draftKey,
    accepted,
    reserved,
    operationId,
    failure,
    denied,
    unavailable,
  });
}
