// Real reference API entry points and DynamoDB Local. The Lambda runtime and identity provider use loopback traffic.
import assert from 'node:assert/strict';
import {execFileSync,spawn} from 'node:child_process';
import {createHash,generateKeyPairSync,sign} from 'node:crypto';
import {once} from 'node:events';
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
  res.writeHead(200,{'x-amz-version-id':'source-v1','x-amz-meta-checksum':'a'.repeat(64),
    'x-amz-checksum-sha256':Buffer.alloc(32,170).toString('base64'),'x-amz-meta-scope':'private',
    'x-amz-meta-bytelength':'3','content-type':'image/png','content-length':'3','last-modified':'Thu, 01 Jan 2026 00:00:00 GMT'}).end();
}
const timer=setTimeout(()=>reject(Error('API fixture timeout')),120000);
async function run(rust,env,handler){
  const packaged=rust==='production';
  const operator=rust==='operator';
  const cases=operator?[{id:'no-session',status:401},{id:'not-operator',user:'other',status:403},
    {id:'operator-jobs',user:'owner',status:200}].map(c=>({...c,method:'GET',path:'/v1/operations/jobs'})):packaged?fixture.cases.filter(c=>!c.user&&c.method==='GET'):fixture.cases;
  const receipts=new Map();
  const db=migrationTable(process.env.TEST_DYNAMODB_ENDPOINT,{regional:true});
  queued=[];
  const results=[];
  const digest=v=>createHash('sha256').update(JSON.stringify(v)).digest('hex');
  const ids={};
  const event=c=>({rawPath:c.path.replace(/\$(\w+)/g,(_,key)=>ids[key]??'absent'),rawQueryString:c.query??'',
    headers:{'x-request-id':c.id,...(c.user?{authorization:'Bearer '+tokens.get(c.user).token}:{})},
    requestContext:{http:{method:c.method}},...(c.body?{body:JSON.stringify(c.body,(_,v)=>typeof v==='string'&&v.startsWith('$')?ids[v.slice(1)]:v)}:{})});
  // Exercise both entry points against the same persisted recovery states.
  let issued, snapshot;
  async function prepare(c){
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
      if(['createdAt','updatedAt','dataHomeAssignedAt','exportedAt','expiresAt','addedAt','availableAt'].includes(key)){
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
    if(operator){
      config.UBEEQ_REFERENCE_INSTANCE_OPERATOR_API_ENABLED='true';
      const value={id:'fixture',instanceId:'fixture',actorId:'owner',revision:1};
      await db.put({pk:'instanceOperators#fixture',sk:'record',repository:'instanceOperators',id:'fixture',revision:1,value});
    }
    if(!rust){
      Object.assign(process.env,config);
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
    if(packaged) return results;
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
  }finally{child?.kill();await db.close();}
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
  console.log(fixture.cases.length+' shared API cases and '+publicResults.length+' production bootstrap cases plus 3 opt-in operator cases passed.');
}finally{
  clearTimeout(timer);
  for(const server of servers){server.closeAllConnections();server.close();}
}
