// Real worker entry points and DynamoDB Local. Lambda and S3 use signed loopback traffic.
import assert from 'node:assert/strict';
import {execFileSync,spawn} from 'node:child_process';
import {createHash,randomUUID} from 'node:crypto';
import {once} from 'node:events';
import {readFileSync} from 'node:fs';
import {createServer} from 'node:http';
import {fileURLToPath} from 'node:url';
import {DynamoDBClient,CreateTableCommand,DeleteTableCommand} from '@aws-sdk/client-dynamodb';
import {DynamoDBDocumentClient,PutCommand,GetCommand} from '@aws-sdk/lib-dynamodb';

const root = fileURLToPath(new URL('../',import.meta.url));
const fixture = JSON.parse(readFileSync(new URL('../migration/migration-worker-parity.json',import.meta.url)));
assert.deepEqual(fixture.node,{source:'apps/reference-api/src/lambda.ts',export:'migrationControlWorker'});
assert.equal(fixture.rust.manifest,'deployments/aws-serverless/migration-control-rust/Cargo.toml');
const endpoint = new URL(process.env.TEST_DYNAMODB_ENDPOINT);
assert.equal(endpoint.href,'http://127.0.0.1:'+endpoint.port+'/');
const build = execFileSync('cargo',['+1.100.0','build','--locked','--offline','--features','worker',
  '--manifest-path',fixture.rust.manifest,'--bin','migration-worker','--message-format=json'],
  {cwd:root,encoding:'utf8',maxBuffer:32*1024*1024});
const binary = build.trim().split('\n').map(line=>JSON.parse(line))
  .find(row=>row.target?.name==='migration-worker' && row.executable).executable;
const table = 'worker-'+randomUUID();
const region = 'us-east-1', credentials = {accessKeyId:'DUMMYLOCALTEST',secretAccessKey:'DUMMYLOCALTEST'};
const db = DynamoDBDocumentClient.from(new DynamoDBClient({endpoint:endpoint.origin,region,credentials}));
const put = Item=>db.send(new PutCommand({TableName:table,Item}));
const get = async (pk,sk)=>(await db.send(new GetCommand({TableName:table,Key:{pk,sk},ConsistentRead:true}))).Item;
const now = '2020-01-01T00:00:00.000Z';
const source = {creatorId:'writer',homeCellId:'a',homeRegion:region,endpoint:'https://a.example.test',routingRevision:1,state:'active',updatedAt:now};
const destination = {cellId:'b',region:'us-east-2',endpoint:'https://b.example.test'};
const cells = [{cellId:'a',region,endpoint:source.endpoint},destination];
const target = {bucket:'target-bucket',key:'cells/b/creators/writer/original'};
const bytes = Buffer.from([0,1,2,254,255]);
const checksum = createHash('sha256').update(bytes).digest('hex');
const object = {id:'asset',source:{bucket:'source-bucket',key:'cells/a/creators/writer/original',versionId:'original-version'},
  destination:target,checksum,byteLength:bytes.length};
const load = ()=>get('migration','move');
const route = ()=>get('route','writer');
const save = checkpoint=>put({pk:'migration',sk:checkpoint.id,creatorId:'writer',updatedAt:checkpoint.updatedAt,checkpoint});

let current,stored,rust=false,writes,previous;
const calls=[];
async function prepare(c) {
  current=c;
  writes=0;
  if(c.reset) {
    stored=undefined;
    const checkpoint={id:'move',creatorId:'writer',source,destination,state:'requested',createdAt:now,updatedAt:now};
    await save(checkpoint);
    await save({...checkpoint,id:'done',state:'failed'});
    await put({pk:'route',sk:'writer',routingRevision:1,route:source});
    for(const entry of cells){
      const cell={...entry,state:'active',registeredAt:now,updatedAt:now,
        migrationEndpoint:'worker-'+entry.cellId,objectBucket:entry.cellId==='a'?object.source.bucket:target.bucket};
      if(entry.cellId==='b' && c.id==='inactive-cell') cell.state='disabled';
      if(entry.cellId==='b' && c.id==='changed-cell') cell.region='eu-central-1';
      await put({pk:'cell',sk:entry.cellId,cell});
    }
  }
  if(c.expire) await save({...((await load()).checkpoint),rollbackUntil:'2021-01-01T00:00:00.000Z'});
  if(['stale-route','wrong-rollback-route'].includes(c.id)) {
    const item=await route();
    item.route.endpoint='https://changed.example.test';
    await put(item);
  }
  if(c.id==='existing-foreign') stored={body:bytes,checksum,migration:'another'};
  if(c.id==='bad-count') await save({...((await load()).checkpoint),objectCount:2});
  if(c.id==='bad-verification') await save({...((await load()).checkpoint),verifiedObjectCount:0});
  if(c.id==='retry-verified') await save({...((await load()).checkpoint),verifiedObjectCount:1});
  previous=await load();
  const message=(id,operation='resume')=>({messageId:id,body:JSON.stringify({operation,migrationId:id,rollbackWindowSeconds:3600})});
  const Records=[message('move',c.operation)];
  if(c.badRecords) Records.unshift({messageId:'bad',body:c.id==='broken-record'?null:'{'},message('done'),message('missing'));
  return {Records};
}
const servers=[];
const {promise,resolve,reject}=Promise.withResolvers();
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

