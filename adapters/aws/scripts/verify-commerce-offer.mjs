// Cross-language read and competing connection update, loopback only.
import assert from "node:assert/strict";
import {execFile} from "node:child_process";
import {randomUUID} from "node:crypto";
import {promisify} from "node:util";
import {CreateTableCommand, DeleteTableCommand, DynamoDBClient} from "@aws-sdk/client-dynamodb";
import {DynamoDBDocumentClient} from "@aws-sdk/lib-dynamodb";
import {DynamoCommerceStore} from "../dist/commerce.js";

const disabling = process.argv[2] === "disable";
const url = new URL(process.env.TEST_DYNAMODB_ENDPOINT);
assert.equal(url.origin, "http://127.0.0.1:" + url.port);
const table = disabling ? process.env.REVIEW_TABLE : "rust-offer-review-" + randomUUID();
assert.match(table, /^rust-offer-review-[0-9a-f-]{36}$/);
const client = new DynamoDBClient({
  endpoint:url.origin, region:"us-east-1",
  credentials:{accessKeyId:"DUMMYLOCALTEST", secretAccessKey:"DUMMYLOCALTEST"},
});
const store = new DynamoCommerceStore("tenant", DynamoDBDocumentClient.from(client),
  table, "x".repeat(32), {partition:"PK",sort:"SK"});
const scope = {deploymentId:"tenant",ownerId:"writer",environment:"sandbox"};
const update = async () => store.withLock(scope, async () => {
  const previous = await store.get("tenant", "app");
  assert.equal(previous?.revision ?? 0, disabling ? 1 : 0);
  const record = {...scope, id:"app", merchantId:"merchant", state:"verified",
    acceptsCheckouts:!disabling, revision:disabling ? 2 : 1, credentialReference:"fixture-ref"};
  await store.save(record,record.revision-1,{at:"2026-01-01T00:00:00Z",action:"fixture"});
});
try {
  if (disabling) {
    await update();
  } else {
    await client.send(new CreateTableCommand({
      TableName:table, BillingMode:"PAY_PER_REQUEST",
      AttributeDefinitions:["PK","SK"].map(AttributeName => ({AttributeName,AttributeType:"S"})),
      KeySchema:[{AttributeName:"PK", KeyType:"HASH"},{AttributeName:"SK", KeyType:"RANGE"}],
    }));
    try {
      await update();
      const offer = {...scope,id:"v2",offerId:"series",version:2,connectionId:"app",
        currency:"USD",amountMinor:1250,title:"Monthly",merchantId:"merchant",published:true,files:[],benefits:[{type:"gallery",resourceId:"full"}]};
      await store.transaction(tx => tx.insert("offer",offer));
      const {stdout} = await promisify(execFile)("cargo",[
        "test","--locked","--offline","--manifest-path","rust/adapters/aws-commerce/Cargo.toml",
        "--features","management","--test","offer","--","--ignored",
      ],{env:{...process.env, REVIEW_TABLE:table, REVIEW_PORT:url.port,
        REVIEW_EXPECTED:JSON.stringify({offer,connection:{id:"app",merchantId:"merchant"}})},
        timeout:240000});
      assert.match(stdout,/1 passed; 0 failed/);
      assert.equal((await store.get("tenant","app")).acceptsCheckouts,false);
      await store.transaction(tx => assert.deepEqual(tx.get("offer","v2"),offer));
      console.log("Commerce offer snapshot and competing connection update passed.");
    } finally {
      await client.send(new DeleteTableCommand({TableName:table}));
    }
  }
} finally {
  client.destroy();
}
