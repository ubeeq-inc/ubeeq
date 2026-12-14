// Real regional cell entry points and DynamoDB Local. The Lambda runtime and S3 use loopback traffic.
import assert from 'node:assert/strict';
import {execFileSync,spawn} from 'node:child_process';
import {createHash} from 'node:crypto';
import {once} from 'node:events';
import {readFileSync} from 'node:fs';
import {createServer} from 'node:http';
import {fileURLToPath} from 'node:url';
import {migrationTable} from '../adapters/aws/scripts/migration-fixture.mjs';

const root = fileURLToPath(new URL('../',import.meta.url));
const fixture = JSON.parse(readFileSync(new URL('../migration/migration-cell-parity.json',import.meta.url)));
assert.deepEqual(fixture.node,{source:'apps/reference-api/src/lambda.ts',export:'migrationCell'});
assert.equal(fixture.rust.manifest,'deployments/aws-serverless/migration-control-rust/Cargo.toml');
const helper = readFileSync(new URL('../adapters/aws/scripts/migration-fixture.mjs',import.meta.url));
assert.equal(createHash('sha256').update(helper).digest('hex'),fixture.adapterSha256);
const local = migrationTable(process.env.TEST_DYNAMODB_ENDPOINT);
const {table,region,endpoint,credentials} = local;
const build = execFileSync('cargo',['+1.100.0','build','--locked','--offline','--features','worker',
  '--manifest-path',fixture.rust.manifest,'--bin','migration-cell','--message-format=json'],
  {cwd:root,encoding:'utf8',maxBuffer:32*1024*1024});
const binary = build.trim().split('\n').map(line=>JSON.parse(line))
  .find(row=>row.target?.name==='migration-cell' && row.executable).executable;
const now = '2020-01-01T00:00:00.000Z';
const source = {creatorId:'writer',homeCellId:'a',homeRegion:region,endpoint:'https://a.example.test',routingRevision:1,state:'active',updatedAt:now};
const destination = {cellId:'b',region:'us-east-2',endpoint:'https://b.example.test'};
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


const digest=bytes=>createHash('sha256').update(bytes).digest('hex');
const normalize=value=>JSON.parse(JSON.stringify(value,(name,v)=>
  ['createdAt','updatedAt','exportedAt'].includes(name)?'<clock>':v));