async function cell(req,res,raw) {
  const payload=JSON.parse(raw);
  const {operation,checkpoint}=payload;
  const slot=['import','enable','rollback'].includes(operation)?1:0;
  assert.equal(decodeURIComponent(req.url.split('?')[0]),'/2015-03-31/functions/worker-'+cells[slot].cellId+'/invocations');
  assert.ok(req.headers.authorization.includes('/'+cells[slot].region+'/lambda/aws4_request'));
  assert.equal(req.headers['x-amz-invocation-type'],'RequestResponse');
  assert.deepEqual(checkpoint,(await load()).checkpoint);
  assert.equal(payload.destinationBucket,operation==='export'?target.bucket:undefined);
  calls.push(operation);
  if(operation==='source_release') assert.equal((await route()).routingRevision,3);
  if(current.id==='checkpoint-race' && operation==='source_hold') {
    await save({...checkpoint,updatedAt:'2020-01-02T00:00:00.000Z'});
  }
  if(operation===current.fail) return res.end(JSON.stringify({error:{message:'fixture rejection'}}));
  if(operation==='export' && current.id==='lost-cell-reply') return req.socket.destroy();
  const result={};
  if(operation==='export'){
    const entry=structuredClone(object);
    if(current.id==='wrong-prefix') entry.destination.key='cells/other/private';
    if(current.id==='wrong-bucket') entry.source.bucket='foreign-bucket';
    Object.assign(result,{manifestChecksum:'a'.repeat(64),objectInventory:[entry]});
  }
  res.end(JSON.stringify({result}));
}

function storage(req,res,raw) {
  const url=new URL(req.url,'http://127.0.0.1');
  const src=url.pathname==='/'+object.source.bucket+'/'+object.source.key;
  assert.ok(req.headers.authorization.includes('/'+cells[src?0:1].region+'/s3/aws4_request'));
  if(src){
    assert.equal(req.method,'GET');
    assert.equal(url.searchParams.get('versionId'),object.source.versionId);
    res.setHeader('content-type','application/octet-stream');
    res.setHeader('x-amz-version-id',object.source.versionId);
    return res.end(current.id==='corrupt-source'?Buffer.alloc(bytes.length):bytes);
  }
  assert.equal(url.pathname,'/'+target.bucket+'/'+target.key);
  if(req.method==='PUT'){
    assert.equal(req.headers['x-amz-meta-checksum'],checksum);
    assert.equal(req.headers['x-amz-meta-migrationid'],'move');
    if(rust) {
      assert.equal(req.headers['if-none-match'],'*');
      assert.equal(req.headers['x-amz-checksum-sha256'],Buffer.from(checksum,'hex').toString('base64'));
    }
    if(stored) return res.writeHead(412).end();
    assert.deepEqual(raw,bytes);
    stored={body:raw,checksum,migration:'move'};
    writes++;
    if(current.id==='lost-put') return req.socket.destroy();
    return res.writeHead(200,{etag:'"ok"'}).end();
  }
  assert.ok(['HEAD','GET'].includes(req.method));
  if(!stored) return res.writeHead(404).end();
  res.writeHead(200,{'x-amz-meta-checksum':stored.checksum,'x-amz-meta-migrationid':stored.migration,
    'content-length':stored.body.length});
  res.end(current.id==='corrupt-destination'?Buffer.alloc(bytes.length):stored.body);
}

