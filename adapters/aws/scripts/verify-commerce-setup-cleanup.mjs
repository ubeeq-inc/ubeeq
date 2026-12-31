// Compare scheduler cleanup on separate encrypted local tables. The
// revocation port only records calls against synthetic immutable identities.
import assert from "node:assert/strict";
import { CommerceService } from "../../../packages/commerce/dist/index.js";
import { at, compare, key, open } from "./commerce-worker-fixtures.mjs";

const keep = [0, 0, 0, 0],
  removed = [1, 0, 0, 0],
  conflict = [0, 1, 0, 0],
  retry = [0, 0, 1, 0];
const once = ["lookup", "first"];
const test = (mode, report, calls = [], second) => ({
  mode,
  deployment: "setup-" + mode,
  report,
  calls,
  second,
});
const matched = [
  test("empty", keep),
  test("current", keep),
  test("expired", removed, once, keep),
  test("boundary", removed, once),
  test("absent", removed, ["lookup"]),
  test("failed", retry, once),
];
const guarded = [
  test("consumed", removed, once),
  test("wrong-vault", keep),
  test("foreign", conflict, ["lookup"]),
  test("read-error", retry, ["lookup"]),
  test("lost-reply", retry, [...once, "lookup"], removed),
  test("shared", conflict),
  test("both-expired", [0, 2, 0, 0]),
  test("unrelated", [1, 1, 0, 0], ["lookup", "second"]),
  test("active-payment", conflict),
  test("pending-payment", conflict),
  test("retired-payment", conflict),
  test("share-before", conflict, ["lookup"]),
  test("change-before", conflict, ["lookup"]),
  test("change-after", conflict, once),
  test("share-after", conflict, once),
  test("rotate", [0, 0, 1, 1], [...once, "lookup", "second"], [1, 0, 0, 1]),
];
const completed = [
  test("direct", undefined, once),
  test("direct-pending"),
  test("direct-wrong-vault"),
  test("direct-replaced"),
  test("direct-shared"),
  test("direct-pending-payment"),
  test("direct-change-before", undefined, ["lookup"]),
  test("direct-lost-reply", undefined, [...once, "lookup"]),
];
const cases = [...matched, ...guarded, ...completed];
const then = "2024-01-31T11:00:00.000Z";
const later = "2024-02-01T00:00:00.000Z";
const all = (store) => store.transaction((tx) => tx.list("discordSetup"));

async function seed(table, { deployment, mode }) {
  const store = open(table, deployment);
  const base = {
    deploymentId: deployment,
    environment: "sandbox",
    ownerId: "author",
    createdAt: then,
    updatedAt: then,
  };
  const a = {
    ...base,
    id: "a",
    customerId: "reader",
    subjectId: "actor",
    expiresAt: then,
    credentialReference: deployment + "/a",
  };
  if (mode.startsWith("direct")) {
    const service = new CommerceService({
      store,
      tokenKey: key,
      publicBaseUrl: "https://example.test",
      now: () => new Date(at),
    });
    a.customerId = (await service.customerProfile("actor")).id;
    a.expiresAt = later;
  }
  if (mode === "current" || mode === "consumed") a.expiresAt = later;
  if (mode === "boundary") a.expiresAt = at;
  if (mode === "consumed") a.consumedAt = then;
  if (mode === "foreign") a.credentialReference = "other/a";
  if (mode.endsWith("-payment")) {
    const app = {
      ...base,
      id: "payment",
      ownerId: "different",
      environment: "live",
      clientId: "client",
      state: "configured",
      revision: 1,
      credentialReference:
        mode === "active-payment"
          ? a.credentialReference
          : deployment + "/payment",
      ...(mode.endsWith("pending-payment")
        ? { pendingCredentialReference: a.credentialReference }
        : {}),
      retiredCredentialReferences:
        mode === "retired-payment" ? [a.credentialReference] : [],
    };
    await store.withLock(app, () =>
      store.save(app, 0, { actorId: "fixture", action: "setup", at }),
    );
  }
  await store.transaction((tx) => {
    if (mode !== "empty") tx.insert("discordSetup", a);
    if (["shared", "both-expired", "unrelated", "direct-shared"].includes(mode))
      tx.insert("discordSetup", {
        ...a,
        id: "shared",
        ownerId: "other",
        expiresAt: mode === "both-expired" ? then : later,
      });
    if (mode.startsWith("direct"))
      tx.insert("discordSetup", {
        ...a,
        id: "unrelated",
        ownerId: "other",
        expiresAt: then,
        credentialReference: deployment + "/b",
      });
    if (["rotate", "unrelated"].includes(mode))
      tx.insert("discordSetup", {
        ...a,
        id: "b",
        credentialReference: deployment + "/b",
      });
  });
  return store;
}

await compare("setup", cases, seed, async (rust, oracle, test, index) => {
  const { deployment, mode } = test;
  const actual = await all(open(rust, deployment));
  const original = await seed(oracle, test);
  const expected = await all(original);
  if (index < matched.length || ["shared", "change-after"].includes(mode)) {
    const attempts = [];
    const service = new CommerceService({
      store: original,
      tokenKey: key,
      publicBaseUrl: "https://example.test",
      now: () => new Date(at),
      discordTokens: {
        async revoke(ref) {
          assert.equal(ref, deployment + "/a");
          attempts.push("first");
          if (mode === "failed") throw new Error("unavailable");
          if (mode === "change-after")
            await original.transaction((tx) =>
              tx.put("discordSetup", {
                ...expected[0],
                subjectId: "replacement",
                credentialReference: deployment + "/b",
                expiresAt: later,
              }),
            );
        },
      },
    });
    await service.schedule();
    assert.deepEqual(
      attempts,
      ["empty", "current"].includes(mode) ? [] : ["first"],
    );
    if (index < matched.length) {
      assert.deepEqual(actual, await all(original));
      return;
    }
    // Legacy cleanup also removes the matching setup when the reference is
    // shared or a different setup has replaced it. Preserve both in Rust.
    assert.deepEqual(
      (await all(original)).map((s) => s.id),
      mode === "shared" ? ["shared"] : [],
    );
  }
  if (mode.startsWith("direct")) {
    const selected = expected.find((s) => s.id === "a");
    if (["direct", "direct-lost-reply"].includes(mode))
      expected.splice(expected.indexOf(selected), 1);
    else if (mode !== "direct-pending") {
      selected.consumedAt = at;
      if (["direct-replaced", "direct-change-before"].includes(mode))
        selected.subjectId = "replacement";
    }
  }
  if (["consumed", "lost-reply"].includes(mode)) expected.length = 0;
  if (["unrelated", "rotate"].includes(mode)) expected.splice(1, 1);
  if (["change-before", "change-after"].includes(mode))
    expected[0].subjectId = "replacement";
  if (mode === "change-after")
    Object.assign(expected[0], {
      credentialReference: deployment + "/b",
      expiresAt: later,
    });
  if (["share-before", "share-after"].includes(mode))
    expected.push({
      ...expected[0],
      id: "b",
      ownerId: "other",
      expiresAt: later,
    });
  assert.deepEqual(actual, expected, mode);
  if (mode.endsWith("-payment"))
    assert.deepEqual(
      await open(rust, deployment).get(deployment, "payment"),
      await original.get(deployment, "payment"),
    );
});
console.log(
  "Verified setup cleanup",
  matched.length,
  "original comparisons and",
  guarded.length,
  "safety cases and",
  completed.length,
  "guild configuration cases",
);
