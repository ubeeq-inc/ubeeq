// Prove the encrypted connection and audit format under the original storage lock.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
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

// Run the adapter's actual bounded scheduler, with a new vault view each
// time. A lost delete reply can only settle on a subsequent confirmed miss.
const idle = [false, false, 0, 0, 0, 0],
  selected = [true, false, 0, 0, 0, 0],
  skipped = [true, false, 0, 1, 0, 0],
  retired = [true, false, 1, 0, 0, 0],
  conflict = [true, false, 1, 1, 0, 0],
  disconnected = [true, true, 1, 0, 0, 0],
  later = [true, false, 0, 0, 1, 0];
const safe = ["read:safe", "delete:safe"];
const both = ["read:old", "delete:old", ...safe];
const hook = ["read:current", "reconcile"];
const migration = ["drain", "lost-hook", "late-subscription"];
const page = Array.from({ length: 21 }, (_, i) => "version-" + i);
const offset = Math.floor(Date.parse(at) / 60000) % page.length;
const ordered = [...page.slice(offset), ...page.slice(0, offset)];
const scheduled = [
  [
    "paged",
    [[true, false, 20, 0, 0, 1], retired],
    ordered.flatMap((name) => ["read:" + name, "delete:" + name]),
  ],
  ["scheduled", [[true, false, 2, 0, 0, 0], idle], both],
  ["shared", [conflict, skipped], safe],
  ["lost-delete", [[true, false, 1, 0, 1, 0], retired], [...both, "read:old"]],
  ["replacement", [conflict, skipped], [...both, "read:old"]],
  ["wrong-ticket", [conflict, skipped], ["read:old", ...safe, "read:old"]],
  ["late-alias", [conflict, skipped], ["read:old", ...safe]],
  ["drain", [disconnected, idle], [...hook, "delete:current"]],
  ["lost-hook", [later, disconnected], [...hook, ...hook, "delete:current"]],
  ["late-subscription", [skipped, selected], ["read:current"]],
].map(([mode, reports, expectedCalls]) => ({
  deployment: "maintenance-" + mode,
  mode,
  scheduler: true,
  reports,
  expectedCalls,
}));

async function verifyScheduled(rust, oracle, test) {
  const { deployment, mode } = test;
  const store = open(rust, deployment);
  const get = async (s) => ({
    app: await s.get(deployment, "app"),
    audits: await s.connectionAudits("writer"),
  });
  const { app, audits } = await get(store);
  const bindings = await store.transaction((tx) =>
    tx.list("paymentCredentialObject"),
  );
  for (const binding of bindings) {
    assert.equal(binding.schemaVersion, 1);
    assert.equal(binding.deploymentId, deployment);
    assert.equal(binding.environment, "sandbox");
    assert.equal(binding.ownerId, "writer");
    assert.equal(binding.connectionId, "app");
    const hash = (s) => createHash("sha256").update(s).digest("base64url");
    const names = mode === "paged" ? page : ["old", "safe", "current"];
    assert.ok(
      names.some((name) => hash(deployment + "/" + name) === binding.id),
    );
    assert.equal(binding.objectFingerprint, hash("vault\0sealed"));
  }
  const internal = JSON.stringify([bindings, audits]);
  assert.ok(!internal.includes(deployment + "/"));
  assert.doesNotMatch(internal, /sensitive_provider_detail|sealed/);
  if (mode === "paged") {
    assert.deepEqual(app.retiredCredentialReferences, []);
    assert.equal(bindings.length, 21);
    assert.equal(
      audits.filter((a) => a.action === "paypal.credential_retired").length,
      21,
    );
    return;
  }
  if (mode === "late-subscription") {
    assert.equal(app.lastError, "migration_orders_require_reconciliation");
    assert.equal(app.credentialReference, deployment + "/current");
    assert.equal(app.acceptsCheckouts, false);
    assert.equal(bindings.length, 0);
    return;
  }
  const drained = migration.includes(mode);
  if (drained) {
    assert.equal(app.state, "disconnected");
    assert.equal(app.credentialReference, undefined);
    assert.equal(bindings.length, 1);
    if (mode === "lost-hook")
      assert.equal(
        audits.find((a) => a.action === "paypal.disconnect_failed").code,
        "provider_outcome_unknown",
      );
  } else {
    const pending = !["scheduled", "lost-delete"].includes(mode);
    assert.deepEqual(
      app.retiredCredentialReferences,
      pending ? [deployment + "/old"] : [],
    );
    assert.equal(app.credentialReference, deployment + "/current");
    assert.equal(
      audits.filter((a) => a.action === "paypal.credential_retired").length,
      pending ? 1 : 2,
    );
    assert.equal(bindings.length, pending && mode !== "replacement" ? 1 : 2);
  }
  if (!["scheduled", "drain", "lost-delete"].includes(mode)) return;

  const previous = await seed(oracle, test);
  const actor = {
    deploymentId: deployment,
    ownerId: "writer",
    actorId: "paypal-maintenance",
  };
  let deleted = 0,
    calls = 0;
  const old = new PayPalConnections({
    store: previous,
    callbackBaseUrl: "https://api.example.test",
    now: () => new Date(at),
    authorize: async (who, action) => {
      assert.deepEqual(who, actor);
      assert.equal(action, "manage");
    },
    vault: {
      read: async ({ reference }) => {
        assert.equal(reference, deployment + "/current");
        return Buffer.from("dummy");
      },
      revoke: async () => {
        if (++calls === 1 && mode === "lost-delete") throw Error("lost");
      },
    },
    fetch: async (url, init) => {
      const { pathname } = new URL(url);
      if (pathname === "/v1/oauth2/token")
        return Response.json({
          access_token: "dummy",
          token_type: "Bearer",
          expires_in: 300,
        });
      if (pathname === "/v1/notifications/webhooks" && init.method === "GET")
        return Response.json({
          webhooks: [
            {
              id: "OTHER",
              url: "https://api.example.test/unrelated",
              event_types: [],
            },
            {
              id: "HOOK",
              url: "https://api.example.test/api/webhooks/paypal/app",
              event_types: [],
            },
          ],
        });
      assert.equal(pathname, "/v1/notifications/webhooks/HOOK");
      assert.equal(init.method, "DELETE");
      deleted++;
      return new Response(null, { status: 204 });
    },
  });
  if (drained) await old.disconnect(actor, "sandbox", "app");
  else
    for (let n = 0; n < 2; n++)
      await old.retryCredentialCleanup(actor, "sandbox", "app");
  assert.equal(deleted, Number(drained));
  assert.deepEqual({ app, audits }, await get(previous));
}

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
  if (migration.includes(mode))
    Object.assign(app, {
      webhookUrl: "https://api.example.test/api/webhooks/paypal/app",
      webhookId: "HOOK",
      drainingUntil: at,
      acceptsCheckouts: false,
      subscribedEvents: ["PAYMENT.CAPTURE.COMPLETED"],
      retiredCredentialReferences: [],
    });
  if (mode === "paged")
    app.retiredCredentialReferences = page.map((n) => deployment + "/" + n);
  const save = async (row) =>
    store.withLock(row, () =>
      store.save(row, 0, { actorId: "seed", action: "create", at }),
    );
  await save(app);
  if (mode === "setup" || mode === "shared")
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

await compare(
  "retirement",
  [...cases, ...scheduled],
  seed,
  async (rust, oracle, test) => {
    if (test.scheduler) return verifyScheduled(rust, oracle, test);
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
  },
);
console.log(
  "Verified two retirement comparisons, five exclusive ownership safeguards and ten scheduled maintenance cases.",
);
