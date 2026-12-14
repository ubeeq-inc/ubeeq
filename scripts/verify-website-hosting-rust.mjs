// Capture the existing adapter's wire contract using synthetic provider replies.
import assert from "node:assert/strict";
import {execFileSync} from "node:child_process";
import {CloudflarePagesWebsiteHostingAdapter,NetlifyWebsiteHostingAdapter,createHostingPublicProbe} from "../packages/integrations/dist/index.js";

const marker="a".repeat(64);
const files=new Map([["index.html","home"],["café/index.html","gallery"],["assets/main.css","style"],
  ["assets/photo.png","photo"],["assets/gallery-viewer.js","script"],["ubeeq-release.json",JSON.stringify({release:marker})]]
  .map(([name,value])=>[name,Buffer.from(value)]));
const trace=[],locations=[];
let published="old";
const probe=createHostingPublicProbe({
  authorizeUrl:async url=>assert.equal(url.origin,"https://site.example"),
  fetch:async(url,init)=>{
    locations.push([init.method,url]);
    if(init.method==="GET")return Response.json({release:marker});
    const type=url.endsWith(".css")?"text/css":url.endsWith(".png")?"image/png":url.endsWith(".js")?"application/javascript":"text/html";
    return new Response(null,{status:url.includes("ubeeq-missing-")?404:200,headers:{"content-type":type}});
  }
});
const adapter=new NetlifyWebsiteHostingAdapter({credential:async()=>"fixture",probe,
  fetch:async(url,init)=>{
    const {pathname,search,origin}=new URL(url);
    assert.equal(origin,"https://api.netlify.com");
    const body=typeof init.body==="string"?JSON.parse(init.body):init.body?.toString()??null;
    trace.push([init.method??"GET",pathname+search,body]);
    if(pathname==="/api/v1/sites/site")return Response.json({id:"site",account_id:"account",published_deploy:{id:published},ssl_url:"https://site.example"});
    if(pathname.endsWith("/deploys"))return Response.json({id:"new",site_id:"site",required:[body.files["/café/index.html"]]});
    if(pathname.endsWith("/restore"))published="new";
    return Response.json({id:"new",site_id:"site",state:"ready"});
  }
});
const ctx={target:{remoteId:"site",accountId:"account",publicUrl:"https://site.example/",config:{}},
  connection:{authorization:"oauth",family:"netlify",state:"connected"},artifact:{marker,files},checkpoint:{},
  saveCheckpoint:async d=>{ctx.checkpoint=d;trace.push(["saved",d.releaseId,d.data.previousReleaseId]);},
  beforeActivation:async()=>trace.push(["armed"])};
await adapter.prepare(ctx);
const outcome=await adapter.activate(ctx);
assert.equal(outcome.state,"activated");
const verification=await adapter.verify(ctx,outcome);
assert.ok(verification.publicConfirmed&&verification.associationConfirmed);
execFileSync("cargo",["test","--locked","--manifest-path","rust/integrations/website-hosting/Cargo.toml",
  "--test","hosting","node_wire_contract","--","--ignored","--exact"],{
  stdio:"inherit",env:{...process.env,HOSTING_WIRE:JSON.stringify({trace,locations})}
});

// Compare Direct Upload with duplicate content, Unicode paths and both special files.
const accountId="0123456789abcdef0123456789abcdef";
const uploads=[];
let fields;
const pages = new CloudflarePagesWebsiteHostingAdapter({
  credential:async()=>"local",
  fetch:async (url,init)=>{
    const path=new URL(url).pathname;
    const ok=result=>Response.json({success:true,result});
    const body=init.body;
    if(path.endsWith("/upload-token"))return ok({jwt:"temp"});
    if(path.endsWith("/check-missing"))return ok(JSON.parse(body).hashes);
    if(path.endsWith("/upload"))uploads.push(...JSON.parse(body));
    if(path.endsWith("/upload")||path.endsWith("/upsert-hashes"))return ok({});
    if(path.endsWith("/deployments")){
      assert.equal(await body.get("_redirects").text(),"/old / 301");
      assert.equal(await body.get("_headers").text(),"/*");
      fields=Object.fromEntries([...body].filter(([,value])=>typeof value==="string"));
      fields.manifest=JSON.parse(fields.manifest);
      return ok({id:"new"});
    }
    if(path.endsWith("/deployments/new"))return ok({id:"new",environment:"production",
      deployment_trigger:{metadata:fields},latest_stage:{status:"success"}});
    assert.ok(path.endsWith("/projects/sample"));
    return ok({id:"project",production_branch:"main",domains:["site.example"],
      canonical_deployment:{id:fields?"new":"old"}});
  }
});
const pagesCtx={
  target:{accountId,remoteId:"project",publicUrl:"https://site.example/",activeReleaseId:"old",
    config:{projectName:"sample",productionBranch:"main"}},
  connection:{accountId,family:"cloudflare-pages",authorization:"api_token",state:"connected"},
  attemptId:"attempt-1",artifact:{marker,files:new Map([
    ["index.html","home"],["café/index.html","home"],["_redirects","/old / 301"],
    ["_headers","/*"],["ubeeq-release.json",JSON.stringify({release:marker})],["assets/main.css","test"]].map(([p,b])=>[p,Buffer.from(b)]))},
  beforeActivation:async()=>{},saveCheckpoint:async d=>{pagesCtx.checkpoint=d;}
};
await pages.validateTarget(pagesCtx.target,pagesCtx.connection);
pagesCtx.checkpoint=await pages.prepare(pagesCtx);
assert.equal((await pages.activate(pagesCtx)).state,"activated");
assert.equal(uploads.length,3);
execFileSync("cargo",["test","--locked","--manifest-path","rust/integrations/website-hosting/Cargo.toml",
  "--test","pages","node_pages_contract","--","--ignored","--exact"],{
  stdio:"inherit",env:{...process.env,PAGES_WIRE:JSON.stringify({fields,uploads})}
});
