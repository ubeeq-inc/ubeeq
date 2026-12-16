// Simulate the product policy locally while using the real collection
// resolver, publication planner and release coordinator. Each row sent to
// Rust is an independent snapshot from the reference transaction.
import assert from "node:assert/strict";
import { planNativeCollectionPublication } from "@ubeeq/core";
import { publicationIdentityHash } from "@ubeeq/persistence";
import { resolvedCollectionMembers } from "@ubeeq/runtime/retained-preparation-host";

const clone = structuredClone;
export const galleries = new Set([
  "grouping",
  "protected",
  "two galleries",
  "scheduled gallery",
  "existing gallery",
]);

export function galleryFixtures(grouping, schedule) {
  return [
    [
      "two galleries",
      (v) => {
        grouping(v);
        v.d.units.push({ kind: "collection", id: "section", revision: 2 });
        v.d.units.push({ kind: "work", id: "two", revision: 3 });
        v.children.section.push({
          workId: "two",
          collectionId: "section",
          position: 1,
          addedAt: v.d.createdAt,
        });
      },
    ],
    [
      "scheduled gallery",
      (v) => {
        grouping(v);
        v.actionName = "schedule";
        v.d.settings.releaseTime = schedule;
      },
    ],
    [
      "existing gallery",
      (v) => {
        grouping(v);
        v.d.settings.visibility = "unlisted";
        v.organization.publications = [
          {
            collectionId: "volume",
            destination: "native",
            revision: 7,
            publishedAt: "2024-07-01T00:00:00.000Z",
            releasedWorkIds: ["former", "one"],
          },
          { collectionId: "volume", destination: "external", revision: 1 },
        ];
      },
    ],
  ];
}

function checkpoint(snapshot, draft, release) {
  const rows = Object.fromEntries(
    Object.entries(snapshot.collection).map(([id, c]) => [
      id,
      [c, snapshot.children[id] ?? []],
    ]),
  );
  const publications = Object.fromEntries(
    snapshot.organization.publications
      .filter((p) => p.destination === "native")
      .map((p) => [p.collectionId, p]),
  );
  return publicationIdentityHash([
    "native-collection-v1",
    "tenant",
    "creator",
    "cell",
    "owner",
    "native",
    release,
    draft,
    rows,
    publications,
  ]);
}

export function bindGallery({ v, host, store, atomic, initial }) {
  initial.organization.publications ??= [];
  const reset = (seed) => {
    v.collection = clone(seed.collection);
    v.children = clone(seed.children);
    v.organization = clone(seed.organization);
  };
  const snapshot = () =>
    clone({
      collection: v.collection,
      children: v.children,
      organization: v.organization,
      context: { collections: Object.values(v.collection) },
    });
  Object.assign(store, {
    getPlatformRoleAssignment: async () => undefined,
    listCreatorMembers: async () => [{ userId: "owner", role: "manager" }],
    replaceCollectionWorks: async (t, id, members) => {
      assert.equal(t, "tenant");
      assert(atomic.active());
      v.children[id] = members.map((m) => ({ ...m, tenantId: t }));
    },
    commitCollectionOrganization: async (tx) => {
      assert(atomic.active());
      assert.equal(tx.tenantId, "tenant");
      assert.equal(tx.creatorId, "creator");
      assert.equal(tx.expectedRevision, v.organization.revision);
      assert.equal(
        tx.expectedCollectionRevision,
        v.collection[tx.collection.collectionId].revision,
      );
      v.collection[tx.collection.collectionId] = clone(tx.collection);
      v.organization = clone(tx.state);
    },
  });
  const resolve = (t, collection) =>
    resolvedCollectionMembers(store, t, collection, {
      conflict: (message) => new Error(message),
    });
  Object.assign(host, {
    nativeCollectionDestination: () => "native",
    resolvedCollectionMembers: resolve,
    evaluateNativeCollectionPublication: async (
      creatorId,
      publication,
      allowed,
    ) => {
      assert.equal(creatorId, "creator");
      const members = await resolve(
        "tenant",
        v.collection[publication.collectionId],
      );
      const memberIds = members.map((m) => m.workId);
      const eligibility = await Promise.all(
        memberIds.map(async (workId) => {
          const [p] = await store.listPublicationsByWork("tenant", workId);
          return {
            workId,
            allowed: p?.status === "live" && (await allowed(v.work[workId])),
          };
        }),
      );
      return planNativeCollectionPublication({
        publication,
        memberIds,
        eligibility,
        now: new Date().toISOString(),
      });
    },
  });
  return { reset, snapshot };
}

export function galleryTransition(test, label, step, txn) {
  const { release, draft, gallery } = txn;
  const id = release.collectionsCompleted.at(-1);
  const preview = draft.previews.some((p) => p.previewCollectionId === id);
  const digest = checkpoint(gallery, draft, release);
  test(label + " publish gallery " + id, step, {
    collection: gallery.collection[id],
    organization: gallery.organization,
    preview: preview ? gallery.children[id] : null,
    checkpoint: digest,
    writes: [{ draft }, { release }],
  });
  return {
    ...step,
    ...gallery,
    release: { [release.id]: release },
    draft: { [draft.id]: draft },
    checkpoint: digest,
  };
}

export function galleryGuards(test, step, id, stale, denied, unavailable) {
  const r = step.release[id],
    ref = r.collectionsCompleted.at(-1);
  const check = (label, mutate, expected = stale) => {
    const next = clone(step);
    mutate(next);
    test("after " + ref + " " + label, next, expected);
  };
  check("lost checkpoint", (v) => delete v.checkpoint);
  check("changed Work policy", (v) => (v.policyDenied = "one"), {
    writes: [
      {
        release: {
          ...r,
          state: "needs_review",
          error: "Publication access changed. Review this release.",
        },
      },
    ],
  });
  check("changed source", (v) => v.work.one.revision++, {
    writes: [
      {
        release: {
          ...r,
          state: "needs_review",
          error: "The content changed. Refresh its preparation.",
        },
      },
    ],
  });
  check("foreign Work", (v) => (v.work.one.homeCellId = "elsewhere"), denied);
  check("lost prior output", (v) => (v.release[id].completed = []));
  if (step.offers) {
    check(
      "protected offer changed",
      (v) => v.offers["commerce:version-1"].snapshot.offer.version++,
    );
    check(
      "reviewed offer unavailable",
      (v) => (v.offersOffline = true),
      unavailable,
    );
  }
  check("changed checkpoint", (v) => (v.checkpoint = "different"));
  check("changed destination", (v) => (v.galleryDestination = "other"));
  check("manager removed", (v) => (v.manager = false), denied);
  check("other cell", (v) => (v.home = "other"), denied);
  check(
    "reordered receipts",
    (v) => (v.release[id].collectionsCompleted = ["forged"]),
  );
  check(
    "changed placement",
    (v) => (v.children.section[0].addedAt = "2026-11-20T00:00:00.000Z"),
  );
  check("changed title", (v) => {
    v.collection[ref].title = "new";
    v.context.collections = Object.values(v.collection);
  });
  check(
    "changed publication",
    (v) =>
      (v.organization.publications.find(
        (p) => p.collectionId === ref && p.destination === "native",
      ).release = "unpublished"),
  );
  check("authority unavailable", (v) => (v.memberOffline = true), unavailable);
  check("member access revoked", (v) => (v.excludedMember = "one"), {
    writes: [
      {
        release: {
          ...r,
          state: "needs_review",
          error: "Required gallery results are unavailable.",
        },
      },
    ],
  });
}
