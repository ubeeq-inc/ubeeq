// Exercise both implementations on one disposable loopback table.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { randomUUID } from "node:crypto";
import { promisify } from "node:util";
import { CreateTableCommand, DeleteTableCommand, DynamoDBClient } from "@aws-sdk/client-dynamodb";
import { DynamoDBDocumentClient } from "@aws-sdk/lib-dynamodb";
import { DynamoCommerceStore } from "../dist/commerce.js";

const url = new URL(process.env.TEST_DYNAMODB_ENDPOINT);
assert.equal(url.origin, "http://127.0.0.1:" + url.port);
const client = new DynamoDBClient({
  endpoint: url.origin, region: "us-east-1",
  credentials: {accessKeyId:"DUMMYLOCALTEST", secretAccessKey:"DUMMYLOCALTEST"},
});
const table = "rust-commerce-lock-" + randomUUID();
await client.send(new CreateTableCommand({
  TableName:table, BillingMode:"PAY_PER_REQUEST",
  AttributeDefinitions:["PK","SK"].map(AttributeName => ({AttributeName,AttributeType:"S"})),
  KeySchema:[{AttributeName:"PK",KeyType:"HASH"},{AttributeName:"SK",KeyType:"RANGE"}],
}));
try {
  const store = new DynamoCommerceStore("tenant",DynamoDBDocumentClient.from(client),table,
    "x".repeat(32),{partition:"PK",sort:"SK"});
  const scope = {deploymentId:"tenant",ownerId:"writer",environment:"live"};
  const run = async phase => {
    const {stdout} = await promisify(execFile)("cargo",["test","--locked","--offline",
      "--manifest-path","rust/adapters/aws-commerce/Cargo.toml","--features","management","--test","storage_lock","--","--ignored"],{
      env:{...process.env,LOCK_TABLE:table,LOCK_PORT:url.port,LOCK_PHASE:phase},timeout:180000,
    });
    assert.match(stdout,/1 passed; 0 failed/);
  };
  await store.withLock({...scope,ownerId:"discord-role-"+"a".repeat(64)},()=>run("role-busy"));
  await store.withLock(scope,()=>run("busy"));
  await run("acquire");
  await store.transaction(tx=>{
    assert.ok(tx.get("audit","committed"));
    assert.equal(tx.get("audit","stale"),undefined);
  });
  console.log("Storage lock contention, renewal, fencing and encrypted snapshot checks passed.");
} finally {
  await client.send(new DeleteTableCommand({TableName:table}));
  client.destroy();
}
