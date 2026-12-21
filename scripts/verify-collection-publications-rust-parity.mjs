// Compare the public Rust library to the original production functions.
// Node is used only as an independent test oracle.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import {
  nativeCollectionIsReleased,
  planNativeCollectionPublication,
  isNativeDestination,
  aggregateNativePublications,
  resolveNativePublication,
  evaluateWorkNativePublicationEligibility,
} from "@ubeeq/core";
import {
  resolveCollectionVolume,
  resolvedCollectionMembers,
} from "@ubeeq/runtime/retained-preparation-host";

process.env.TZ = "UTC";
const cases = [],
  expected = [];
const now = "2026-03-02T00:00:00.000Z",
  prior = "2026-03-01T23:59:59.999Z",
  later = "2026-03-02T00:00:00.001Z";
function add(input, answer) {
  cases.push(input);
  expected.push(answer);
}
const base = {
  creatorId: "a",
  status: "live",
  destination: "regional",
  visibility: "public",
};
const aliases = ["regional", "other"];
for (const rows of [
  [],
  [base],
  [{ ...base, visibility: "private" }],
  [{ ...base, creatorId: "b" }],
  [{ ...base, status: "draft" }],
  [{ ...base, destination: "external" }],
  [{ ...base, providerData: { nativeDestination: "external" } }],
  [{ ...base, providerData: { nativeDestination: "other" } }],
  [base, { ...base, destination: "native", visibility: "unlisted" }],
  [{ ...base, destination: "native", visibility: "private" }, base],
  [base, { ...base, destination: "other" }],
  [{ creatorId: "a", status: "live", destination: "native" }],
]) {
  for (const status of ["ready", "archived", "deleted"]) {
    for (const destination of ["native", "other", "external"]) {
      for (const policy of [true, false]) {
        const result = await evaluateWorkNativePublicationEligibility({
          workId: "w",
          creatorId: "a",
          workStatus: status,
          destination,
          publications: rows,
          options: { nativeDestinationAliases: aliases },
          policyCheck: () => policy,
        });
        add(
          { op: "work", rows, aliases, destination, status, policy },
          {
            recognized: isNativeDestination(destination, aliases),
            live: aggregateNativePublications(rows, aliases),
            resolved: resolveNativePublication(rows, aliases) ?? null,
            eligibility: result,
          },
        );
      }
    }
  }
}
const phases = ["published", "draft", "unpublished", "scheduled"];
for (const release of phases) {
  for (const scheduledAt of [
    undefined,
    "bad",
    prior,
    now,
    later,
    "2026-03-01T19:00:00-05:00",
    "2026-03-02T00:00:00",
  ]) {
    for (const clock of [now, "bad"]) {
      add(
        { op: "released", release, scheduledAt, now: clock },
        nativeCollectionIsReleased({ release, scheduledAt }, clock),
      );
    }
  }
}
const members = ["a", "b", "c", "d", "e"];
const eligibility = [
  { workId: "a", allowed: false, reason: "superseded" },
  { workId: "b", allowed: false, reason: "ownership changed" },
  { workId: "c", allowed: true },
  { workId: "a", allowed: true },
];
const original = {
  collectionId: "c",
  destination: "native",
  revision: 1,
  release: "published",
  audience: "public",
  scope: "selected",
  selectedWorkIds: ["a", "b", "d"],
  releasedWorkIds: ["d", "b", "a"],
  updatedAt: prior,
  offerId: "example",
  includedWorkIds: ["prior"],
  excluded: [{ workId: "a", reason: "old" }],
  extension: { revision: 3 },
};
function plan(patch, read = false, ids = members, clock = now) {
  const publication = { ...original, ...patch };
  const input = {
    op: "plan",
    read,
    publication,
    members: ids,
    eligibility,
    now: clock,
  };
  const keep = (id) => ids.includes(id);
  const current = read
    ? {
        ...publication,
        selectedWorkIds: publication.selectedWorkIds.filter(keep),
        releasedWorkIds: publication.releasedWorkIds.filter(keep),
      }
    : publication;
  const release =
    read && nativeCollectionIsReleased(current, clock)
      ? "published"
      : current.release;
  try {
    const answer = planNativeCollectionPublication({
      publication: { ...current, release },
      memberIds: ids,
      eligibility,
      now: clock,
    });
    add(input, { ...answer, release: publication.release });
  } catch (error) {
    assert.equal(error.code, "invalid_collection_publication");
    add(input, { error: error.code });
  }
}
for (const release of phases) {
  for (const scope of ["selected", "released"]) {
    for (const scheduledAt of [undefined, "bad", prior, now, later]) {
      for (const read of [true, false]) {
        for (const releasedWorkIds of [
          [],
          ["a", "b", "d"],
          ["e", "b", "a", "c"],
          ["gone", "c"],
          ["b", "b"],
        ]) {
          plan({ release, scope, scheduledAt, releasedWorkIds }, read);
        }
      }
    }
  }
}
for (const patch of [
  { collectionId: "" },
  { destination: "" },
  { audience: "" },
  { revision: 0 },
  { revision: 1.5 },
  { revision: 2 ** 53 },
  { release: "review" },
  { scope: "other" },
  { publishedAt: prior },
  { selectedWorkIds: ["a", "a"] },
  { selectedWorkIds: ["gone"] },
])
  plan(patch);
