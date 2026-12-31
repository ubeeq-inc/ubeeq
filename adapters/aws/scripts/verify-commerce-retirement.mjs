// Prove the encrypted connection and audit format under the original storage lock.
import assert from "node:assert/strict";
import { PayPalConnections } from "@ubeeq/integrations";
import { at, compare, open } from "./commerce-worker-fixtures.mjs";

const cases = [
  "ordinary",
  "lost-reply",
  "active",
  "pending",
  "retired",
  "duplicate",
  "setup",
].map((mode) => ({
  deployment: "payment-" + mode,
  mode,
  expectedCalls:
    mode === "ordinary"
      ? ["old", "safe"]
      : mode === "lost-reply"
        ? ["old", "safe", "old"]
        : ["safe"],
}));

async function seed(table, { deployment, mode }) {
  const store = open(table, deployment);
  const old = deployment + "/old";
  const scope = {
    deploymentId: deployment,
    ownerId: "writer",
    environment: "sandbox",
  };
  const app = {
    ...scope,
    id: "app",
    clientId: "client",
    state: "configured",
    revision: 1,
    createdAt: at,
    updatedAt: at,
    credentialReference: deployment + "/current",
    retiredCredentialReferences: [
      old,
      ...(mode === "duplicate" ? [old] : []),
      deployment + "/safe",
    ],
  };
  const save = async (row) =>
    store.withLock(row, () =>
      store.save(row, 0, { actorId: "seed", action: "create", at }),
    );
  await save(app);
  if (mode === "setup")
    await store.transaction((tx) =>
      tx.insert("discordSetup", {
        ...scope,
        id: "role",
        ownerId: "separate",
        environment: "live",
        credentialReference: old,
        expiresAt: at,
      }),
    );
  if (["active", "pending", "retired"].includes(mode))
    await save({
      ...app,
      id: "other",
      ownerId: "separate",
      environment: "live",
      credentialReference: mode === "active" ? old : deployment + "/other",
      retiredCredentialReferences: mode === "retired" ? [old] : [],
      ...(mode === "pending" ? { pendingCredentialReference: old } : {}),
    });
  return store;
}

await compare("retirement", cases, seed, async (rust, oracle, test) => {
  const { deployment, mode } = test;
  const next = open(rust, deployment);
  const previous = await seed(oracle, test);
  const calls = [];
  const actor = {
    deploymentId: deployment,
    ownerId: "writer",
    actorId: "migration-worker",
  };
  const original = new PayPalConnections({
    store: previous,
    callbackBaseUrl: "https://api.example.test",
    now: () => new Date(at),
    authorize: async (who, action) => {
      assert.deepEqual(who, actor);
      assert.equal(action, "manage");
    },
    vault: {
      revoke: async ({ reference, cellId }) => {
        assert.equal(cellId, deployment);
        assert.ok(reference.startsWith(deployment + "/"));
        calls.push(reference.split("/")[1]);
        if (mode === "lost-reply" && calls.length === 1) throw Error("lost");
      },
    },
  });
  for (let pass = 0; pass < 2; pass++)
    await original.retryCredentialCleanup(actor, "sandbox", "app");
  const saved = async (s) => ({
    app: await s.get(deployment, "app"),
    audits: await s.connectionAudits("writer"),
  });
  const actual = await saved(next);
  const before = await saved(previous);
  assert.deepEqual(
    await next.get(deployment, "other"),
    await previous.get(deployment, "other"),
  );
  assert.deepEqual(
    await next.transaction((tx) => tx.list("discordSetup")),
    await previous.transaction((tx) => tx.list("discordSetup")),
  );
  if (["ordinary", "lost-reply"].includes(mode)) {
    assert.deepEqual(calls, test.expectedCalls);
    assert.deepEqual(actual, before);
    assert.deepEqual(actual.app.retiredCredentialReferences, []);
  } else {
    // The original removes a shared or duplicated reference. Only the
    // independent retirement may succeed or be audited on the guarded path.
    assert.ok(calls.includes("old"));
    assert.deepEqual(before.app.retiredCredentialReferences, []);
    assert.deepEqual(
      actual.app.retiredCredentialReferences,
      Array(mode === "duplicate" ? 2 : 1).fill(deployment + "/old"),
    );
    assert.deepEqual(actual.audits, before.audits.slice(0, 2));
    assert.equal(actual.app.revision, 2);
  }
  assert.equal(actual.app.credentialReference, deployment + "/current");
  assert.ok(!JSON.stringify(actual.audits).includes(deployment + "/"));
});
console.log(
  "Verified two retirement comparisons and five exclusive ownership safeguards.",
);
