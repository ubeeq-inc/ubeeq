// Compare the original queue with independent Rust observations.
import assert from "node:assert/strict";
import { CommerceService } from "../../../packages/commerce/dist/index.js";
import {
  compare,
  open,
  at,
  key,
  hash,
  snapshot,
} from "./commerce-worker-fixtures.mjs";
const capture = "PAYMENT.CAPTURE.COMPLETED";
const comparisons = [
  ["capture", capture],
  ["review", capture],
  ["approve-event", "CHECKOUT.ORDER.APPROVED"],
  ["revoke-event", "CHECKOUT.PAYMENT-APPROVAL.REVERSED"],
  ["unrelated", "OTHER.EVENT"],
  ["approve", null, "APPROVED"],
  ["void", null, "VOIDED"],
  ["subscription", null, "ACTIVE"],
  ["reverse"],
];
const guards = [
  ...[
    "expired",
    "missing",
    "foreign",
    "disconnected",
    "timeout",
    "malformed",
    "mismatch",
    "late",
    "lost-lease",
  ].map((mode) => [mode, capture]),
  ["unconfirmed", null, "COMPLETED"],
  ["wrong-merchant", null, "APPROVED"],
  ["edited", null, "APPROVED"],
  ["rotation"],
];
const cases = [...comparisons, ...guards].map(([mode, event, status]) => ({
  mode,
  event,
  status,
  deployment: "tenant-" + mode,
  evidence: {
    merchantId: "seller",
    currency: "USD",
    paidMinor: mode === "review" ? 1100 : 1200,
    refundedMinor: 0,
    status: "completed",
    updatedAt: at,
    buyerEmail: "Reader@Example.test",
    captureId: "CAP",
    mappingId: "mapped",
    orderId: "O-CAP",
  },
}));
async function seed(table, { mode, event, evidence, deployment, status }) {
  const store = open(table, deployment);
  const scope = {
    deploymentId: deployment,
    ownerId: "writer",
    environment: "sandbox",
    createdAt: at,
    updatedAt: at,
  };
  const app = {
    ...scope,
    id: "app",
    clientId: "client",
    merchantId: "seller",
    webhookId: "WH",
    credentialReference: deployment + "/test",
    state: "configured",
    revision: 1,
  };
  const orderEvent = ["approve-event", "revoke-event"].includes(mode);
  const previous = ["reverse", "rotation"].includes(mode);
  if (mode !== "missing") {
    const record = { ...app };
    if (mode === "disconnected") record.state = "disconnected";
    if (mode === "foreign") record.ownerId = "unrelated";
    await store.withLock(record, () =>
      store.save(record, 0, { actorId: "test", action: "setup", at }),
    );
  }
  await store.transaction((tx) => {
    const id = hash(
      JSON.stringify([
        "external-mapping",
        deployment,
        "writer",
        "sandbox",
        "seller",
        "mapped",
      ]),
    );
    tx.insert("offer", {
      ...scope,
      connectionId: "app",
      merchantId: "seller",
      currency: "USD",
      amountMinor: 1200,
      version: 1,
      published: false,
      files: ["file"],
      benefits: [{ type: "download", resourceId: "file" }],
      id: "book",
      offerId: "book",
      external: { mappingId: "mapped", validatedAt: at },
    });
    tx.insert(
      "externalMapping",
      {
        ...scope,
        id,
        merchantId: "seller",
        mappingId: "mapped",
        offerVersionId: "book",
        evidenceId: "proof",
      },
      [id],
    );
    if ((!event && !previous) || orderEvent) {
      tx.insert("checkout", {
        ...scope,
        id: "order",
        reference: "ref",
        connectionId: "app",
        merchantId: mode === "wrong-merchant" ? "unrelated" : "seller",
        state: "pending",
        providerOrderId: mode === "subscription" ? "I-1" : "O-CAP",
        ...(mode === "subscription"
          ? { billing: { providerPlanId: "P-1" } }
          : {}),
      });
    }
  });
  if (event || previous) {
    const eventType = event ?? capture;
    const resource = { id: orderEvent ? "O-CAP" : "CAP" };
    const rawBody = Buffer.from(
      JSON.stringify({ id: "EV", event_type: eventType, resource }),
    );
    const receivedAt =
      mode === "expired"
        ? "2023-11-30T00:00:00.000Z"
        : "2024-01-31T12:34:55.789Z";
    const receipt = {
      connection: app,
      eventId: "EV",
      eventType,
      rawBody,
      receivedAt,
    };
    assert.equal(await store.acceptEvent(receipt), "accepted");
    assert.equal(await store.acceptEvent(receipt), "duplicate");
  }
  const service = new CommerceService({
    store,
    tokenKey: key,
    now: () => new Date(at),
    publicBaseUrl: "https://local.example.test",
    markVerified: (scope, id, merchantId, at) =>
      store.withLock(scope, async () => {
        const current = await store.get(deployment, id);
        assert.equal(current.merchantId, merchantId);
        await store.save(
          {
            ...current,
            state: "verified",
            lastVerifiedPaymentAt: at,
            updatedAt: at,
            revision: current.revision + 1,
          },
          current.revision,
          { actorId: "payment-worker", action: "paypal.payment_verified", at },
        );
      }),
    provider: {
      reconcile: async (source, connection, reference) => {
        assert.equal(connection, "app");
        assert.equal(source.deploymentId, deployment);
        if (reference.eventId)
          return reference.eventType === capture ? [evidence] : [];
        if (reference.captureId) {
          assert.equal(reference.captureId, evidence.captureId);
          return [{ ...evidence, status: "reversed" }];
        }
        assert.equal(reference.orderId, source.providerOrderId);
        return [];
      },
      orderStatus: async () =>
        status === "VOIDED" ? "failed" : status?.toLowerCase(),
      subscriptionStatus: async () => status,
    },
  });
  if (previous) {
    assert.equal((await service.runNextJob("fixture")).state, "done");
    // Leave the claim mail to the separate delivery worker.
    await store.transaction((tx) => {
      for (const job of tx
        .list("job")
        .filter((j) => j.kind === "claim_email")) {
        tx.put("job", { ...job, dueAt: "2024-02-01T00:00:00.000Z" });
      }
    });
  }
  return service;
}
function checkGuard({ mode, event }, rows) {
  const job = rows.job.find((j) => j.kind === (event ? "event" : "reconcile"));
  assert.ok(job, mode);
  if (mode === "late") {
    assert.deepEqual(
      [job.attempts, job.state, job.leaseId],
      [2, "done", "replacement"],
    );
    assert.equal(rows.payment.length, 1);
    assert.equal(rows.claim.length, 1);
    assert.equal(rows.app.revision, 2);
    return;
  }
  if (mode === "lost-lease") {
    assert.deepEqual([job.state, job.leaseId], ["running", "replacement"]);
  } else {
    assert.equal(job.state, "failed", mode);
    assert.equal(job.dueAt, "2024-01-31T12:34:58.789Z");
    assert.equal(
      job.lastError,
      mode === "expired"
        ? "event_payload_expired_recheck_required"
        : event
          ? "event_reconciliation_failed"
          : "reconciliation_failed",
    );
  }
  assert.equal(
    rows.job.some((j) => j.kind === "capture"),
    false,
  );
  if (mode === "rotation") {
    assert.equal(rows.app.revision, 3);
    assert.equal(rows.payment[0].state, "completed");
    assert.equal(rows.purchase[0].state, "active");
  } else {
    assert.equal(
      rows.payment.length +
        rows.purchase.length +
        rows.claim.length +
        rows.entitlement.length,
      0,
    );
    assert.equal(rows.app?.revision, mode === "missing" ? undefined : 1);
  }
  if (mode === "edited") assert.equal(rows.checkout[0].state, "failed");
}
await compare(
  "observations",
  cases,
  seed,
  async (rust, oracle, test, index) => {
    const saved = await snapshot(rust, test.deployment);
    if (index < comparisons.length) {
      const service = await seed(oracle, test);
      if (!test.event) await service.schedule();
      const job = await service.runNextJob("fixture");
      assert.equal(job?.kind, test.event ? "event" : "reconcile");
      assert.equal(job.state, "done");
      const expected = await snapshot(oracle, test.deployment);
      assert.deepEqual(saved, expected);
      console.log("Matched", test.mode);
    } else {
      checkGuard(test, saved);
      console.log("Guarded", test.mode);
    }
  },
);
