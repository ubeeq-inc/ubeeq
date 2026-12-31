// Compare the original queue with independent Rust observations in fresh
// encrypted tables. Only the loopback DynamoDB Local endpoint is accepted.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { createHash, createHmac, randomUUID } from "node:crypto";
import { promisify } from "node:util";
import {
  CreateTableCommand,
  DeleteTableCommand,
  DynamoDBClient,
} from "@aws-sdk/client-dynamodb";
import { DynamoDBDocumentClient } from "@aws-sdk/lib-dynamodb";
import { CommerceService } from "../../../packages/commerce/dist/index.js";
import { DynamoCommerceStore } from "../dist/commerce.js";

const url = new URL(process.env.TEST_DYNAMODB_ENDPOINT);
assert.equal(url.origin, "http://127.0.0.1:" + url.port);
const client = new DynamoDBClient({
  endpoint: url.origin,
  region: "us-east-1",
  credentials: {
    accessKeyId: "DUMMYLOCALTEST",
    secretAccessKey: "DUMMYLOCALTEST",
  },
});
const document = DynamoDBDocumentClient.from(client);
const at = "2024-01-31T12:34:56.789Z";
const key = "x".repeat(32);
const hash = (text) => createHash("sha256").update(text).digest("hex");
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
function open(table, deployment) {
  return new DynamoCommerceStore(deployment, document, table, key, {
    partition: "PK",
    sort: "SK",
  });
}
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
const uuid = /^[0-9a-f-]{36}$/;
async function snapshot(table, deployment) {
  const store = open(table, deployment);
  const rows = await store.transaction((tx) =>
    Object.fromEntries(
      [
        "event",
        "job",
        "payment",
        "purchase",
        "entitlement",
        "refund",
        "claim",
        "checkout",
        "audit",
        "offer",
        "externalMapping",
      ].map((kind) => [kind, tx.list(kind)]),
    ),
  );
  for (const claim of rows.claim) {
    assert.match(claim.id, uuid);
    const token = createHmac("sha256", key)
      .update(JSON.stringify([deployment, "claim", claim.id]))
      .digest("base64url");
    assert.equal(claim.tokenHash, hash(token));
    const mail = rows.job.filter(
      (j) => j.kind === "claim_email" && j.referenceId === claim.id,
    );
    assert.equal(mail.length, 1);
    assert.match(mail[0].id, uuid);
    mail[0].id = "mail-" + claim.purchaseId;
    claim.id = mail[0].referenceId = "claim-" + claim.purchaseId;
    claim.tokenHash = "verified";
  }
  for (const job of rows.job) {
    if (job.leaseId && job.leaseId !== "replacement") {
      assert.match(job.leaseId, /^(fixture|replacement):[0-9a-f-]{36}$/);
      job.leaseId = job.leaseId.split(":")[0];
    }
  }
  for (const audit of rows.audit) {
    assert.match(audit.id, uuid);
    audit.id = "generated-" + audit.action;
  }
  for (const list of Object.values(rows))
    list.sort((a, b) => a.id.localeCompare(b.id));
  return {
    ...rows,
    app: await store.get(deployment, "app"),
    history: await store.connectionAudits("writer"),
  };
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
const tables = [];
try {
  for (const prefix of ["rust", "node"]) {
    const table = prefix + "-commerce-observe-" + randomUUID();
    await client.send(
      new CreateTableCommand({
        TableName: table,
        BillingMode: "PAY_PER_REQUEST",
        AttributeDefinitions: ["PK", "SK"].map((AttributeName) => ({
          AttributeName,
          AttributeType: "S",
        })),
        KeySchema: [
          { AttributeName: "PK", KeyType: "HASH" },
          { AttributeName: "SK", KeyType: "RANGE" },
        ],
      }),
    );
    tables.push(table);
  }
  const [rust, oracle] = tables;
  for (const test of cases) await seed(rust, test);
  const result = await promisify(execFile)(
    "cargo",
    [
      "test",
      "--locked",
      "--offline",
      "--manifest-path",
      "rust/adapters/aws-commerce/Cargo.toml",
      "--features",
      "management",
      "--test",
      "observations",
      "--",
      "--ignored",
      "--nocapture",
    ],
    {
      env: {
        ...process.env,
        OBS_PORT: url.port,
        OBS_TABLE: rust,
        OBS_CASES: JSON.stringify(cases),
      },
      timeout: 600000,
    },
  );
  assert.match(result.stdout, /1 passed; 0 failed/);
  for (const [index, test] of cases.entries()) {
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
  }
} finally {
  try {
    await Promise.all(
      tables.map((TableName) =>
        client.send(new DeleteTableCommand({ TableName })),
      ),
    );
  } finally {
    client.destroy();
  }
}