plan({}, false, [...members, "a"]);
plan({}, false, members, "bad");

const collection = (id, volumeIds = [], extra = {}) => ({
  tenantId: "t",
  creatorId: "a",
  collectionId: id,
  volumeIds,
  type: "volume",
  updatedAt: now,
  status: "published",
  ...extra,
});
const member = (id, workId, position) => ({
  collectionId: id,
  workId,
  position,
  representationId: id + "-pin",
  addedAt: prior,
});
async function expand(collections, entries = []) {
  const root = collections[0],
    order = collections
      .map((v) => v.collectionId)
      .sort((a, b) => a.localeCompare(b));
  const input = {
    op: "resolve",
    collections,
    members: entries,
    root: root.collectionId,
    order,
  };
  const store = {
    async listCreatorCollections() {
      return collections;
    },
    async listCollectionWorks(_, id) {
      return entries
        .filter((row) => row.collectionId === id)
        .sort((a, b) => a.position - b.position);
    },
  };
  const host = { conflict: (message) => new Error(message) };
  try {
    const resolved = await resolvedCollectionMembers(store, "t", root, host);
    const records =
      root.type === "volume"
        ? (
            await resolveCollectionVolume(
              root,
              collections,
              async () => [],
              host,
            )
          ).collections
        : [root];
    add(input, {
      collectionIds: records.map((row) => row.collectionId),
      members: resolved,
    });
  } catch (error) {
    assert.match(error.message, /^Circular Volume|^Restore or remove/);
    add(input, { error: error.message });
  }
}
const root = collection("top"),
  a = collection("a", ["top"]),
  b = collection("b", ["top"]),
  leaf = collection("child", ["b", "a"], { type: "gallery" });
const rows = [
  member("top", "direct", 2),
  member("child", "shared", 9),
  member("a", "first", 3),
  member("b", "direct", 1),
  member("a", "shared", 1),
  member("child", "last", 4),
];
await expand([root, b, a, leaf], rows);
await expand([root, a, b, leaf], rows);
await expand([{ ...root, type: "gallery" }, a, b, leaf], rows);
await expand([root, collection("a", ["top", "b"]), collection("b", ["a"])]);
await expand([collection("top", ["top"])]);
for (const change of [
  { deletedAt: now },
  { archivedAt: now },
  { status: "archived" },
  { managementState: "archived" },
])
  await expand([root, { ...a, ...change }]);
for (let size = 1; size < 32; size++) {
  const children = Array.from({ length: size }, (_, i) =>
    collection("c" + i, ["top"]),
  );
  await expand(
    [root, ...children.reverse()],
    children.map((item, i) => member(item.collectionId, "work" + (i % 5), i)),
  );
}
const output = execFileSync(
  "cargo",
  [
    "run",
    "--quiet",
    "--offline",
    "--locked",
    "--manifest-path",
    "rust/packages/collection-publications/Cargo.toml",
    "--example",
    "compare",
  ],
  {
    input: cases.map((v) => JSON.stringify(v)).join("\n") + "\n",
    encoding: "utf8",
    maxBuffer: 8 * 1024 * 1024,
  },
);
const actual = output
  .trim()
  .split("\n")
  .map((line) => JSON.parse(line));
assert.equal(actual.length, expected.length);
actual.forEach((row, i) =>
  assert.deepEqual(
    row,
    JSON.parse(JSON.stringify(expected[i])),
    "case " + i + ": " + JSON.stringify(cases[i]),
  ),
);
console.log(
  "Compared",
  actual.length,
  "native release, publication and volume fixtures.",
);
