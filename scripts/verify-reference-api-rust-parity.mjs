// Real reference API entry points and DynamoDB Local. The Lambda runtime and identity provider use loopback traffic.
import assert from 'node:assert/strict';
import {execFileSync,spawn} from 'node:child_process';
import {createHash,generateKeyPairSync,sign} from 'node:crypto';
import {once} from 'node:events';
import {createRequire} from 'node:module';
import {readFileSync} from 'node:fs';
import {createServer} from 'node:http';
import {fileURLToPath} from 'node:url';
import {migrationTable} from '../adapters/aws/scripts/migration-fixture.mjs';


import {preloadKeys} from '../adapters/aws/scripts/reference-api-fixture.mjs';
const root=fileURLToPath(new URL('../',import.meta.url));
const fixture=JSON.parse(readFileSync(new URL('../migration/reference-api-parity.json',import.meta.url)));
assert.deepEqual(fixture.node,{source:'apps/reference-api/src/lambda.ts',export:'handler'});
assert.equal(fixture.rust.manifest,'deployments/aws-serverless/migration-control-rust/Cargo.toml');
for(const [name,hash] of Object.entries(fixture.helpers)){
  const bytes=readFileSync(new URL('../adapters/aws/scripts/'+name,import.meta.url));
  assert.equal(createHash('sha256').update(bytes).digest('hex'),hash);
}
function compile(...args){
  const build=execFileSync('cargo',['+1.100.0',...args,'--locked','--offline','--features','worker',
  '--manifest-path',fixture.rust.manifest,'--bin','reference-api','--message-format=json'],
  {cwd:root,encoding:'utf8',maxBuffer:32*1024*1024});
  return build.trim().split('\n').map(line=>JSON.parse(line)).find(row=>row.target?.name==='reference-api'&&row.executable).executable;
}
const binary=compile('test','--no-run'),production=compile('build');
const servers=[];
const {promise,reject}=Promise.withResolvers();
async function listen(handler) {
  const server=createServer(async (req,res)=>{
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


const {createCreatorExport,validateCreatorExport}=await import('@ubeeq/portability');
const {privateKey,publicKey}=generateKeyPairSync('rsa',{modulusLength:2048});
const jwks={keys:[{...publicKey.export({format:'jwk'}),kid:'fixture',use:'sig',alg:'RS256'}]};
const encode=value=>Buffer.from(JSON.stringify(value)).toString('base64url');
const pool='us-east-1_Fixture',client='fixture';
const tokens=new Map();
for(const username of ['owner','customer','other','bad']){
  const time=Math.floor(Date.now()/1000),scope=username==='customer'?'customer_account':'creator_operator';
  const payload={iss:'https://cognito-idp.us-east-1.amazonaws.com/'+pool,token_use:'access',username,
    client_id:username==='bad'?'another':client,sub:'sub-'+username,iat:time,exp:time+3600,'custom:account_scope':scope};
  const signed=encode({alg:'RS256',kid:'fixture'})+'.'+encode(payload);
  tokens.set(username,{payload,token:signed+'.'+sign('RSA-SHA256',Buffer.from(signed),privateKey).toString('base64url')});
}
function identity(req,res,raw){
  const operation=req.headers['x-amz-target']?.split('.').pop();
  res.setHeader('content-type','application/x-amz-json-1.1');
  if(operation==='InitiateAuth'){
    const input=JSON.parse(raw);
    assert.equal(input.AuthFlow,'USER_PASSWORD_AUTH');
    const name=input.AuthParameters.USERNAME.split('@')[0];
    if(name==='challenge') return res.end(JSON.stringify({ChallengeName:'SMS_MFA'}));
    if(name==='invalid'||name==='outage') return res.writeHead(name==='invalid'?400:503)
      .end(JSON.stringify({__type:name==='invalid'?'NotAuthorizedException':'InternalErrorException'}));
    return res.end(JSON.stringify({AuthenticationResult:{AccessToken:tokens.get('owner').token}}));
  }
  if(operation==='AdminGetUser'){
    assert.equal(JSON.parse(raw).Username,'owner');
    assert.ok(req.headers.authorization);
    return res.end(JSON.stringify({Username:'owner',Enabled:true,UserStatus:'CONFIRMED',
      UserAttributes:[{Name:'sub',Value:'sub-owner'},{Name:'custom:account_scope',Value:'creator_operator'}]}));
  }
  assert.ok(['GetUser','GlobalSignOut'].includes(operation),operation);
  const {AccessToken}=JSON.parse(raw);
  const {payload}=Array.from(tokens.values()).find(item=>item.token===AccessToken);
  assert.notEqual(payload.username,'bad');
  res.setHeader('content-type','application/x-amz-json-1.1');
  res.end(JSON.stringify(operation==='GetUser'?{Username:payload.username,UserAttributes:[
    {Name:'sub',Value:payload.sub},{Name:'custom:account_scope',Value:payload['custom:account_scope']}]}:{}));
}
const bootstrap=new Map();
let child;
let queued=[];
function queues(req,res,raw){
  assert.equal(req.headers['x-amz-target'],'AmazonSQS.SendMessage');
  const message=JSON.parse(JSON.parse(raw).MessageBody);
  assert.equal(message.cellId,'a');
  assert.equal(message.type,'asset.process');
  queued.push(message.id);
  if(queued.length===1) return res.destroy();
  res.setHeader('content-type','application/x-amz-json-1.0');
  res.end(JSON.stringify({MessageId:'local'}));
}
let expiredKey,marker;
function storage(req,res){
  assert.equal(req.method,'HEAD');
  assert.match(req.url,/^\/fixture-bucket\/cells\/a\/creators\/creator-[a-f0-9]+\/uploads\/[a-f0-9]+/);
  if(expiredKey && req.url.includes(expiredKey)){
    return res.writeHead(200,{'x-amz-version-id':'seal-v1','x-amz-meta-ubeeq-upload-seal':marker,
      'x-amz-checksum-sha256':createHash('sha256').digest('base64'),'x-amz-meta-scope':'private',
      'content-type':'application/octet-stream','content-length':'0','last-modified':'Thu, 01 Jan 2026 00:00:00 GMT'}).end();
  }
  res.writeHead(200,{'x-amz-version-id':'source-v1','x-amz-meta-checksum':createHash('sha256').update('abc').digest('hex'),
    'x-amz-checksum-sha256':createHash('sha256').update('abc').digest('base64'),'x-amz-meta-scope':'private',
    'x-amz-meta-bytelength':'3','content-type':'image/png','content-length':'3','last-modified':'Thu, 01 Jan 2026 00:00:00 GMT'}).end();
}
// The opt-in single-operator extension is Rust-only. Exercise separately so
// the default reference deployment still has to deny these routes.
function operatorActions(){
  const read=(id,path,status=200,user='owner')=>{
    const [route,query]=path.split('?');
    return {id,path:'/v1/operations/'+route,query,method:'GET',status,user};
  };
  const write=(id,path,status,body,user='owner')=>({...read(id,path,status,user),method:'POST',
    body,idempotencyKey:'moderation-operation'});
  const held={subjectType:'creator',subjectId:'author',reason:'fixture'};
  const action={subjectId:'author'};
  const assigned={state:'assigned',assigneeId:'reviewer'};
  return [
    read('no-session','jobs',401,null),read('not-operator','jobs',403,'other'),read('operator-jobs','jobs'),
    write('hold-denied','holds',403,held,'other'),write('hold-created','holds',201,held),
    write('hold-replay','holds',200,held),write('hold-conflict','holds',409,{...held,subjectId:'other'}),
    read('hold-list','holds'),write('hold-foreign-release','holds/$hold/release',403,{},'other'),
    write('hold-release','holds/$hold/release',200,{}),write('hold-repeat-release','holds/$hold/release',200,{}),
    write('hold-no-reactivation','holds',200,held),write('case-create','review-cases',201,action),
    write('case-replay','review-cases',200,action),write('case-conflict','review-cases',409,{subjectId:'other'}),
    write('case-foreign','review-cases/$review',403,assigned,'other'),
    write('case-invalid','review-cases/$review',400,{state:'active'}),
    write('case-assign','review-cases/$review',200,assigned),write('case-repeat','review-cases/$review',200,assigned),
    read('case-list','review-cases'),read('moderation-audit','audit-events'),
    read('operator-usage','usage-events'),read('operator-evidence','moderation-evidence'),
    read('operator-routes','regional/routes'),read('operator-migrations','regional/migrations'),
    ...['resume','rollback','retire'].map(action=>write('no-'+action,'regional/migrations/example/'+action,503,{})),
    write('job-unavailable','jobs/run-next',403,{},'other'),
    write('job-bad-worker','jobs/run-next',400,{workerId:'x'.repeat(201)}),
    write('job-empty','jobs/run-next',200,{workerId:'empty'}),
    write('job-foreign','jobs/broken/recover',403,{},'other'),
    write('job-wrong-cell','jobs/foreign/cancel',404,{}),
    write('job-recover','jobs/broken/recover',200,{}),
    write('job-already-recovered','jobs/broken/recover',409,{}),
    read('job-visible','jobs?state=queued'),
    write('job-no-cancel','jobs/broken/cancel',403,{},'other'),
    write('job-cancel','jobs/broken/cancel',204,{reason:'withdrawn'}),
    write('job-cancelled','jobs/broken/cancel',204,{reason:'changed'}),
    read('job-audit','audit-events'),
    write('claim-revoked','holds',403,held),read('revoked-audit','audit-events',403),
  ];
}
const timer=setTimeout(()=>reject(Error('API fixture timeout')),120000);
async function run(rust,env,handler,regional=false){
  const packaged=rust==='production';
  const operator=rust==='operator';
  const selected=fixture.cases.filter(c=>Boolean(c.regional)===regional);
  const cases=operator?operatorActions():packaged?selected.filter(c=>!c.user&&c.method==='GET'):selected;
  const directory=regional||operator?migrationTable(process.env.TEST_DYNAMODB_ENDPOINT):undefined;
  const receipts=new Map();
  const db=migrationTable(process.env.TEST_DYNAMODB_ENDPOINT,{regional:true});
  queued=[];
  const results=[];
  const digest=v=>createHash('sha256').update(JSON.stringify(v)).digest('hex');
  const ids={};
  const event=c=>({rawPath:c.path.replace(/\$(\w+)/g,(_,key)=>ids[key]??'absent'),rawQueryString:(c.query??'').replace('$cursor',ids.cursor??'absent'),
    headers:{'x-request-id':c.id,...(c.idempotencyKey?{'idempotency-key':c.idempotencyKey}:{}),
      ...(c.user?{authorization:'Bearer '+tokens.get(c.user).token}:{})},
    requestContext:{http:{method:c.method}},...(c.body?{body:JSON.stringify(c.body,(_,v)=>typeof v==='string'&&v.startsWith('$')?ids[v.slice(1)]:v)}:{})});
  // Exercise both entry points against the same persisted recovery states.
  let issued, snapshot;
  // A ready public rendition lets us test actual publication and delivery
  // without contacting a processor or reading object bytes.
  const workId='imported-work';
  let ready,home,holdRevision=0;
  const seed=async (repository,value)=>{
    const {id,revision}=value;
    await db.put({pk:repository+'#'+id,sk:'record',repository,id,revision,value});
  };
  async function publicationState(c){
    if(packaged){
      // Anonymous bootstrap tests have no sign-in or write stage. Seed only
      // the records observed by the equivalent public request in Node.
      for(const entry of bootstrap.get(c.id)??[]) await db.put(entry);
      return;
    }
    if(c.id==='publish-foreign'){
      const work=(await db.get('works#'+workId,'record')).value;
      const {instanceId,creatorId,homeCellId,dataHomeRegion,dataHomeAssignedAt,routingRevision}=work;
      assert.equal(creatorId,ids.creator);
      home={instanceId,homeCellId,dataHomeRegion,dataHomeAssignedAt,routingRevision};
      const checksum='a'.repeat(64),versionId='public-v1',at='2026-01-01T00:00:00.000Z';
      ready={...home,id:'ready',workId,creatorId,status:'ready',mimeType:'image/png',byteLength:3,
        objectVersion:versionId,checksum,revision:1,createdAt:at,updatedAt:at,
        storage:{bucket:'fixture-bucket',key:'cells/a/creators/'+creatorId+'/public/ready.png',
          scope:'public',versionId,checksum,byteLength:3}};
      await seed('assets',ready);
      receipts.set('draft',work);
    }
    if(c.hold){
      const at='2026-01-01T00:00:00.000Z';
      await seed('moderationHolds',{...home,id:'review',subjectType:'asset',subjectId:ready.id,
        reason:'fixture',state:c.hold,revision:++holdRevision,createdAt:at,updatedAt:at});
    }
    if(!rust&&c.path==='/v1/public/works/'+workId){
      const keys=['creators#'+ids.creator,'works#'+workId,'assets#ready','moderationHolds#review',
        'publications#'+receipts.get('published').publication.id];
      bootstrap.set(c.id,await Promise.all(keys.map(key=>db.get(key,'record'))));
    }
  }
  // The optional routing directory has its own table and a separate item
  // namespace. Never dispatch an actual migration from the reference cell.
  const homeRoute={homeCellId:'a',homeRegion:env.AWS_REGION,endpoint:'https://a.example.test',routingRevision:1};
  const observedAt='2026-01-01T00:00:00.000Z';
  async function regionalState(c){
    if(c.id!=='directory-first') return;
    for(const [id,creatorId] of [['first',ids.creator],['foreign','other-scope'],['last',ids.creator]]){
      const checkpoint={id,creatorId,source:homeRoute,
        destination:{cellId:'b',region:'us-east-2',endpoint:'https://b.example.test'},
        state:'requested',createdAt:observedAt,updatedAt:observedAt};
      await directory.put({pk:'migration',sk:id,creatorId,updatedAt:observedAt,checkpoint});
    }
  }
  async function prepare(c){
    if(c.id==='job-foreign'){
      const common={revision:1,createdAt:observedAt,updatedAt:observedAt};
      await seed('assets',{...common,id:'source',instanceId:'fixture',homeCellId:'a',creatorId:'author',
        status:'failed',objectVersion:'version',dataHomeRegion:env.AWS_REGION,routingRevision:1,dataHomeAssignedAt:observedAt});
      for(const [id,cellId] of [['broken','a'],['foreign','b']]){
        await seed('durableJobs',{...common,id,cellId,type:'asset.process',payload:{assetId:'source'},
          state:'dead_lettered',availableAt:observedAt,leaseExpiresAt:observedAt,attempts:2});
      }
    }
    if(c.id==='claim-revoked'){
      const claim=await db.get('instanceOperators#fixture','record');
      await db.put({...claim,revision:2,value:{...claim.value,actorId:'other',revision:2}});
    }
    if(regional) await regionalState(c);
    await publicationState(c);
    if(c.id==='content-completed'||c.id==='content-direct'){
      const key='hostRecords#upload-'+digest(['fixture','runtime-upload',ids.upload]);
      receipts.set('content',{key,record:await db.get(key,'record'),notifications:queued.length});
    }
    if(c.id==='expired-retry'){
      const record=await db.get('hostRecords#upload-'+digest(['fixture','runtime-upload',ids.upload]),'record');
      const v=record.value.value;
      v.expiresAt=v.provider.expiresAt='2025-01-01T00:00:00.000Z';
      const o=v.provider.object;
      expiredKey=o.key;
      marker=digest([o.bucket,o.key,o.byteLength,o.checksum,o.contentType,o.scope]);
      await db.put(record);
    }
    if(!c.uploadState) return;
    const pk='hostRecords#upload-'+digest(['fixture','runtime-upload',ids.upload]);
    issued=await db.get(pk,'record');
    snapshot=structuredClone(issued);
    const intent=snapshot.value.value;
    assert.equal(intent.phase,'issued');
    if(c.uploadState==='legacy') delete intent.accounting;
    else {
      intent.phase=c.uploadState;
      intent.queueState='none';
      intent.closingAt='2025-01-01T00:00:00.000Z';
      if(c.uploadState==='sealed') intent.seal={state:'sealed',proofId:'fence',closedAt:intent.closingAt};
      else intent.completedObject={...intent.provider.object,versionId:'retained-v1',writtenAt:intent.closingAt};
    }
    await db.put(snapshot);
  }
  async function capture(c,res){
    assert.equal(res.statusCode,c.status,c.id);
    const value=res.body?JSON.parse(res.body):null;
    if(c.id==='expired-retry'||c.id==='expired-replay'){
      assert.equal(value.error.code,'upload_closed');
      const saved=await db.get('hostRecords#upload-'+digest(['fixture','runtime-upload',ids.upload]),'record');
      assert.equal(saved.value.value.seal.retainedFence.versionId,'seal-v1');
      assert.equal(queued.length,0);
      if(c.id==='expired-retry') receipts.set('sealed',saved);
      else assert.deepEqual(saved,receipts.get('sealed'));
    }
    if(c.uploadState){
      assert.equal(value.error.code,c.errorCode,c.id);
      assert.deepEqual(await db.get(snapshot.pk,snapshot.sk),snapshot,c.id);
      assert.equal(queued.length,0);
      await db.put(issued);
    }
    if(value?.token){
      assert.equal(value.token,tokens.get('owner').token);
      assert.equal(Date.parse(value.expiresAt),tokens.get('owner').payload.exp*1000);
      value.token='<verified>';
    }
    for(const key of ['creator','work','collection']) if(value?.[key]?.id) ids[key]=value[key].id;
    if(operator){
      const stored=async (repo,id)=>(await db.get(repo+'#'+id,'record'))?.value;
      if(c.id==='operator-usage') assert.deepEqual(value.events,[]);
      if(c.id==='operator-evidence') assert.deepEqual(value.evidence,[]);
      if(c.id==='operator-routes'){
        assert.deepEqual(value.routes.map(route=>route.creatorId),['directory']);
        assert.equal(res.headers['cache-control'],'private, no-store');
      }
      if(c.id==='operator-migrations') assert.deepEqual(value.migrations,[]);
      if(c.id.startsWith('no-') && c.status===503) assert.equal(value.error.code,'migration_worker_unavailable');
      if(c.id==='job-empty') assert.equal(queued.length,0);
      if(c.id==='job-wrong-cell'||c.id==='job-foreign'){
        assert.equal((await stored('durableJobs','foreign')).state,'dead_lettered');
        assert.equal((await stored('durableJobs','broken')).revision,1);
        assert.equal((await stored('assets','source')).status,'failed');
        assert.deepEqual(queued,[]);
      }
      if(c.id==='job-recover'){
        const recovered=await stored('durableJobs','broken');
        assert.equal(recovered.state,'queued');
        assert.equal(recovered.revision,2);
        assert.ok(!('leaseExpiresAt' in recovered));
        assert.equal(value.job.id,'broken');
        assert.equal(value.job.state,'queued');
        assert.deepEqual(queued,['broken']);
        const pending=await stored('assets','source');
        assert.equal(pending.status,'pending');
        assert.equal(pending.revision,2);
        assert.match(pending.processingUsageKey,/^asset-processing:source:version:recovery:/);
        receipts.set('recovered',recovered);
        receipts.set('pending',pending);
      }
      if(['job-already-recovered','job-visible','job-no-cancel'].includes(c.id)){
        assert.deepEqual(await stored('durableJobs','broken'),receipts.get('recovered'));
        assert.deepEqual(await stored('assets','source'),receipts.get('pending'));
        assert.deepEqual(queued,['broken']);
      }
      if(c.id==='job-visible') assert.deepEqual(value.jobs.map(job=>job.id),['broken']);
      if(c.id==='job-cancel'){
        const cancelled=await stored('durableJobs','broken');
        assert.equal(cancelled.state,'cancelled');
        assert.equal(cancelled.revision,3);
        assert.deepEqual(cancelled.lastError,{code:'cancelled',message:'withdrawn'});
        receipts.set('cancelled',cancelled);
      }
      if(c.id==='job-cancelled'){
        assert.deepEqual(await stored('durableJobs','broken'),receipts.get('cancelled'));
        assert.deepEqual(await stored('assets','source'),receipts.get('pending'));
        assert.deepEqual(queued,['broken']);
      }
      if(c.id==='job-audit'){
        const events=value.events.filter(e=>e.subjectId==='broken');
        assert.deepEqual(events.map(e=>e.action).sort(),['job.cancelled','job.recovered']);
        for(const entry of events){
          assert.equal(entry.actorId,'owner');
          assert.equal(entry.homeCellId,'a');
          assert.equal(entry.dataHomeAssignedAt,observedAt);
          assert.deepEqual(await stored('auditEvents',entry.id),entry);
        }
      }
      if(c.id==='hold-created'){
        ids.hold=value.hold.id;
        assert.equal(value.hold.subjectId,'author');
        assert.equal(value.hold.state,'active');
        assert.equal(value.hold.revision,1);
        receipts.set('hold',value.hold);
      }
      if(c.id==='hold-release'){
        assert.equal(value.hold.id,ids.hold);
        assert.equal(value.hold.state,'released');
        assert.equal(value.hold.revision,2);
        receipts.set('hold',value.hold);
      }
      if(ids.hold){
        assert.deepEqual(await stored('moderationHolds',ids.hold),receipts.get('hold'));
        if(value?.hold) assert.deepEqual(value.hold,receipts.get('hold'));
      }
      if(c.id==='hold-list') assert.deepEqual(value.holds,[receipts.get('hold')]);
      if(c.id==='case-create'){
        ids.review=value.reviewCase.id;
        assert.equal(value.reviewCase.state,'open');
        assert.equal(value.reviewCase.revision,1);
        receipts.set('review',value.reviewCase);
      }
      if(c.id==='case-assign'){
        assert.equal(value.reviewCase.id,ids.review);
        assert.equal(value.reviewCase.assigneeId,'reviewer');
        assert.equal(value.reviewCase.state,'assigned');
        assert.equal(value.reviewCase.revision,2);
        receipts.set('review',value.reviewCase);
      }
      if(ids.review){
        assert.deepEqual(await stored('reviewCases',ids.review),receipts.get('review'));
        if(value?.reviewCase) assert.deepEqual(value.reviewCase,receipts.get('review'));
      }
      if(c.id==='case-list') assert.deepEqual(value.reviewCases,[receipts.get('review')]);
      if(c.id==='moderation-audit'){
        assert.deepEqual(value.events.map(e=>e.action).sort(),[
          'moderation.hold_created','moderation.hold_released','moderation.review_case_opened','moderation.review_case_updated']);
        for(const entry of value.events){
          assert.equal(entry.actorId,'owner');
          assert.equal(entry.subjectId,'author');
          assert.deepEqual(await stored('auditEvents',entry.id),entry);
        }
      }
      if(c.status===403) assert.equal(value.error.code,'operator_authorization_denied');
    }
    if(c.id==='content-completed'||c.id==='content-direct'){
      const {key,record,notifications}=receipts.get('content');
      assert.deepEqual(await db.get(key,'record'),record);
      assert.equal(queued.length,notifications);
      if(c.id==='content-completed') assert.equal(value,null);
      else assert.equal(value.error.code,'direct_upload_required');
    }
    if(c.id==='collection-delete'){
      assert.equal(value.collection.status,'deleted');
      assert.equal(value.collection.permissions.canEdit,false);
      assert.equal(value.collection.revision,4);
      assert.ok(value.collection.deletedAt);
    }
    if(c.id==='collections-after-delete') assert.deepEqual(value.collections,[]);
    if(c.id==='regional-read'){
      assert.deepEqual(value.route,{creatorId:'directory',...homeRoute,state:'active'});
    }
    if(c.id==='regional-local'){
      assert.equal(res.headers.location,'https://a.example.test/v1/works?item=1&kind=post');
      assert.equal(res.headers['cache-control'],'no-store');
      assert.equal(value,null);
    }
    if(c.id==='regional-double-slash'||c.id==='regional-external') assert.equal(res.headers.location,undefined);
    if(c.id==='directory-read-only') assert.equal(value.error.code,'migration_worker_unavailable');
    if(c.id==='directory-create') assert.ok(ids.creator);
    if(regional&&value?.migrations){
      const expected={
        'directory-empty':[],'directory-first':['first'],'directory-middle':[],
        'directory-last':['last'],'directory-all':['first','last'],'directory-spoofed-creator':['first','last']
      }[c.id];
      assert.deepEqual(value.migrations.map(m=>m.id),expected,c.id);
      for(const m of value.migrations) assert.equal(m.creatorId,ids.creator);
      // The DynamoDB page is bounded before applying the Creator filter.
      // An empty intermediate page must still point to the next page.
      if(c.id==='directory-first'||c.id==='directory-middle'){
        ids.cursor=value.nextCursor;
        const anchor=JSON.parse(Buffer.from(ids.cursor,'base64url').toString());
        assert.deepEqual(anchor,{pk:'migration',sk:c.id==='directory-first'?'first':'foreign'});
        value.nextCursor=anchor;
      }else assert.equal(value.nextCursor,undefined);
    }
    if(c.id==='export'){
      const {requestId,...manifest}=value;
      ids.manifest=manifest;
      validateCreatorExport(manifest);
      const {schemaVersion,secretsExcluded,exclusions,checksum,...data}=manifest;
      const clean=JSON.parse(JSON.stringify(data,(key,v)=>Array.isArray(v)?[]:
        ['createdAt','updatedAt','dataHomeAssignedAt','exportedAt'].includes(key)?'2025-01-01T00:00:00.000Z':v));
      clean.works=[{...clean.creator,id:'imported-work',creatorId:clean.creator.id,title:'Imported',status:'draft'}];
      ids.fresh=createCreatorExport(clean);
      validateCreatorExport(ids.fresh);
    }
    if(!packaged&&(c.path.startsWith('/v1/works/'+workId+'/publications'))){
      const suffix=digest(['fixture',ids.creator,workId,'release-1']);
      const saved=async key=>(await db.get(key,'record'))?.value;
      const intent=await saved('publicationIntents#publication-request-'+suffix);
      const publication=await saved('publications#publication-'+suffix);
      const work=await saved('works#'+workId);
      if(c.id==='publish-foreign'||c.id==='publish-held'){
        if(c.hold) assert.equal(value.error.code,'admission_blocked');
        assert.equal(intent,undefined);
        assert.equal(publication,undefined);
        assert.deepEqual(work,receipts.get('draft'));
      }else{
        if(c.id==='publish-live'){
          assert.equal(value.idempotent,false);
          assert.equal(intent.idempotencyKey,c.idempotencyKey);
          assert.equal(publication.destination,'native');
          assert.equal(publication.status,'live');
          assert.equal(work.status,'ready');
          assert.equal(work.revision,receipts.get('draft').revision+1);
          receipts.set('published',{intent,publication,work});
        }
        if(c.id==='withdraw-live'){
          const previous=receipts.get('published').publication;
          assert.equal(publication.id,previous.id);
          assert.equal(publication.status,'removed');
          assert.equal(publication.revision,previous.revision+1);
          receipts.set('removed',publication);
        }
        if(c.id==='publish-conflict') assert.equal(value.error.code,'idempotency_conflict');
        const before=receipts.get('published');
        assert.deepEqual(intent,before.intent);
        assert.deepEqual(work,before.work);
        assert.deepEqual(publication,receipts.get('removed')??before.publication);
        if(c.method==='POST'&&c.status<300){
          assert.equal(value.idempotent,c.status===200);
          assert.deepEqual(value.intent,intent);
          assert.deepEqual(value.work,work);
          assert.deepEqual(value.publication,publication);
        }
      }
    }
    if(c.path==='/v1/public/works/'+workId){
      assert.equal(res.headers['cache-control'],'private, no-store');
      if(c.status===200){
        assert.equal(value.work.id,workId);
        assert.equal(value.publications.length,1);
        assert.equal(value.publications[0].status,'live');
        assert.equal(value.assets.length,1);
        const {delivery,deliveryMimeType,storage}=value.assets[0];
        assert.equal(deliveryMimeType,'image/png');
        const url=new URL(delivery.url),seconds=Number(url.searchParams.get('X-Amz-Expires'));
        assert.equal(url.origin,env.AWS_ENDPOINT_URL_S3);
        assert.equal(url.pathname,'/fixture-bucket/'+storage.key);
        assert.equal(url.searchParams.get('versionId'),'public-v1');
        assert.ok(url.searchParams.get('X-Amz-Signature'));
        assert.ok(seconds>=3590&&seconds<=3600);
        assert.ok(Math.abs(Date.parse(delivery.expiresAt)-Date.now()-3600000)<10000);
        // Compare the delivery target and version without retaining signatures.
        delivery.url=url.pathname+'?versionId='+url.searchParams.get('versionId');
      }else{
        assert.equal(value.assets,undefined);
        assert.doesNotMatch(res.body,/ready\.png|X-Amz-|public-v1|Imported/);
      }
    }
    if(c.id==='queue-lost'){
      assert.equal(value.queuePending,true);
      assert.equal(value.job,null);
    }
    if(c.id==='complete'||c.id==='complete-replay'){
      assert.equal(value.queuePending,false);
      assert.equal(value.job.id,queued[0]);
      assert.equal(value.asset.objectVersion,'source-v1');
    }
    for(const [first,retry,field] of [['create','replay','creator'],['work','work-replay','work'],
      ['upload','upload-replay','upload'],['complete','complete-replay','job']]){
      if(c.id===first) receipts.set(first,value[field]);
      if(c.id===retry) assert.deepEqual(value[field],receipts.get(first));
    }
    const row={id:c.id,status:res.statusCode,value,headers:res.headers};
    const normalized=JSON.parse(JSON.stringify(row,(key,v)=>{
      if(['createdAt','updatedAt','dataHomeAssignedAt','exportedAt','expiresAt','addedAt','availableAt','deletedAt'].includes(key)){
        assert.equal(new Date(v).toISOString(),v);
        return '<timestamp>';
      }
      return v;
    }));
    if(value?.checkpoint){
      assert.equal(value.checkpoint.cursor,ids.fresh.checksum);
      assert.equal(value.checkpoint.state,'completed');
      // The Rust import commits the data and checkpoint in one transaction.
      assert.equal(value.checkpoint.revision,rust?1:3);
      normalized.value.checkpoint.revision='<completed>';
    }
    if(c.id==='export') delete normalized.value.checksum;
    if(value?.upload){
      ids.upload=value.upload.uploadId;
      const part=normalized.value.upload.parts[0],url=new URL(part.url);
      assert.equal(url.hostname,'127.0.0.1');
      assert.ok(url.searchParams.get('X-Amz-Signature'));
      part.url=url.pathname;
    }
    results.push(normalized);

  };
  try{
    await db.open();
    const config={...env,UBEEQ_RECORDS_TABLE:db.table};
    if(directory){
      await directory.open();
      const route={creatorId:'directory',...homeRoute,state:'active',updatedAt:observedAt};
      await directory.put({pk:'route',sk:route.creatorId,route});
      config.UBEEQ_ROUTING_DIRECTORY_TABLE_NAME=directory.table;
      config.UBEEQ_ROUTING_DIRECTORY_REGION=directory.region;
    }
    if(operator){
      config.UBEEQ_REFERENCE_INSTANCE_OPERATOR_API_ENABLED='true';
      const value={id:'fixture',instanceId:'fixture',actorId:'owner',revision:1};
      await db.put({pk:'instanceOperators#fixture',sk:'record',repository:'instanceOperators',id:'fixture',revision:1,value});
    }
    if(!rust){
      Object.assign(process.env,config);
      // The Lambda caches its composed application. Start a new instance
      // for the regional environment to exercise the real configuration.
      if(regional){
        const require=createRequire(import.meta.url);
        const application=require.resolve('../apps/reference-api/dist/lambda.js');
        delete require.cache[application];
        handler=require(application).handler;
      }
      for(const c of cases){await prepare(c);await capture(c,await handler(event(c)));}
    }else{
      let i=0;
      const done=Promise.withResolvers();
      const prefix='/2018-06-01/runtime/invocation/';
      const runtime=await listen(async (req,res,raw)=>{
        const c=cases[i];
        if(req.url===prefix+'next'){
          if(!c) return;
          await prepare(c);
          res.writeHead(200,{'lambda-runtime-aws-request-id':c.id,'lambda-runtime-deadline-ms':String(Date.now()+30000),
            'content-type':'application/json'});
          return res.end(JSON.stringify(event(c)));
        }
        assert.equal(req.url,prefix+c.id+'/response',raw.toString().slice(0,180));
        await capture(c,JSON.parse(raw));
        res.writeHead(202).end();
        if(++i===cases.length) done.resolve();
      });
      child=spawn(packaged?production:binary,packaged?[]:['--ignored','--exact','local_api_runtime','--nocapture'],{
        env:{...config,AWS_LAMBDA_RUNTIME_API:runtime,AWS_LAMBDA_FUNCTION_NAME:'reference-api',
          AWS_LAMBDA_FUNCTION_VERSION:'1',AWS_LAMBDA_FUNCTION_MEMORY_SIZE:'256'},stdio:['ignore','inherit','inherit']});
      child.once('error',done.reject);
      child.once('exit',code=>done.reject(Error('Unexpected API exit '+code)));
      await Promise.race([done.promise,promise]);
    }
    if(operator){
      assert.equal(results[0].value.error.code,'authentication_required');
      assert.equal(results[1].value.error.code,'operator_authorization_denied');
      assert.deepEqual(results[2].value.jobs,[]);
      return results;
    }
    if(packaged||regional) return results;
    assert.equal(queued.length,rust?2:1);
    assert.equal(new Set(queued).size,1);
    const key='upload-original:'+digest(['fixture',ids.upload]);
    const receiptId=digest(['fixture','runtime-usage-settlement',ids.creator,key]);
    const receipt=(await db.get('hostRecords#'+receiptId,'record')).value;
    assert.equal(receipt.value.state,'settled');
    assert.equal(receipt.value.input.storageBytesDelta,3);
    assert.equal(receipt.value.input.observedAt,'2026-01-01T00:00:00.000Z');
    const upload=(await db.get('hostRecords#upload-'+digest(['fixture','runtime-upload',ids.upload]),'record')).value;
    assert.equal(upload.value.usageIntentId,receiptId);
    assert.equal(upload.value.queueState,'queued');
    results.push({id:'storage',receipt:receipt.value});
    return results;
  }finally{child?.kill();await Promise.all([db.close(),directory?.close()]);}
}
try{
  const address=await listen(identity),sqs=await listen(queues),s3=await listen(storage);
  for(const key of Object.keys(process.env)) if(/^(AWS_|UBEEQ_|(https?|all)_proxy)/i.test(key)) delete process.env[key];
  const {credentials,region,endpoint,close}=migrationTable(process.env.TEST_DYNAMODB_ENDPOINT);
  await close();
  const env={AWS_REGION:region,AWS_ACCESS_KEY_ID:credentials.accessKeyId,AWS_SECRET_ACCESS_KEY:credentials.secretAccessKey,
    AWS_CONFIG_FILE:'/dev/null',AWS_SHARED_CREDENTIALS_FILE:'/dev/null',AWS_EC2_METADATA_DISABLED:'true',
    AWS_ENDPOINT_URL_DYNAMODB:endpoint.origin,AWS_ENDPOINT_URL:'http://'+address,AWS_MAX_ATTEMPTS:'1',
    UBEEQ_CELL_ID:'a',UBEEQ_CELL_REGION:region,UBEEQ_INSTANCE_ID:'fixture',UBEEQ_SOURCE_BUCKET:'fixture-bucket',
    UBEEQ_PUBLIC_BASE_URL:'https://fixture.example.test',UBEEQ_JOBS_QUEUE_URL:'http://'+sqs+'/000000000000/fixture',AWS_ENDPOINT_URL_SQS:'http://'+sqs,AWS_ENDPOINT_URL_S3:'http://'+s3,
    UBEEQ_PASSWORD_AUTH_ENABLED:'true',UBEEQ_USER_POOL_ID:pool,UBEEQ_USER_POOL_CLIENT_ID:client,UBEEQ_CREDENTIAL_SECRET_PREFIX:'fixture',
    TEST_IDENTITY_ADDRESS:address,TEST_JWKS:JSON.stringify(jwks)};
  preloadKeys(jwks);
  const {handler}=await import('../apps/reference-api/dist/lambda.js');
  const expected=await Promise.race([run(false,env,handler),promise]);
  const actual=await Promise.race([run(true,env),promise]);
  assert.deepEqual(actual,expected);
  const publicResults=await Promise.race([run('production',env),promise]);
  for(const row of publicResults) assert.deepEqual(row,expected.find(item=>item.id===row.id));
  await Promise.race([run('operator',env),promise]);
  const regionExpected=await Promise.race([run(false,env,undefined,true),promise]);
  const regionActual=await Promise.race([run(true,env,undefined,true),promise]);
  assert.deepEqual(regionActual,regionExpected);
  const regionPublic=await Promise.race([run('production',env,undefined,true),promise]);
  for(const row of regionPublic) assert.deepEqual(row,regionExpected.find(item=>item.id===row.id));
  console.log(fixture.cases.length+' shared API cases and '+(publicResults.length+regionPublic.length)+' production bootstrap cases plus '+operatorActions().length+' opt-in operator cases passed.');
}finally{
  clearTimeout(timer);
  for(const server of servers){server.closeAllConnections();server.close();}
}
