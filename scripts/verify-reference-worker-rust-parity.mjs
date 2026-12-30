// Real reference worker entry points and DynamoDB Local. The Lambda runtime and S3 use loopback traffic.
import assert from 'node:assert/strict';
import {execFileSync,spawn} from 'node:child_process';
import {createHash} from 'node:crypto';
import {once} from 'node:events';
import {readFileSync} from 'node:fs';
import {createServer} from 'node:http';
import {fileURLToPath} from 'node:url';
import {workerDatabase} from '../adapters/aws/scripts/reference-worker-fixture.mjs';

import {createServer as secureServer} from 'node:https';
import {mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';

// The existing upload adapter requires TLS. Trust a one-use loopback CA only in this child.
if(process.argv[2]!=='--fixture-child'){
  const dir=mkdtempSync(join(tmpdir(),'reference-worker-'));
  try{
    const cert=join(dir,'cert.pem'),key=join(dir,'key.pem');
    execFileSync('openssl',['req','-x509','-nodes','-newkey','rsa:2048','-days','1','-subj','/CN=127.0.0.1',
      '-addext','subjectAltName=IP:127.0.0.1','-keyout',key,'-out',cert],{stdio:'ignore'});
    execFileSync(process.execPath,[fileURLToPath(import.meta.url),'--fixture-child',key],
      {stdio:'inherit',env:{...process.env,NODE_EXTRA_CA_CERTS:cert}});
  }finally{rmSync(dir,{recursive:true,force:true});}
  process.exit(0);
}
const root = fileURLToPath(new URL('../',import.meta.url));
const fixture = JSON.parse(readFileSync(new URL('../migration/reference-worker-parity.json',import.meta.url)));
assert.deepEqual(fixture.node,{source:'apps/reference-api/src/lambda.ts',export:'worker'});
assert.equal(fixture.rust.manifest,'deployments/aws-serverless/migration-control-rust/Cargo.toml');
const helper = readFileSync(new URL('../adapters/aws/scripts/migration-fixture.mjs',import.meta.url));
assert.equal(createHash('sha256').update(helper).digest('hex'),fixture.adapterSha256);
const observer=readFileSync(new URL('../adapters/aws/scripts/reference-worker-fixture.mjs',import.meta.url));
assert.equal(createHash('sha256').update(observer).digest('hex'),fixture.observerSha256);
const database=()=>workerDatabase(process.env.TEST_DYNAMODB_ENDPOINT);
const build = execFileSync('cargo',['+1.100.0','build','--locked','--offline','--features','worker',
  '--manifest-path',fixture.rust.manifest,'--bin','reference-worker','--message-format=json'],
  {cwd:root,encoding:'utf8',maxBuffer:32*1024*1024});
const binary = build.trim().split('\n').map(line=>JSON.parse(line))
  .find(row=>row.target?.name==='reference-worker' && row.executable).executable;
const now = '2020-01-01T00:00:00.000Z';
const servers=[];
const {promise,reject}=Promise.withResolvers();
async function listen(handler,create=createServer) {
  const server=create(async (req,res)=>{
    try {
      const chunks=[];
      for await(const part of req) chunks.push(part);
      await handler(req,res,Buffer.concat(chunks));
    } catch(error){reject(error);res.destroy();}
  });
  servers.push(server);
  server.listen(0,'127.0.0.1');
  await once(server,'listening');
  return '127.0.0.1:'+server.address().port;
}


const digest=bytes=>createHash('sha256').update(bytes).digest('hex');
let pending,rust,current;
async function bootstrap(env,id,event){
  const reply=Promise.withResolvers();
  pending={id,event,reply};
  const child=spawn(binary,[],{env:{...env,AWS_LAMBDA_RUNTIME_API:runtime,AWS_LAMBDA_FUNCTION_NAME:'worker',
    AWS_LAMBDA_FUNCTION_VERSION:'1',AWS_LAMBDA_FUNCTION_MEMORY_SIZE:'256'},stdio:['ignore','inherit','inherit']});
  child.once('error',reply.reject);
  child.once('exit',code=>reply.reject(Error('Unexpected bootstrap exit '+code)));
  try {return await Promise.race([reply.promise,promise]);} finally {child.kill();pending=undefined;}
}
const prefix='/2018-06-01/runtime/invocation/';
const runtime=await listen((req,res,raw)=>{
  if(req.url===prefix+'next'){
    if(!pending || pending.sent) return;
    pending.sent=true;
    res.writeHead(200,{'lambda-runtime-aws-request-id':pending.id,'lambda-runtime-deadline-ms':String(Date.now()+30000),
      'content-type':'application/json'});
    return res.end(JSON.stringify(pending.event));
  }
  assert.equal(req.url,prefix+pending.id+'/response');
  res.writeHead(202).end();
  pending.reply.resolve(JSON.parse(raw));
});

const queue='arn:aws:sqs:us-east-1:000000000000:fixture';
const bucket='fixture-bucket';
let bytes,checksum,mime;
const fences=new Map();
let storageRestored=false;
const notices=[];
const writes=new Set();
async function storage(req,res,raw){
  const url=new URL(req.url,'http://127.0.0.1');
  const key=url.pathname.slice(('/'+bucket+'/').length);
  const source=key===current.source;
  assert.ok((req.headers.authorization??url.searchParams.get('X-Amz-Credential')).includes('/us-east-1/s3/aws4_request'));
  assert.ok(url.pathname.startsWith('/'+bucket+'/cells/a/creators/owner/'));
  if(key.startsWith('cells/a/creators/owner/uploads/') && req.method!=='GET'){
    const name=key.split('/').at(-1);
    if(req.method==='PUT'){
      assert.ok(['missing','race'].includes(name));
      assert.equal(req.headers['if-none-match'],'*');
      assert.equal(raw.length,0);
      assert.equal(req.headers['x-amz-checksum-sha256'],createHash('sha256').digest('base64'));
      assert.ok(!fences.has(name));
      fences.set(name,req.headers['x-amz-meta-ubeeq-upload-seal']);
      if(name==='race') return res.writeHead(412).end();
      // The marker was written but the response is lost.
      return res.destroy();
    }
    assert.equal(req.method,'HEAD');
    if(name==='unavailable'&&!storageRestored) return res.writeHead(403).end();
    if(['race','missing'].includes(name)&&!fences.has(name)) return res.writeHead(404).end();
    const sealed=name==='missing'||name==='bad-seal';
    const data=sealed?Buffer.alloc(0):bytes;
    if(sealed) res.setHeader('x-amz-meta-ubeeq-upload-seal',fences.get(name)??'wrong');
    res.setHeader('x-amz-version-id',sealed?'fence-v1':'v1');
    res.setHeader('last-modified',new Date(now).toUTCString());
    res.setHeader('content-length',data.length);
    res.setHeader('content-type',mime);
    res.setHeader('x-amz-meta-scope','private');
    res.setHeader('x-amz-meta-bytelength',data.length);
    res.setHeader('x-amz-meta-checksum',digest(data));
    res.setHeader('x-amz-checksum-sha256',createHash('sha256').update(data).digest('base64'));
    return res.end();
  }
  if(source){
    assert.equal(req.method,'GET');
    assert.equal(url.searchParams.get('versionId'),'v1');
  }else{
    assert.match(key,/^cells\/a\/creators\/owner\/renditions\/(?:processed-[a-f0-9]{64}|output-[a-f0-9]{64}-0)$/);
    if(req.method==='PUT'){
      assert.equal(req.headers['x-amz-meta-checksum'],checksum);
      if(rust){
        assert.equal(req.headers['if-none-match'],'*');
        assert.equal(decodeURIComponent(req.headers['x-amz-copy-source']),bucket+'/'+current.source+'?versionId=v1');
      }else assert.deepEqual(raw,bytes);
      assert.ok(!writes.has(key));
      writes.add(key);
      if(current.expire){
        // Simulate a worker losing its last lease after S3 committed bytes.
        const lease=await read(current.db,'durableJobs',current.jobId);
        assert.equal(lease.state,'leased');
        await seed(current.db,'durableJobs',{...lease,leaseExpiresAt:now});
      }
      if(current.lost) return res.destroy();
      res.setHeader('x-amz-version-id','v2');
      return res.end(rust?'<CopyObjectResult><ETag>"fixture"</ETag></CopyObjectResult>':'');
    }
    assert.ok(['GET','HEAD'].includes(req.method));
    if(!writes.has(key)) return res.writeHead(404).end('<Error><Code>NoSuchKey</Code></Error>');
  }
  res.setHeader('x-amz-version-id',source?'v1':'v2');
  res.setHeader('x-amz-meta-checksum',checksum);
  res.setHeader('last-modified',new Date(now).toUTCString());
  res.setHeader('x-amz-meta-bytelength',bytes.length);
  if(!source) res.setHeader('x-amz-checksum-sha256',Buffer.from(checksum,'hex').toString('base64'));
  res.setHeader('x-amz-meta-scope',source?'private':'public');
  res.setHeader('content-length',bytes.length);
  res.setHeader('content-type',mime);
  res.end(current.corrupt?Buffer.alloc(bytes.length):bytes);
}
const read=async(db,repo,id)=>(await db.get(repo+'#'+id,'record'))?.value;
const seed=(db,repository,value)=>db.put({pk:repository+'#'+value.id,sk:'record',repository,id:value.id,revision:value.revision,value});
async function compareClosure(db,config,worker){
  const hash=v=>digest(JSON.stringify(v));
  const make=(uploadId,expiresAt)=>{
    const expected={byteLength:42,checksum:'a'.repeat(64),mimeType:'image/png'};
    const identity=hash(['fixture',uploadId]);
    return {id:'upload-'+hash(['fixture','runtime-upload',uploadId]),namespace:'runtime-upload',
      instanceId:'fixture',scopeId:'owner',key:uploadId,homeCellId:'a',dataHomeRegion:'us-east-1',
      dataHomeAssignedAt:now,routingRevision:1,createdAt:now,updatedAt:now,revision:1,
      value:{schemaVersion:1,actorId:'owner',workId:'work',creatorId:'owner',uploadId,expiresAt,
        expected,requestHash:hash(['work','owner',expected]),assetId:'asset-'+identity,
        phase:'prepared',queueState:'pending',accounting:{state:'reserved',key:'upload-original:'+identity},
        object:{bucket:'a',key:'cells/a/creators/owner/uploads/'+uploadId,scope:'private',
          byteLength:42,contentType:'image/png',checksum:expected.checksum}}};
  };
  const expired=make('abandoned',now),fresh=make('fresh','2099-01-01T00:00:00.000Z');
  for(const row of [expired,fresh]) await seed(db,'hostRecords',row);
  const tick=async id=>{
    const reply=rust?await bootstrap(config,id,{'detail-type':'Scheduled Event',source:'aws.events',resources:['fixture-schedule']})
      :await worker({Records:[{messageId:id}]});
    assert.deepEqual(reply,{batchItemFailures:[]});
  };
  const protectedRows=[];
  if(rust){
    const issued=make('issued',now);
    issued.value.phase='issued';
    issued.value.provider={uploadId:'previously-issued'};
    const contradictory=make('contradictory',now);
    contradictory.value.completedObject={versionId:'accepted'};
    const foreign=make('foreign',now);
    foreign.homeCellId='other';
    const conflict=make('conflict',now);
    const key=conflict.value.accounting.key;
    const existing={...conflict,id:'storage-close-'+hash(['runtime-storage-closure','fixture','owner',key]),
      key,namespace:'runtime-storage-closure',value:{state:'pending',fingerprint:'different'}};
    protectedRows.push(issued,contradictory,foreign,conflict,existing);
    for(const row of protectedRows) await seed(db,'hostRecords',row);
  }
  await tick('close-upload');
  const saved=await read(db,'hostRecords',expired.id);
  assert.equal(saved.value.phase,'sealed');
  assert.equal(saved.value.queueState,'none');
  const at=saved.value.closingAt,key=expired.value.accounting.key;
  assert.equal(new Date(at).toISOString(),at);
  const proofId=hash([expired.id,'never-issued',at]);
  assert.deepEqual(saved.value.seal,{state:'sealed',proofId,closedAt:at});
  const id='storage-close-'+hash(['runtime-storage-closure','fixture','owner',key]);
  assert.equal(saved.value.closureIntentId,id);
  const closure=await read(db,'hostRecords',id);
  assert.deepEqual(closure.value,{state:'closed',input:{creatorId:'owner',operation:'upload.original',
    idempotencyKey:key,reservedBytes:42,proofId,observedAt:at},
    fingerprint:JSON.stringify(['owner','upload.original',key,42,proofId,at])});
  await tick('replay-closure');
  assert.deepEqual(await read(db,'hostRecords',expired.id),saved);
  assert.deepEqual(await read(db,'hostRecords',id),closure);
  assert.deepEqual(await read(db,'hostRecords',fresh.id),fresh);
  for(const row of protectedRows){
    assert.deepEqual(await read(db,'hostRecords',row.id),row);
    await db.remove({pk:'hostRecords#'+row.id,sk:'record'});
  }
  assert.equal(notices.length,0);
  // A write can win the race with the conditional fence, even after expiry.
  const scenarios=['missing','race','accepted','bad-seal','unavailable'];
  const rows=new Map();
  const home={instanceId:'fixture',homeCellId:'a',dataHomeRegion:'us-east-1',dataHomeAssignedAt:now,
    routingRevision:1,revision:1,createdAt:now,updatedAt:now};
  await seed(db,'creators',{...home,id:'owner',status:'active'});
  await seed(db,'works',{...home,id:'available',creatorId:'owner',status:'draft'});
  bytes=Buffer.alloc(42,7);
  checksum=digest(bytes);
  mime='application/octet-stream';
  current={source:'cells/a/creators/owner/uploads/accepted'};
  fences.clear();
  storageRestored=false;
  for(const name of scenarios){
    const row=make(name,now),v=row.value;
    v.phase='issued';
    if(name==='accepted') v.workId='available';
    v.expected.checksum=checksum;
    v.expected.mimeType=mime;
    v.requestHash=hash([v.workId,v.creatorId,v.expected]);
    Object.assign(v.object,{contentType:mime,checksum});
    const object={...v.object,bucket};
    v.provider={object,expiresAt:now,uploadId:Buffer.from(JSON.stringify(object)).toString('base64url')};
    rows.set(name,row);
    await seed(db,'hostRecords',row);
  }
  if(rust){
    // A migration pause must win before the first storage request.
    await seed(db,'moderationHolds',{...home,id:'hold',subjectId:'owner',reason:'migration:fixture',state:'active'});
    await tick('held');
    assert.equal(fences.size,0);
    for(const row of rows.values()) assert.deepEqual(await read(db,'hostRecords',row.id),row);
    await db.remove({pk:'moderationHolds#hold',sk:'record'});
  }
  await tick('resolve-issued');
  const outcomes=new Map();
  for(const [name,row] of rows){
    const saved=await read(db,'hostRecords',row.id),v=saved.value;
    outcomes.set(name,saved);
    const key=row.value.accounting.key;
    const receipt=await read(db,'hostRecords',hash(['fixture','runtime-usage-settlement','owner',key]));
    const closure=await read(db,'hostRecords','storage-close-'+hash(['runtime-storage-closure','fixture','owner',key]));
    if(name==='missing'){
      assert.equal(v.phase,'sealed',name);
      const marker=hash([bucket,v.object.key,42,checksum,mime,'private']);
      assert.equal(fences.get(name),marker);
      assert.equal(v.seal.proofId,hash([bucket,v.object.key,'fence-v1',marker]));
      assert.equal(v.seal.retainedFence.versionId,'fence-v1');
      assert.equal(closure.value.input.proofId,v.seal.proofId);
      assert.equal(closure.value.state,'closed');
      assert.equal(receipt,undefined);
    }else if(name==='race'||name==='accepted'){
      assert.equal(v.phase,name==='race'?'retained':'completed',name);
      assert.equal(v.completedObject.versionId,'v1');
      assert.equal(receipt.id,v.usageIntentId);
      assert.equal(receipt.value.input.storageBytesDelta,42);
      assert.equal(receipt.value.input.observedAt,now);
      assert.equal(receipt.value.state,'settled');
      assert.equal(closure,undefined);
      const asset=await read(db,'assets',v.assetId);
      if(name==='race'){
        assert.ok(fences.has(name));
        assert.equal(asset,undefined);
        assert.equal(v.queueState,'none');
      }else{
        const jobId='job-'+digest('a:asset-process:'+v.assetId+':v1').slice(0,32);
        const job=await read(db,'durableJobs',jobId);
        assert.equal(job.state,'completed');
        assert.equal(job.attempt,1);
        assert.equal(asset.status,'ready');
        if(rust) assert.equal(v.queueState,'queued');
        assert.equal(asset.uploadId,name);
        assert.equal((await read(db,'auditEvents','upload-audit-'+name)).subjectId,v.assetId);
        assert.equal((await read(db,'moderationEvidence','upload-evidence-'+name)).payload.checksum,checksum);
      }
    }else{
      assert.equal(v.phase,'closing',name);
      assert.equal(receipt,undefined);
      assert.equal(closure,undefined);
    }
  }
  await tick('replay-issued');
  for(const [name,row] of rows){
    const replay=await read(db,'hostRecords',row.id);
    if(name==='accepted'){
      const v=replay.value;
      assert.equal(v.queueState,'queued');
      assert.equal(v.jobId,'job-'+digest('a:asset-process:'+v.assetId+':v1').slice(0,32));
      assert.equal((await read(db,'durableJobs',v.jobId)).attempt,1);
      assert.equal(v.usageIntentId,outcomes.get(name).value.usageIntentId);
      assert.deepEqual(v.completedObject,outcomes.get(name).value.completedObject);
    }else assert.deepEqual(replay,outcomes.get(name));
    if(name==='bad-seal') await db.remove({pk:'hostRecords#'+row.id,sk:'record'});
  }
  storageRestored=true;
  await tick('storage-restored');
  const resumed=await read(db,'hostRecords',rows.get('unavailable').id);
  assert.equal(resumed.value.phase,'retained');
  assert.equal(resumed.value.completedObject.versionId,'v1');
  assert.equal(resumed.value.closingAt,outcomes.get('unavailable').value.closingAt);
  const charged=await read(db,'hostRecords',resumed.value.usageIntentId);
  assert.equal(charged.value.input.storageBytesDelta,42);
  assert.equal(charged.value.state,'settled');
  if(rust) assert.equal(notices.length,1);
  notices.length=0;
  writes.clear();
}

async function run(env,worker){
  const db=database();
  const results=[];
  writes.clear();
  try{
    await db.open();
    const config={...env,UBEEQ_RECORDS_TABLE:db.table};
    if(!rust) Object.assign(process.env,config);
    await compareClosure(db,config,worker);
    for(const c of rust?[...fixture.cases,...fixture.rustGuards]:fixture.cases){
      bytes=c.image?Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=','base64'):Buffer.from('local processing test');
      checksum=digest(bytes);
      mime=c.image?'image/png':'application/octet-stream';
      const id=c.replay??c.id,jobId=c.scheduled?'job-'+digest('a:asset-process:'+id+':v1').slice(0,32):'job-'+id;
      current={...c,db,jobId,source:'cells/a/creators/owner/originals/'+id};
      const usage='asset-processing:'+id+':v1';
      const home={revision:1,createdAt:now,updatedAt:now};
      const cellId=c.foreign?'other':'a';
      if(!c.replay){
        await seed(db,'assets',{...home,id,creatorId:'owner',instanceId:c.stolen?'foreign':'fixture',homeCellId:cellId,
          dataHomeRegion:'us-east-1',routingRevision:1,dataHomeAssignedAt:now,status:c.status??'pending',
          objectVersion:'v1',mimeType:mime,checksum,storage:{bucket,key:current.source,contentType:mime,
            versionId:'v1',scope:'private',checksum,byteLength:bytes.length}});
        if(c.scheduled){
          await seed(db,'hostRecords',{...home,id:'upload',namespace:'runtime-upload',homeCellId:'a',instanceId:'fixture',
            scopeId:'owner',key:'upload',value:{creatorId:'owner',uploadId:'upload',assetId:id,phase:'completed',
              queueState:'pending',completedObject:{versionId:'v1'},correlationId:'trace'}});
        }else await seed(db,'durableJobs',{...home,id:jobId,cellId,type:'asset.process',payload:{assetId:id},idempotencyKey:usage,
          state:'queued',attempt:0,maxAttempts:c.attempts??3,availableAt:now,correlationId:'trace',requestCorrelationId:'trace',
          ...(c.expired?{state:'leased',attempt:1,leaseExpiresAt:now,correlationId:'previous'}:{})});
      }else if(c.resume){
        await seed(db,'durableJobs',{...await read(db,'durableJobs',jobId),availableAt:now});
      }
      let event={Records:[{messageId:c.id,eventSource:'aws:sqs',eventSourceARN:c.wrongQueue?'other':queue,
        body:c.malformed?'{':JSON.stringify({cellId,type:'asset.process',id:jobId})}]};
      if(c.scheduled){
        const tick={'detail-type':'Scheduled Event',source:'aws.events'};
        await bootstrap(config,'wrong-schedule',{...tick,resources:['foreign']});
        assert.equal(await read(db,'durableJobs',jobId),undefined);
        event={...tick,resources:['fixture-schedule']};
      }
      if(c.mixed) event.Records.unshift({...event.Records[0],messageId:'bad',body:{invalid:true}});
      const reply=await (rust?bootstrap(config,c.id,event):worker(event));
      if(c.scheduled){
        const upload=await read(db,'hostRecords','upload');
        assert.equal(upload.value.queueState,'queued');
        assert.equal(upload.value.jobId,jobId);
        assert.deepEqual(notices,[{cellId:'a',id:jobId,type:'asset.process'}]);
      }
      const job=await read(db,'durableJobs',jobId),asset=await read(db,'assets',id);
      const host=namespace=>read(db,'hostRecords',digest(JSON.stringify(['fixture',namespace,'owner',usage])));
      const reservation=await host('runtime-processing-reservation'), settlement=await host('runtime-usage-settlement');
      const journal=await read(db,'hostRecords','processed-outputs-'+digest(JSON.stringify(['fixture','a','owner',usage])));
      const physicalKey='physical-object:owned-object-'+digest(JSON.stringify(['fixture','a','owner','asset.rendition',usage]))+'-0';
      const storageReceipt=await read(db,'hostRecords',digest(JSON.stringify(['fixture','runtime-usage-settlement','owner',physicalKey])));
      const rows=await db.evidence();
      const evidence=repo=>rows.filter(row=>row.repository===repo).map(row=>row.value)
        .filter(v=>v.subjectId===id||v.idempotencyKey===usage);
      const audit=evidence('auditEvents'),meter=evidence('usageEvents'),moderation=evidence('moderationEvidence');
      const rejected=c.foreign||c.malformed||c.wrongQueue||c.stolen;
      const terminal=c.final||c.corrupt&&c.attempts===1;
      const failed=c.expire||(c.corrupt&&(!terminal||!rust))||(rust&&rejected);
      assert.deepEqual(reply,{batchItemFailures:c.mixed?[{itemIdentifier:'bad'}]:failed?[{itemIdentifier:c.id}]:[]},c.id);
      assert.equal(job.state,c.expire?'leased':rejected?'queued':terminal?'dead_lettered':c.corrupt?'retry_scheduled':'completed',c.id);
      assert.equal(job.requestCorrelationId,'trace');
      assert.equal(job.attempt,rejected?0:c.expired||c.resume?2:1);
      assert.equal(asset.status,c.expire?'processing':rejected?'pending':terminal?'failed':c.corrupt?'processing':'ready');
      const produced=!c.expire&&!c.final&&!rejected&&!c.corrupt&&id!=='ready';
      assert.equal(meter.length,produced?1:0);
      assert.equal(moderation.length,produced?1:0);
      assert.equal(audit.filter(v=>v.action==='asset.processing_completed').length,produced?1:0);
      assert.equal(audit.filter(v=>v.action==='asset.processing_failed').length,c.final||c.corrupt||c.resume?1:0);
      assert.equal(reservation?.value.state,rejected?undefined:(c.expire||job.state==='retry_scheduled')?'pending':'recorded');
      assert.equal(settlement?.value.state,rejected||(c.expire||job.state==='retry_scheduled')?undefined:'settled');
      if(settlement) assert.equal(settlement.value.input.processingCreditsUsed,terminal?0:1);
      assert.equal(Boolean(journal),Boolean(produced||c.expire||c.final));
      assert.equal(Boolean(storageReceipt),Boolean(produced||c.expire||c.final));
      if(c.final||c.expire){
        assert.equal(storageReceipt.value.input.storageBytesDelta,bytes.length);
        assert.equal(journal.value.objects[journal.value.plan.primary].versionId,'v2');
      }
      if(c.image) assert.equal(moderation[0].payload.width,1);
      if(produced){
        assert.equal(meter[0].quantity,1);
        assert.equal(meter[0].accountId,'owner');
        assert.equal(asset.storage.versionId,'v2');
        assert.equal(asset.storage.checksum,checksum);
        assert.equal(asset.originalStorage.versionId,'v1');
        assert.ok(writes.has(asset.storage.key));
        assert.equal(storageReceipt.value.input.storageBytesDelta,bytes.length);
        assert.equal(storageReceipt.value.input.observedAt,asset.storage.writtenAt);
        assert.deepEqual(journal.value.objects[journal.value.plan.primary],asset.storage);
      }
      const {createdAt,updatedAt,...stableAsset}=asset;
      const {leaseExpiresAt,...intent}=reservation?.value??{};
      if(reservation) assert.ok(Number.isFinite(Date.parse(leaseExpiresAt)));
      results.push({id:c.id,asset:stableAsset,intent,settlement:settlement?.value,physical:storageReceipt?.value,
        plan:journal?.value,moderation:moderation[0]?.payload,state:job.state,attempt:job.attempt,error:job.lastError?.code});
    }
    return results;
  }finally{await db.close();}
}
const timer=setTimeout(()=>reject(Error('Worker timeout')),120000);
try{
  const s3=await listen(storage);
  const secure=await listen(storage,handler=>secureServer({key:readFileSync(process.argv[3]),
    cert:readFileSync(process.env.NODE_EXTRA_CA_CERTS)},handler));
  const sqs=await listen((req,res,raw)=>{
    if(rust) notices.push(JSON.parse(JSON.parse(raw).MessageBody));
    assert.equal(req.headers['x-amz-target'],'AmazonSQS.SendMessage');
    res.setHeader('content-type','application/x-amz-json-1.0');
    res.end(JSON.stringify({MessageId:'local'}));
  });
  for(const name of Object.keys(process.env)) if(/^(AWS_|UBEEQ_|(https?|all)_proxy)/i.test(name)) delete process.env[name];
  const {credentials,region,endpoint,close}=database();
  await close();
  const env={AWS_ACCESS_KEY_ID:credentials.accessKeyId,AWS_SECRET_ACCESS_KEY:credentials.secretAccessKey,
    AWS_CONFIG_FILE:'/dev/null',AWS_SHARED_CREDENTIALS_FILE:'/dev/null',AWS_EC2_METADATA_DISABLED:'true',
    AWS_REGION:region,AWS_ENDPOINT_URL_DYNAMODB:endpoint.origin,AWS_ENDPOINT_URL_S3:'https://'+secure,
    AWS_ENDPOINT_URL_SQS:'http://'+sqs,AWS_MAX_ATTEMPTS:'1',UBEEQ_INSTANCE_ID:'fixture',
    UBEEQ_PUBLIC_BASE_URL:'https://fixture.example.test',UBEEQ_CELL_ID:'a',UBEEQ_CELL_REGION:region,
    UBEEQ_SOURCE_BUCKET:bucket,UBEEQ_JOBS_QUEUE_ARN:queue,UBEEQ_RECOVERY_SCHEDULE_ARN:'fixture-schedule',
    UBEEQ_JOBS_QUEUE_URL:'http://'+sqs+'/000000000000/fixture',UBEEQ_USER_POOL_ID:'local',UBEEQ_USER_POOL_CLIENT_ID:'local',
    UBEEQ_CREDENTIAL_SECRET_PREFIX:'fixture'};
  const {worker}=await import('../apps/reference-api/dist/lambda.js');
  const expected=await Promise.race([run(env,worker),promise]);
  rust=true;
  env.AWS_ENDPOINT_URL_S3='http://'+s3;
  const actual=await Promise.race([run(env,worker),promise]);
  expected.forEach((row,i)=>assert.deepEqual(actual[i],row));
  console.log(expected.length+' shared processing cases, issued and unissued upload recovery, and '+fixture.rustGuards.length+' additional Rust cases passed.');
}finally{
  clearTimeout(timer);
  for(const server of servers){server.closeAllConnections();server.close();}
}
