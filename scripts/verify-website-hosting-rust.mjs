// Capture the existing adapter's wire contract using synthetic provider replies.
import assert from "node:assert/strict";
import {execFileSync} from "node:child_process";
import {SftpWebsiteHostingAdapter,CloudflarePagesWebsiteHostingAdapter,NetlifyWebsiteHostingAdapter,createHostingPublicProbe} from "../packages/integrations/dist/index.js";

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

// Capture complete remote trees, including retained releases and unmanaged files.
async function sftpLifecycle(mode) {
  const owner="a".repeat(64), digest="b".repeat(64), release="c".repeat(64);
  const rows=new Map([["/managed",null],["/managed/ubeeq-owner.txt",owner],["/managed/local.txt","keep"]]);
  const session={
    realpath:async path=>path,
    stat:async path=>rows.has(path)?{directory:rows.get(path)===null,symlink:typeof rows.get(path)?.link==="string"}:undefined,
    mkdir:async path=>rows.set(path,null),
    read:async path=>Buffer.from(rows.get(path)),
    write:async (path,data)=>rows.set(path,Buffer.from(data).toString()),
    readlink:async path=>rows.get(path).link,
    symlink:async (link,path)=>rows.set(path,{link}),
    rename:async (from,to)=>{assert.ok(rows.has(from));rows.set(to,rows.get(from));rows.delete(from);},
    remove:async path=>rows.delete(path),
    rmdir:async path=>rows.delete(path),
    close:async()=>{}
  };
  const content=new Map([
    ["index.html","home"],["about/index.html","about"],["assets/"+release+".jpg","image"],
    ["ubeeq-release.json",JSON.stringify({release})]
  ].map(([path,value])=>[path,Buffer.from(value)]));
  const adapter=new SftpWebsiteHostingAdapter(mode,{
    connect:async()=>session,managedFiles:async()=>[...content.keys()]
  });
  const {createHash}=await import("node:crypto");
  const target={accountId:"account",ownershipMarker:owner,publicUrl:"https://site.example/",
    remoteId:createHash("sha256").update(JSON.stringify(["account","sftp.example",22,"/managed"])).digest("hex"),
    config:{root:"/managed",hostname:"sftp.example",port:22,stagingProtected:"confirmed",retainedAssetsMapping:"confirmed"}};
  const connection={family:"sftp",state:"connected",authorization:"ssh_key"};
  await adapter.validateTarget(target,connection);
  const ctx={target,connection,attemptId:"attempt",operation:"publish",generation:1,
    artifact:{digest,marker:release,files:content},beforeActivation:async()=>{}};
  ctx.checkpoint=await adapter.prepare(ctx);
  assert.equal((await adapter.activate(ctx)).state,"activated");
  assert.equal((await adapter.reconcile(ctx)).releaseId,digest);
  const published=Object.fromEntries(rows);
  const removal={...ctx,target:{...target,activeReleaseId:digest},operation:"unpublish",
    generation:2,attemptId:"remove",artifact:undefined,checkpoint:{}};
  assert.equal((await adapter.unpublish(removal)).state,"disabled");
  assert.equal((await adapter.reconcile(removal)).releaseId,"disabled-2");
  return {published,removed:Object.fromEntries(rows)};
}
const trees={pointer:await sftpLifecycle("pointer"),in_place:await sftpLifecycle("in_place")};
execFileSync("cargo",["test","--locked","--manifest-path","rust/integrations/website-hosting/Cargo.toml",
  "--test","sftp","node_sftp_contract","--","--ignored","--exact"],{
  stdio:"inherit",env:{...process.env,SFTP_WIRE:JSON.stringify(trees)}
});

const {verifySftpTransport}=await import("./website-sftp-loopback.mjs");
await verifySftpTransport();

async function verifyHostinger() {
  const {HostingerWebsiteHostingAdapter}=await import("../packages/integrations/dist/index.js");
  const wire=[];
  const adapter=new HostingerWebsiteHostingAdapter({
    credential:async()=>"local-fixture",probe,requestIntervalMs:0,
    fetch:async(url,init)=>{
      const {origin,pathname,search}=new URL(url);
      const method=init.method??"GET";
      const headers=new Headers(init.headers);
      if(origin==="https://srv42-files.hstgr.io"){
        assert.equal(headers.has("authorization"),false);
        assert.equal(headers.get("tus-resumable"),"1.0.0");
        assert.equal(headers.get("x-auth"),"temporary");
        assert.equal(headers.get("x-auth-rest"),"temporary-rest");
        if(method==="POST"){
          wire.push([method,String(url),Number(headers.get("upload-length"))]);
          return new Response(null,{status:201});
        }
        assert.equal(method,"PATCH");
        const offset=Number(headers.get("upload-offset"));
        wire.push([method,String(url),offset,init.body.length]);
        return new Response(null,{status:204,headers:{"Upload-Offset":String(offset+init.body.length)}});
      }
      assert.equal(origin,"https://developers.hostinger.com");
      wire.push([method,pathname+search,init.body?JSON.parse(init.body):null]);
      if(pathname.endsWith("/websites"))return Response.json({data:[{username:"user",domain:"site.example",client_id:42,
        website_type:"other",is_enabled:true,vhost_type:"main"}]});
      if(pathname.endsWith("/onboardings")||pathname.endsWith("/repositories"))return Response.json([]);
      if(pathname.endsWith("/settings"))return Response.json({is_enabled:false});
      if(pathname.endsWith("/files"))return Response.json({items:[],total_items:0});
      if(pathname.endsWith("/upload-urls"))return Response.json({url:"https://srv42-files.hstgr.io/data/",
        auth_key:"temporary",rest_auth_key:"temporary-rest"});
      assert.ok(pathname.endsWith("/deploy"));
      return Response.json({});
    }
  });
  const context={attemptId:"example",checkpoint:{},artifact:{files,marker,zip:Buffer.alloc(1048579,7)},
    target:{remoteId:"site.example",publicUrl:"https://site.example/",basePath:"/",accountId:"42",
      config:{username:"user",adoption:"replace_root"}},
    connection:{accountId:"42",family:"hostinger",authorization:"api_token",state:"connected"},
    beforeActivation:async()=>{},saveCheckpoint:async cp=>{context.checkpoint=cp;}};
  context.checkpoint=await adapter.prepare(context);
  assert.equal((await adapter.activate(context)).state,"pending");
  execFileSync("cargo",["test","--locked","--manifest-path","rust/integrations/website-hosting/Cargo.toml",
    "--test","hostinger","node_hostinger_contract","--","--ignored","--exact"],{
    stdio:"inherit",env:{...process.env,HOSTINGER_WIRE:JSON.stringify(wire)}
  });
}
await verifyHostinger();
