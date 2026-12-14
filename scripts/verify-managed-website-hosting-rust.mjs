// Exercise the existing adapter without creating AWS clients or resolving credentials.
import {AwsWebsiteHostingAdapter} from "../adapters/aws/dist/index.js";
import {createHash} from "node:crypto";
import {execFileSync} from "node:child_process";
import assert from "node:assert/strict";

const site=createHash("sha256").update(JSON.stringify(["space","target"])).digest("hex").slice(0,32);
const target={workspaceId:"space",id:"target",accountId:"fixture",remoteId:site,ownershipMarker:"owner",
  publicUrl:"https://"+site+".example.test/",basePath:"/",activeGeneration:0};
const files=new Map([
  ["index.html",Buffer.from("home")],
  ["assets/"+"b".repeat(64)+".png",Buffer.from("asset")],
  ["embedding.json",Buffer.from(JSON.stringify({mode:"selected",origins:["https://site.test","https://a.test"]}))]
]);
const artifact={files,digest:"a".repeat(64)};
const objects={},keys={};
let version=0;
const s3={async send(command){
  const p=command.input;
  assert.equal(p.Bucket,"private");
  switch(command.constructor.name){
    case "PutObjectCommand":
      assert.equal(p.IfNoneMatch,"*");
      assert.equal(p.CacheControl,"public, max-age=31536000, immutable");
      assert.equal(p.ChecksumSHA256,createHash("sha256").update(p.Body).digest("base64"));
      objects[p.Key]=[p.ChecksumSHA256,p.Body.length,p.ContentType];
      return {};
    case "HeadObjectCommand":
      assert.equal(p.ChecksumMode,"ENABLED");
      return {ChecksumSHA256:objects[p.Key][0],ContentLength:objects[p.Key][1]};
    default:assert.fail("Unexpected object store command");
  }
}};
const kvs={async send(command){
  const p=command.input;
  assert.equal(p.KvsARN,"fixture-store");
  switch(command.constructor.name){
    case "DescribeKeyValueStoreCommand":return {ETag:String(version)};
    case "GetKeyCommand":
      if(!(p.Key in keys))throw Object.assign(new Error("absent"),{name:"ResourceNotFoundException"});
      return {Value:JSON.stringify(keys[p.Key])};
    case "UpdateKeysCommand":
      assert.equal(p.IfMatch,String(version++));
      assert.ok(p.Puts.length<=50);
      for(const {Key,Value} of p.Puts)keys[Key]=JSON.parse(Value);
      return {};
    default:assert.fail("Unexpected key value store command");
  }
}};
const adapter=new AwsWebsiteHostingAdapter({id:"local",accountId:"fixture",bucket:"private",keyValueStoreArn:"fixture-store"},
  {s3,kvs,inspect:async()=>({privateBucket:true,originAccessControl:true,hostnameAssociated:true,
    functionAssociated:true,embeddingPolicyAssociated:true}),probe:async()=>assert.fail("Unexpected external probe")});
const ctx={target,generation:1,artifact,beforeActivation:async()=>{},beforeUpload:async()=>{}};
ctx.checkpoint=await adapter.prepare(ctx);
assert.equal((await adapter.activate(ctx)).state,"activated");
const active=structuredClone({objects,keys});
target.activeGeneration=1;
target.activeReleaseId=artifact.digest;
await adapter.suspend(target);
await adapter.resume(target,async()=>{});
assert.equal((await adapter.unpublish({...ctx,generation:2,artifact:undefined,operation:"unpublish"})).state,"disabled");
execFileSync("cargo",["test","--locked","--manifest-path","rust/adapters/aws-website-hosting/Cargo.toml",
  "--test","managed","node_managed_contract","--","--ignored","--exact"],{
  stdio:"inherit",env:{...process.env,AWS_HOSTING_WIRE:JSON.stringify([active,{objects,keys}])}
});
