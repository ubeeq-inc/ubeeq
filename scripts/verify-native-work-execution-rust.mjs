// Run the reference coordinator with local publication and policy adapters.
// Compare every durable transition independently, including restarts between
// output commits. No live provider, scheduler or external store is used.
import assert from "node:assert/strict";
import { mock } from "node:test";
import {
  bindGallery,
  galleries,
  galleryTransition,
  galleryGuards,
} from "./verify-native-gallery-execution-rust.mjs";
const clone = structuredClone;
export async function compareWorkSteps({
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
}) {
  const id = accepted.id;
  const initial = { ...clone(retry), workStep: id };
  const test = (label, seed, expected) =>
    check(
      "native execution " + name + " " + label,
      clone(seed),
      clone(expected),
    );
  if (
    !["native", "two works", "scheduled", "saved preview", "existing"].includes(
      name,
    )
  ) {
    test("unsupported", initial, unavailable);
    if (!galleries.has(name)) return;
    initial.gallery = true;
  }
  const key = reserved.id;
  const stale = failure(
    409,
    "review_stale",
    "Review the current exact release before publishing.",
  );
  const guard = (label, modify, result = stale) => {
    const seed = clone(initial);
    modify(seed, seed.draft[key], seed.release[id]);
    test(label, seed, result);
  };
  guard("lost authorization", (seed) => (seed.active = false), denied);
  guard("cancelled", (_, d, r) => (r.state = "cancelled"), { writes: [] });
  guard("different cell", (seed) => (seed.home = "other"), denied);
  guard(
    "foreign receipt",
    (seed) => (seed.releaseReceipts[operationId].creatorId = "elsewhere"),
  );
  guard("lost receipt", (seed) => (seed.releaseReceipts = {}));
  guard(
    "receipt mismatch",
    (seed) => (seed.releaseReceipts[operationId].digest = "forged"),
  );
  guard("reordered admission", (_, draft) => draft.operationIds.push("a"));
  guard("draft changed", (_, draft) => (draft.title = "substitute"));
  guard("unrelated actor", (_, d, r) => (r.actorId = "unrelated"), denied);
  guard("unreviewed step", (_, d, r) => (r.completed = ["forged"]));
  guard(
    "mixed command",
    (_, d, r) => (r.connected = [{ id: "elsewhere" }]),
    unavailable,
  );
  guard(
    "new attachment",
    (_, d, r) => (r.announcementMediaFiles = [{}]),
    unavailable,
  );
  guard(
    "different Creator",
    (seed) => (seed.creator.creatorId = "another"),
    denied,
  );
  guard(
    "offline authority",
    (seed) => (seed.receiptOffline = true),
    unavailable,
  );
  if (!accepted.scheduledAt)
    guard(
      "policy unavailable",
      (seed) => (seed.offlinePolicy = true),
      unavailable,
    );

  let publications,
    intents,
    discovery,
    saved,
    committed,
    draft,
    release,
    policy;
  const store = service.store;
  const gallery = initial.gallery
    ? bindGallery({ v, host, store, atomic, initial })
    : undefined;
  Object.assign(host, {
    nativeWorkDestination: () => "native",
    communityActorAllowed: async (actor, creator) =>
      actor === "owner" && creator === "creator",
    evaluatePublicationPolicy: async (review) => {
      assert.equal(review.operation, "publish");
      assert.deepEqual(review.targets[0], { type: "creator", id: "creator" });
      return { allowed: review.targets[1].id !== policy };
    },
    nativeWorkPublication: (work, previous, projection) => {
      assert(atomic.active());
      assert.equal(projection.published, true);
      assert.equal(
        projection.providerData.contentRepresentation.manifest.subject.id,
        work.workId,
      );
      return {
        creatorId: "creator",
        tenantId: "tenant",
        destination: "native",
        publicationId: previous?.publicationId ?? "result-" + work.workId,
        workId: work.workId,
        providerData: clone(projection.providerData),
        visibility: projection.visibility,
        status: "live",
      };
    },
  });
  Object.assign(store, {
    listPublicationsByWork: async (t, k) => clone(publications[k] ?? []),
    listPublicationIntentsByWork: async (t, k) => clone(intents[k] ?? []),
    getWorkDiscoveryParticipation: async (t, k) => clone(discovery[k]),
    upsertPublicationIntent: async (row) => {
      assert(atomic.active());
      intents[row.workId] = [clone(row)];
    },
    upsertWorkDiscoveryParticipation: async (row) => {
      assert(atomic.active());
      discovery[row.workId] = clone(row);
    },
  });
  atomic.savePublication = async (row) => {
    assert(atomic.active());
    assert(!saved.some((p) => p.workId === row.workId));
    saved.push(clone(row));
    publications[row.workId] = [clone(row)];
  };
  atomic.put = async (kind, k, value) => {
    if (kind === draftKey) draft = clone(value);
    else {
      assert.equal(kind, releaseKey);
      release = clone(value);
      committed.push({
        release: clone(value),
        draft: clone(draft),
        gallery: gallery?.snapshot(),
        publications: clone(publications),
      });
    }
    await put(kind, k, value);
  };
  const run = async (label, seed, expectedState) => {
    gallery?.reset(seed);
    publications = clone(seed.publications ?? {});
    intents = {};
    discovery = {};
    saved = [];
    committed = [];
    draft = clone(seed.draft[key]);
    release = clone(seed.release[id]);
    const creator = v.creator,
      rules = v.rulesRevision;
    v.creator = seed.creator;
    v.rulesRevision = seed.rulesRevision;
    v.held = seed.held;
    policy = seed.policyDenied;
    await put(draftKey, key, draft);
    await put(releaseKey, id, release);
    const beforeTime = Date.now();
    mock.timers.setTime(Date.parse(seed.at));
    try {
      await drive("creator", id);
    } finally {
      mock.timers.setTime(beforeTime);
      v.creator = creator;
      v.rulesRevision = rules;
      delete v.held;
    }
    assert.equal(release.state, expectedState, label + " " + release.error);
    assert.equal(Object.keys(intents).length, saved.length);
    let step = clone(seed);
    let checkpoint;
    for (const [i, txn] of committed.entries()) {
      const next = txn.release;
      const prior = step.release[id];
      if (
        next.collectionsCompleted?.length >
        (prior.collectionsCompleted?.length ?? 0)
      ) {
        if (i === 1) checkpoint = clone(step);
        step = galleryTransition(test, label, step, txn);
        if (label === "publish")
          galleryGuards(test, step, id, stale, denied, unavailable);
        continue;
      }
      const expected = { writes: [{ release: next }] };
      if (next.state === "completed") {
        assert.equal(draft.state, "completed");
        assert(!draft.review);
        expected.writes.push({ draft });
      } else if (next.state === "accepted") {
        const output = prior.outputs[prior.completed.length];
        const workId = output.subject.id;
        assert.equal(next.completed.at(-1), output.id);
        assert.equal(
          intents[workId][0].publicationId,
          txn.publications[workId][0].publicationId,
        );
        Object.assign(expected, {
          output:
            txn.publications[workId][0].providerData.contentRepresentation
              .manifest,
          work: step.work[workId],
          previous: step.publications?.[workId]?.[0] ?? null,
          full: next.fullOutputs[prior.completed.length] ?? null,
        });
      }
      test(label + " step " + i, step, expected);
      if (i === 1) checkpoint = clone(step);
      step = {
        ...step,
        publications: txn.publications,
        release: { [id]: next },
        draft: { [key]: next.state === "completed" ? draft : step.draft[key] },
      };
    }
    if (committed.length === 0) assert.equal(saved.length, 0);
    test(label + " idle", step, { writes: [] });
    return checkpoint;
  };
  if (accepted.scheduledAt) {
    const due = Date.parse(accepted.scheduledAt);
    const after = (ms) => ({
      ...initial,
      at: new Date(due + ms).toISOString(),
    });
    await run("before", after(-1), "accepted");
    await run("due", after(0), "completed");
    await run("lateness boundary", after(86400000), "completed");
    await run("late", after(86400001), "needs_review");
  } else {
    await run(
      "changed rules",
      { ...initial, rulesRevision: initial.rulesRevision + 1 },
      "needs_review",
    );
    await run(
      "changed profile",
      { ...initial, creator: { ...initial.creator, name: "changed" } },
      "needs_review",
    );
    await run("held", { ...initial, held: "one" }, "needs_review");
    await run("denied", { ...initial, policyDenied: "one" }, "needs_review");
    await run(
      "competing publication",
      {
        ...initial,
        publications: {
          one: [
            {
              workId: "one",
              publicationId: "elsewhere",
              destination: "native",
            },
          ],
        },
      },
      "needs_review",
    );
    const step = await run("publish", initial, "completed");
    assert.equal(saved.length, accepted.outputs.length);
    if (name === "existing") assert.equal(saved[0].publicationId, "preserved");
    if (gallery) {
      assert(step);
      await run("lost Work reply", step, "completed");
      assert.equal(saved.length, accepted.outputs.length - 1);
    } else if (name === "two works") {
      assert.deepEqual(Object.keys(discovery), ["one", "two"]);
      const prior = step.release[id];
      await run("restart after one", step, "completed");
      assert.equal(saved.length, 1);
      assert.equal(saved[0].workId, "two");
      for (const [kind, mutate] of [
        ["changed visibility", (p) => (p.visibility = "other")],
        [
          "different representation",
          (p) => (p.providerData.contentRepresentation.manifest.id = "other"),
        ],
        ["withdrawal", (p) => (p.status = "withdrawn")],
      ]) {
        const changed = clone(step);
        mutate(changed.publications.one[0]);
        test(kind + " after first write", changed, {
          writes: [
            {
              release: {
                ...prior,
                state: "needs_review",
                error: "The reviewed native Publication changed.",
              },
            },
          ],
        });
      }
      await run(
        "hold on remaining output",
        { ...step, policyDenied: "two" },
        "needs_review",
      );
      assert.equal(saved.length, 0);
    } else {
      await run("lost output commit response", step, "completed");
      assert.equal(saved.length, 0);
    }
  }
}