function normalize(row) {
  return JSON.parse(JSON.stringify(row,(key,value)=>{
    if(key==='updatedAt'||key==='rollbackUntil'){
      assert.ok(Number.isFinite(Date.parse(value)));
      return value===now?now:'timestamp';
    }
    return value;
  }));
}
async function verify(c,result){
  const failures=c.badRecords?['bad','missing']:[];
  if(c.retry) failures.push('move');
  assert.deepEqual(result,{batchItemFailures:failures.map(itemIdentifier=>({itemIdentifier}))},c.id);
  assert.deepEqual(calls.splice(0),c.calls,c.id);
  assert.equal(writes,c.writes??0,c.id);
  const item=await load(), routing=await route();
  assert.equal(item.updatedAt,item.checkpoint.updatedAt);
  assert.equal(item.checkpoint.state,c.state,c.id);
  assert.equal(routing.routingRevision,c.revision,c.id);
  assert.equal(routing.route.routingRevision,c.revision);
  assert.equal(routing.route.homeCellId,c.revision===2?'b':'a');
  if(previous.checkpoint.state!==c.state) assert.ok(item.updatedAt>previous.updatedAt);
  else if(c.id!=='checkpoint-race') assert.deepEqual(item,previous);
  if(c.state==='cutover' && !c.expire && previous.checkpoint.state!=='cutover'){
    assert.equal(item.checkpoint.verifiedObjectCount,1);
    const remaining=Date.parse(item.checkpoint.rollbackUntil)-Date.parse(item.updatedAt);
    assert.ok(remaining>3590000 && remaining<=3600000);
  }
  if(c.id==='existing-foreign') assert.equal(stored.migration,'another');
  return normalize({item,routing,stored,result});
}
let created=false,child,timer;
try {
  await db.send(new CreateTableCommand({TableName:table,BillingMode:'PAY_PER_REQUEST',
    KeySchema:[{AttributeName:'pk',KeyType:'HASH'},{AttributeName:'sk',KeyType:'RANGE'}],
    AttributeDefinitions:['pk','sk'].map(AttributeName=>({AttributeName,AttributeType:'S'}))}));
  created=true;
  const lambda=await listen(cell), s3=await listen(storage);
  for(const name of Object.keys(process.env)) if(/^(AWS_|UBEEQ_|(https?|all)_proxy)/i.test(name)) delete process.env[name];
  const env={AWS_REGION:region,AWS_ACCESS_KEY_ID:credentials.accessKeyId,AWS_SECRET_ACCESS_KEY:credentials.secretAccessKey,
    AWS_CONFIG_FILE:'/dev/null',AWS_SHARED_CREDENTIALS_FILE:'/dev/null',AWS_EC2_METADATA_DISABLED:'true',
    AWS_ENDPOINT_URL_DYNAMODB:endpoint.origin,AWS_ENDPOINT_URL_S3:'http://'+s3,AWS_ENDPOINT_URL_LAMBDA:'http://'+lambda,
    UBEEQ_ROUTING_DIRECTORY_REGION:region,UBEEQ_ROUTING_DIRECTORY_TABLE_NAME:table};
  // The legacy client needs an explicit single attempt to expose the lost reply to SQS.
  Object.assign(process.env,env,{AWS_MAX_ATTEMPTS:'1'});
  const {migrationControlWorker}=await import('../apps/reference-api/dist/lambda.js');
  const expected=[];
  for(const c of fixture.cases){
    const result=await Promise.race([migrationControlWorker(await prepare(c)),promise]);
    expected.push(await verify(c,result));
  }
  rust=true;
  const all=[...fixture.cases,...fixture.rustGuards];
  let index=0;
  const prefix='/2018-06-01/runtime/invocation/';
  const runtime=await listen(async(req,res,raw)=>{
    const c=all[index];
    if(req.url===prefix+'next'){
      if(!c) return;
      const event=await prepare(c);
      res.writeHead(200,{'lambda-runtime-aws-request-id':c.id,'lambda-runtime-deadline-ms':String(Date.now()+30000),
        'content-type':'application/json'});
      return res.end(JSON.stringify(event));
    }
    assert.equal(req.url,prefix+c.id+'/response');
    const actual=await verify(c,JSON.parse(raw));
    if(index<expected.length) assert.deepEqual(actual,expected[index],c.id);
    index++;
    res.writeHead(202).end();
    if(index===all.length) resolve();
  });
  child=spawn(binary,[],{env:{...env,AWS_LAMBDA_RUNTIME_API:runtime,AWS_LAMBDA_FUNCTION_NAME:'worker',
    AWS_LAMBDA_FUNCTION_VERSION:'1',AWS_LAMBDA_FUNCTION_MEMORY_SIZE:'256'},stdio:['ignore','inherit','inherit']});
  child.once('error',reject);
  child.once('exit',code=>reject(Error('Unexpected bootstrap exit '+code)));
  timer=setTimeout(()=>reject(Error('Worker timeout at '+current?.id)),120000);
  await promise;
  console.log(expected.length+' shared worker cases and '+fixture.rustGuards.length+' Rust guard cases passed.');
} finally {
  clearTimeout(timer);
  child?.kill();
  for(const server of servers){server.closeAllConnections();server.close();}
  try {if(created) await db.send(new DeleteTableCommand({TableName:table}));}
  finally {db.destroy();}
}
