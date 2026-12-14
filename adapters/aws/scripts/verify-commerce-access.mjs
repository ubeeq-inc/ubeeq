// Seed encrypted records through the Node adapter and read them back after
// two Rust calls. The existing SQLite oracle runs independently.
import assert from "node:assert/strict";
import {execFile} from "node:child_process";
import {randomUUID} from "node:crypto";
import {rmdir, rm} from "node:fs/promises";
import {join} from "node:path";
import {DatabaseSync} from "node:sqlite";
import {promisify} from "node:util";
import {CreateTableCommand, DeleteTableCommand, DynamoDBClient} from "@aws-sdk/client-dynamodb";
import {DynamoDBDocumentClient} from "@aws-sdk/lib-dynamodb";
import {DynamoCommerceStore} from "../dist/commerce.js";

const url = new URL(process.env.TEST_DYNAMODB_ENDPOINT);
assert.equal(url.origin, "http://127.0.0.1:" + url.port);
const client = new DynamoDBClient({
  endpoint: url.origin, region: "us-east-1",
  credentials: {accessKeyId:"DUMMYLOCALTEST", secretAccessKey:"DUMMYLOCALTEST"},
});
const run = promisify(execFile);
function normalize(rows) {
  return rows.map(([kind, row]) => {
    if (kind === "audit" || row.kind === "discord") {
      assert.match(row.id, /^[0-9a-f-]{36}$/);
      row.id = "generated";
    }
    return [kind, row];
  }).sort((a,b) => JSON.stringify(a).localeCompare(JSON.stringify(b)));
}
async function compare(mode, table) {
  const {stdout} = await run(process.execPath, ["rust/adapters/local-commerce/tests/reference.mjs", mode]);
  const {dir, access, repeated, prepared, restored, rows} = JSON.parse(stdout);
  try {
    const db = new DatabaseSync(join(dir, "rust.sqlite"), {readOnly:true});
    const seed = db.prepare("SELECT kind,payload FROM commerce_records ORDER BY kind,id").all();
    const unique = db.prepare("SELECT kind,key,record_id FROM commerce_uniques").all();
    db.close();
    const store = new DynamoCommerceStore("tenant",DynamoDBDocumentClient.from(client),table,
      "x".repeat(32),{partition:"PK",sort:"SK"});
    await store.transaction(tx => {
      for (const {kind,payload} of seed) {
        const row = JSON.parse(payload);
        const keys = unique.filter(u => u.kind === kind && u.record_id === row.id);
        tx.insert(kind, row, keys.map(u => u.key));
      }
    });
    const fixture = {access, repeated, prepared, next:mode === "restore" ? restored : prepared};
    const result = await run("cargo", ["test","--locked","--offline",
      "--manifest-path","rust/adapters/aws-commerce/Cargo.toml","--features","management",
      "--test","access","--","--ignored","--nocapture"],{
      env:{...process.env,ACCESS_TABLE:table,ACCESS_PORT:url.port,ACCESS_FIXTURE:JSON.stringify(fixture)},
      timeout:600000,
    });
    assert.match(result.stdout,/1 passed; 0 failed/);
    const kinds = new Set([...rows.map(([kind])=>kind), ...seed.map(row=>row.kind),
      "asset","offer","job","audit","package","entitlement","gift","rate"]);
    const saved = await store.transaction(tx =>
      [...kinds].flatMap(kind => tx.list(kind).map(row => [kind,row])));
    assert.deepEqual(normalize(saved), normalize(rows), mode);
    console.log(mode, saved.length, "records matched after replay");
  } finally {
    for (const name of ["node.sqlite","rust.sqlite"]) {
      for (const suffix of ["","-wal","-shm"]) await rm(join(dir,name + suffix), {force:true});
    }
    await rmdir(dir);
  }
}
try {
  for (const mode of ["refresh","restore","invalid"]) {
    const table = "rust-commerce-access-" + randomUUID();
    await client.send(new CreateTableCommand({
      TableName:table, BillingMode:"PAY_PER_REQUEST",
      AttributeDefinitions:["PK","SK"].map(AttributeName => ({AttributeName,AttributeType:"S"})),
      KeySchema:[{AttributeName:"PK",KeyType:"HASH"},{AttributeName:"SK",KeyType:"RANGE"}],
    }));
    try {
      await compare(mode, table);
    } finally {
      await client.send(new DeleteTableCommand({TableName:table}));
    }
  }
} finally {
  client.destroy();
}
