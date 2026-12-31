// Compare durable checkout records under simulated creation and capture.
import assert from "node:assert/strict";
import { CommerceService } from "../../../packages/commerce/dist/index.js";
import {
  at,
  hash,
  key,
  open,
  snapshot,
  compare,
} from "./commerce-worker-fixtures.mjs";

const matched = [
  "create-pending",
  "create-bind",
  "create-subscription",
  "create-expired",
  "capture-paid",
  "capture-review",
];
const guarded = [
  "create-erased",
  "create-denied",
  "create-foreign",
  "create-erased-during",
  "create-edited",
  "create-merchant",
  "create-late",
  "create-invalid",
  "create-lost",
  "capture-existing",
  "capture-stale",
  "capture-foreign",
  "capture-before-send",
  "capture-denied",
  "capture-erased",
  "capture-wait",
  "capture-unknown",
  "capture-late",
  "capture-lost",
  "capture-empty",
  "capture-uncertain",
];
const cases = [...matched, ...guarded].map((mode) => ({
  mode,
  deployment: "tenant-" + mode,
  receipt: {
    orderId: mode === "create-subscription" ? "I-1" : "ORDER",
    merchantId: mode === "create-merchant" ? "other" : "seller",
    approvalUrl:
      mode === "create-invalid"
        ? "https://www.paypal.com/approve"
        : "https://www.sandbox.paypal.com/approve",
    ...(mode === "create-subscription" ? { planId: "P-1" } : {}),
  },
  evidence: {
    orderId: "ORDER",
    reference: "ref-charge",
    captureId: "CAP",
    merchantId: "seller",
    currency: "USD",
    status: "completed",
    paidMinor: mode === "capture-review" ? 1100 : 1200,
    refundedMinor: 0,
    updatedAt: at,
    buyerEmail: "Reader@Example.test",
  },
}));

async function seed(table, { deployment, mode, evidence, receipt }) {
  const store = open(table, deployment);
  const scope = {
    deploymentId: deployment,
    environment: "sandbox",
    ownerId: "writer",
    createdAt: at,
    updatedAt: at,
  };
  const merchant = mode === "create-bind" ? {} : { merchantId: "seller" };
  const app = {
    ...scope,
    ...merchant,
    id: "app",
    state: "configured",
    clientId: "reader",
    revision: 1,
    webhookId: "WH",
    credentialReference: "test/reference",
  };
  if (mode.endsWith("-foreign")) app.ownerId = "foreign";
  await store.withLock(app, () =>
    store.save(app, 0, { actorId: "test", action: "setup", at }),
  );
  const creating = mode.startsWith("create-");
  const kind = creating ? "create_order" : "capture";
  const expired = mode === "create-expired";
  const money = {
    ...scope,
    ...merchant,
    amountMinor: 1200,
    currency: "USD",
    connectionId: "app",
    ...(mode === "create-subscription"
      ? { billing: { interval: "month" } }
      : {}),
  };
  await store.transaction((tx) => {
    tx.insert("customer", {
      ...scope,
      id: "buyer",
      ownerId: "buyer",
      environment: "live",
      subjectId: "buyer",
      ...(mode.endsWith("-erased") ? { erasedAt: at } : {}),
    });
    tx.insert("offer", {
      ...money,
      id: "book",
      offerId: "logical",
      version: 1,
      files: ["file"],
      benefits: [{ type: "download", resourceId: "file" }],
    });
    tx.insert("checkout", {
      ...money,
      id: "charge",
      customerId: "buyer",
      offerVersionId: "book",
      reference: "ref-charge",
      captureRequestId: "stable-charge",
      state: creating ? "creating" : "pending",
      ...(expired ? { createdAt: "2024-01-31T06:00:00.000Z" } : {}),
      ...(!creating ? { providerOrderId: "ORDER" } : {}),
    });
    const id = hash(
      JSON.stringify(["job", deployment, "writer", "sandbox", kind, "charge"]),
    );
    tx.insert("job", {
      ...scope,
      id,
      kind,
      referenceId: "charge",
      dueAt: at,
      state: "pending",
      attempts: expired ? 1 : 0,
    });
  });
  const save = (scope, id, merchantId, verified) =>
    store.withLock(scope, async () => {
      const current = await store.get(deployment, id);
      if (!verified && current.merchantId) return;
      await store.save(
        {
          ...current,
          merchantId,
          revision: current.revision + 1,
          ...(verified ? { state: "verified", lastVerifiedPaymentAt: at } : {}),
        },
        current.revision,
        {
          actorId: verified ? "payment-worker" : "checkout-worker",
          action: verified
            ? "paypal.payment_verified"
            : "paypal.merchant_bound",
          at,
        },
      );
    });
  return new CommerceService({
    store,
    tokenKey: key,
    now: () => new Date(at),
    publicBaseUrl: "https://local.example.test",
    assertEligible: async (order) => assert.equal(order.ownerId, "writer"),
    assertOfferEligible: async (_, offer) => assert.equal(offer.id, "book"),
    bindMerchant: (scope, id, merchantId) => save(scope, id, merchantId, false),
    markVerified: (scope, id, merchantId) => save(scope, id, merchantId, true),
    provider: {
      createOrder: async (order) => {
        assert.equal(order.reference, "ref-charge");
        return receipt;
      },
      capture: async (order) =>
        assert.equal(order.captureRequestId, "stable-charge"),
      reconcile: async (_, id, target) => {
        assert.equal(id, "app");
        assert.equal(target.orderId, "ORDER");
        return [evidence];
      },
    },
  });
}

