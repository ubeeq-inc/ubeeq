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
export const at = "2024-01-31T12:34:56.789Z";
export const key = "x".repeat(32);
export const hash = (text) => createHash("sha256").update(text).digest("hex");
export function open(table, deployment) {
  return new DynamoCommerceStore(deployment, document, table, key, {
    partition: "PK",
    sort: "SK",
  });
}

const uuid = /^[0-9a-f-]{36}$/;
export async function snapshot(table, deployment) {
  const store = open(table, deployment);
  const rows = await store.transaction((tx) =>
    Object.fromEntries(
      [
        "event",
        "job",
        "payment",
        "customer",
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
    if (audit.action === "capture.request") continue;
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
export async function compare(driver, cases, seed, verify) {
  assert.ok(["observations", "orders", "setup", "retirement"].includes(driver));
  const tables = [];
  try {
    for (const prefix of ["rust", "node"]) {
      const table = prefix + "-commerce-" + driver + "-" + randomUUID();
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
        driver,
        "--",
        "--ignored",
        "--nocapture",
      ],
      {
        env: {
          ...process.env,
          COMMERCE_PORT: url.port,
          COMMERCE_TABLE: rust,
          COMMERCE_CASES: JSON.stringify(cases),
        },
        timeout: 600000,
      },
    );
    assert.match(result.stdout, /1 passed; 0 failed/);
    for (const [index, test] of cases.entries())
      await verify(rust, oracle, test, index);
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
}