let pending,body,damaged,rust;
async function bootstrap(env,id,event){
  const reply=Promise.withResolvers();
  pending={id,event,reply};
  const child=spawn(binary,[],{env:{...env,AWS_LAMBDA_RUNTIME_API:runtime,AWS_LAMBDA_FUNCTION_NAME:'cell',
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
function storage(req,res,raw){
  const path=new URL(req.url,'http://127.0.0.1').pathname;
  const src=path==='/source-bucket/cells/a/migrations/move/creator-export.json';
  if(!src) assert.equal(path,'/target-bucket/cells/b/migrations/move/creator-export.json');
  assert.ok(req.headers.authorization.includes('/'+(src?region:destination.region)+'/s3/aws4_request'));
  res.setHeader('x-amz-version-id','v1');
  if(req.method==='PUT'){
    assert.ok(src);
    assert.equal(req.headers['x-amz-meta-checksum'],digest(raw));
    if(rust) assert.equal(req.headers['if-none-match'],'*');
    if(body) return res.writeHead(412).end();
    body=raw;
    // The write persists but its acknowledgement never arrives.
    if(rust) return res.destroy();
    return res.end();
  }
  assert.equal(req.method,'GET');
  res.setHeader('content-type','application/json');
  res.setHeader('x-amz-meta-checksum',digest(body));
  res.setHeader('x-amz-meta-scope','private');
  res.setHeader('x-amz-meta-migrationid','move');
  res.end(damaged?Buffer.from('{}'):body);
}
const home={instanceId:'fixture',homeCellId:'a',dataHomeRegion:region,dataHomeAssignedAt:now,routingRevision:1,
  revision:1,createdAt:now,updatedAt:now};
const record=async(db,repo,id)=>(await db.get(repo+'#'+id,'record'))?.value;
async function seed(db,repository,id,fields={}){
  await db.put({pk:repository+'#'+id,sk:'record',repository,id,revision:1,value:{...home,id,...fields}});
}
async function run(env,migrationCell,validateCreatorExport){
  const a=migrationTable(endpoint.origin,{regional:true}),b=migrationTable(endpoint.origin,{regional:true,region:destination.region});
  const results=[];
  body=undefined;
  try{
    await a.open();
    await b.open();
    await seed(a,'creators','writer');
    await seed(a,'creators','other');
    await seed(a,'works','work',{creatorId:'writer'});
    await seed(a,'works','foreign',{creatorId:'other'});
    await seed(a,'auditEvents','original',{subjectId:'writer',action:'fixture'});
    await seed(a,'integrationAccounts','account',{creatorId:'writer',credentialReference:'excluded-reference'});
    if(rust) await seed(a,'balances','balance',{accountId:'writer',amount:10});
    const base={id:'move',creatorId:'writer',source,destination,state:'requested',createdAt:now,updatedAt:now};
    let checkpoint=base,enabled;
    for(const {id,cell,operation,error} of fixture.cases){
      const src=cell==='a',location=src?region:destination.region;
      const config={...env,AWS_REGION:location,UBEEQ_CELL_REGION:location,UBEEQ_CELL_ID:cell,
        UBEEQ_RECORDS_TABLE:src?a.table:b.table,UBEEQ_SOURCE_BUCKET:src?'source-bucket':'target-bucket'};
      damaged=id==='damaged';
      if(id==='retire'){
        checkpoint={...checkpoint,state:'cutover',rollbackUntil:'2021-01-01T00:00:00.000Z'};
        await local.put({pk:'migration',sk:'move',creatorId:'writer',updatedAt:now,checkpoint});
        const route={...source,homeCellId:'b',homeRegion:destination.region,endpoint:destination.endpoint,
          routingRevision:2,state:'rollback_available'};
        if(rust){
          await local.put({pk:'route',sk:'writer',routingRevision:1,route:source});
          assert.ok((await bootstrap(config,'stale',{operation,checkpoint})).error);
          assert.ok(await record(a,'creators','writer'));
        }
        await local.put({pk:'route',sk:'writer',routingRevision:2,route});
      }
      const temporary=id==='temporary'||operation==='source_release';
      const event={operation,checkpoint:temporary?{...base,id:'temp'}:checkpoint,destinationBucket:'target-bucket'};
      if(!rust) Object.assign(process.env,config);
      if(id==='import-replay'){
        // Simulate a partial destination with a committed creator and missing work.
        await b.remove({pk:'works#work',sk:'record'});
        assert.equal(await record(b,'works','work'),undefined);
      }
      if(id==='enable'){
        // Discard the first invocation response. Recover using durable evidence alone.
        await (rust?bootstrap(config,'lost',event):migrationCell(event));
        enabled=await record(b,'auditEvents','regional_migration.destination_enabled:move');
        assert.equal(enabled.revision,1);
      }
      const reply=await (rust?bootstrap(config,id,event):migrationCell(event));
      assert.equal(Boolean(reply.error),Boolean(error),id+' '+JSON.stringify(reply.error));
      let result=reply.result;
      if(error) assert.equal(result,undefined);
      else if(operation==='export'){
        const [entry]=result.objectInventory;
        assert.equal(result.objectInventory.length,1);
        assert.equal(entry.checksum,digest(body));
        assert.equal(entry.byteLength,body.length);
        assert.equal(entry.source.versionId,'v1');
        const manifest=validateCreatorExport(JSON.parse(body));
        assert.equal(result.manifestChecksum,manifest.checksum);
        assert.deepEqual(manifest.works.map(w=>w.id),['work']);
        assert.ok(!body.includes('excluded-reference'));
        if(rust) assert.deepEqual((await bootstrap(config,'export-retry',event)).result,result);
        checkpoint={...base,...result,state:'transferred'};
        const {checksum,...unsigned}=manifest;
        result={unsigned,source:entry.source,destination:entry.destination,id:entry.id};
      } else assert.deepEqual(result,{});
      const hold=await record(a,'moderationHolds','migration-hold:'+(temporary?'temp':'move'));
      if(operation==='source_hold') assert.equal(hold?.state,error?undefined:'active');
      if(operation==='source_release') assert.equal(hold.state,'released');
      const creator=await record(b,'creators','writer');
      if(operation==='import'){
        assert.equal(creator?.homeCellId,error?undefined:'b');
        if(!error){
          assert.equal(creator.routingRevision,2);
          assert.equal((await record(b,'integrationAccounts','account')).health,'blocked');
          assert.equal((await record(b,'works','work')).creatorId,'writer');
        }
      }
      const audit=operation==='retire'?'source_retired':operation==='enable'?'destination_enabled':
        operation==='rollback'?'destination_rolled_back':undefined;
      const receipt=audit && await record(src?a:b,'auditEvents','regional_migration.'+audit+':move');
      if(id.startsWith('enable')) assert.deepEqual(receipt,enabled);
      if(audit) assert.equal(receipt?.subjectId,error?undefined:'writer');
      if(operation==='retire'){
        assert.equal(await record(a,'creators','writer'),undefined);
        assert.equal(await record(a,'works','work'),undefined);
        assert.ok(await record(a,'auditEvents','original'));
        if(rust){
          assert.equal((await record(a,'balances','balance')).amount,10);
          assert.equal(hold.state,'active');
        }
      }
      assert.ok(await record(a,'works','foreign'));
      assert.equal(await record(b,'works','foreign'),undefined);
      results.push(normalize({id,result,creator,receipt,hold:operation==='retire'?undefined:hold,
        work:await record(b,'works','work'),account:await record(b,'integrationAccounts','account')}));
    }
    return results;
  } finally {await Promise.all([a.close(),b.close()]);}
}
const timer=setTimeout(()=>reject(Error('Cell parity timeout')),120000);
try{
  await local.open();
  const s3=await listen(storage);
  for(const name of Object.keys(process.env)) if(/^(AWS_|UBEEQ_|(https?|all)_proxy)/i.test(name)) delete process.env[name];
  const env={AWS_ACCESS_KEY_ID:credentials.accessKeyId,AWS_SECRET_ACCESS_KEY:credentials.secretAccessKey,
    AWS_CONFIG_FILE:'/dev/null',AWS_SHARED_CREDENTIALS_FILE:'/dev/null',AWS_EC2_METADATA_DISABLED:'true',
    AWS_ENDPOINT_URL_DYNAMODB:endpoint.origin,AWS_ENDPOINT_URL_S3:'http://'+s3,UBEEQ_INSTANCE_ID:'fixture',
    UBEEQ_JOBS_QUEUE_URL:'http://127.0.0.1:1',UBEEQ_USER_POOL_ID:'local',UBEEQ_USER_POOL_CLIENT_ID:'local',
    UBEEQ_CREDENTIAL_SECRET_PREFIX:'fixture',UBEEQ_ROUTING_DIRECTORY_REGION:region,UBEEQ_ROUTING_DIRECTORY_TABLE_NAME:table};
  const {migrationCell}=await import('../apps/reference-api/dist/lambda.js');
  const {validateCreatorExport}=await import('@ubeeq/portability');
  const expected=await Promise.race([run(env,migrationCell,validateCreatorExport),promise]);
  rust=true;
  const actual=await Promise.race([run(env,migrationCell,validateCreatorExport),promise]);
  actual.forEach((row,i)=>assert.deepEqual(row,expected[i]));
  console.log(actual.length+' shared migration cell cases passed.');
}finally{
  clearTimeout(timer);
  for(const server of servers){server.closeAllConnections();server.close();}
  await local.close();
}