function checkIntent(rows, mode) {
  const intents = rows.audit.filter((a) => a.action === "capture.request");
  const sent = [
    "capture-paid",
    "capture-review",
    "capture-lost",
    "capture-late",
    "capture-empty",
    "capture-uncertain",
  ].includes(mode);
  assert.equal(intents.length, Number(sent));
  if (!sent) return;
  const [intent] = intents;
  const job = rows.job.find((j) => j.kind === "capture");
  assert.equal(intent.id, hash(JSON.stringify(["capture.request", job.id])));
  assert.equal(intent.resourceId, "charge");
  assert.equal(intent.actorId, "fixture");
  assert.equal(intent.reason, "stable-charge");
  assert.equal(intent.deploymentId, job.deploymentId);
  assert.equal(intent.ownerId, "writer");
  // The Rust-only append-only reservation is asserted independently.
  rows.audit = rows.audit.filter((a) => a !== intent);
}

function checkRecovery(mode, rows) {
  const job = rows.job.find((j) =>
    ["create_order", "capture"].includes(j.kind),
  );
  const [order] = rows.checkout;
  if (mode === "create-lost") {
    assert.deepEqual(
      [job.state, job.attempts, order.state, order.providerOrderId],
      ["done", 2, "pending", "ORDER"],
    );
  } else if (
    ["capture-existing", "capture-lost", "capture-late"].includes(mode)
  ) {
    assert.deepEqual(
      [job.state, job.attempts, order.state],
      ["done", mode === "capture-existing" ? 1 : 2, "completed"],
    );
    assert.equal(rows.payment.length, 1);
    assert.equal(rows.purchase.length, 1);
    assert.equal(rows.entitlement.length, 1);
    assert.equal(
      rows.history.filter((a) => a.action === "paypal.payment_verified").length,
      1,
    );
    return;
  } else if (mode === "create-late") {
    assert.equal(job.state, "running");
    assert.equal(order.providerOrderId, undefined);
  } else if (mode === "capture-wait") {
    assert.equal(job.state, "pending");
    assert.equal(job.lastError, undefined);
  } else {
    assert.equal(job.state, "failed");
    const uncertain = [
      "capture-uncertain",
      "capture-empty",
      "capture-unknown",
    ].includes(mode);
    assert.equal(
      job.lastError,
      uncertain
        ? "provider_outcome_unknown"
        : mode.startsWith("create-")
          ? "provider_creation_unconfirmed"
          : "capture_failed",
    );
    assert.equal(
      job.attempts,
      ["capture-uncertain", "capture-empty"].includes(mode) ? 2 : 1,
    );
    if (mode.startsWith("create-"))
      assert.equal(order.providerOrderId, undefined);
  }
  assert.equal(
    rows.payment.length + rows.purchase.length + rows.entitlement.length,
    0,
  );
  assert.equal(rows.app.revision, 1);
}

await compare("orders", cases, seed, async (rust, oracle, test, index) => {
  const rows = await snapshot(rust, test.deployment);
  checkIntent(rows, test.mode);
  if (index < matched.length) {
    const service = await seed(oracle, test);
    assert.equal((await service.runNextJob("fixture")).state, "done");
    const expected = await snapshot(oracle, test.deployment);
    assert.deepEqual(rows, expected);
    console.log("Matched", test.mode);
  } else {
    checkRecovery(test.mode, rows);
    console.log("Guarded", test.mode);
  }
});
