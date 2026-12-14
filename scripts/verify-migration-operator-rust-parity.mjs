// Compare signed SDK calls against a disposable DynamoDB Local table and a local SQS receiver.
import assert from 'node:assert/strict';
import {execFileSync,spawn} from 'node:child_process';
import {createHash,randomUUID} from 'node:crypto';
import {once} from 'node:events';
import {readFileSync} from 'node:fs';
import {createServer} from 'node:http';
import {fileURLToPath} from 'node:url';
import {DynamoDBClient,CreateTableCommand,DeleteTableCommand} from '@aws-sdk/client-dynamodb';
import {DynamoDBDocumentClient,PutCommand,DeleteCommand} from '@aws-sdk/lib-dynamodb';

const root = fileURLToPath(new URL('../',import.meta.url));
const fixture = JSON.parse(readFileSync(new URL('../migration/migration-operator-parity.json',import.meta.url)));
assert.deepEqual(fixture.node,{source:'apps/reference-api/src/lambda.ts',export:'migrationControlApi'});
assert.equal(fixture.rust.manifest,'deployments/aws-serverless/migration-control-rust/Cargo.toml');
const endpoint = new URL(process.env.TEST_DYNAMODB_ENDPOINT);
assert.equal(endpoint.href,'http://127.0.0.1:'+endpoint.port+'/');
const build = execFileSync('cargo',['+1.100.0','build','--locked','--offline',
  '--manifest-path',fixture.rust.manifest,'--bin','bootstrap','--message-format=json'],
  {cwd:root,encoding:'utf8',maxBuffer:32*1024*1024});
const binary = build.trim().split('\n').map(line=>JSON.parse(line))
  .find(row=>row.target?.name==='bootstrap' && row.executable).executable;
const region = 'us-east-1';
const table = 'operator-'+randomUUID();
const operator = 'arn:aws:iam::123456789012:role/team/operator';
const credentials = {accessKeyId:'DUMMYLOCALTEST',secretAccessKey:'DUMMYLOCALTEST'};
const db = DynamoDBDocumentClient.from(new DynamoDBClient({endpoint:endpoint.origin,region,credentials}));
const key = {pk:'route',sk:'z'};
const now = '2026-01-01T00:00:00Z';
const source = {homeCellId:'a',homeRegion:region,endpoint:'https://a.example.test',routingRevision:1};
const destination = {cellId:'b',region:'us-east-2',endpoint:'https://b.example.test'};
const routes = ['a','b'].map(creatorId=>({creatorId,...source,state:'active',updatedAt:now}));
const checkpoint = {id:'job',creatorId:'a',source,destination,state:'requested',createdAt:now,updatedAt:now};
const cell = {...destination,state:'active',registeredAt:now,updatedAt:now};
const put = Item=>db.send(new PutCommand({TableName:table,Item}));
async function seed() {
  for (const route of routes) await put({pk:'route',sk:route.creatorId,route});
  await put({pk:'migration',sk:checkpoint.id,checkpoint});
  await put({pk:'cell',sk:cell.cellId,cell:{...cell,migrationEndpoint:'private-function',objectBucket:'private-bucket'}});
}

let current;
const calls = [];
const servers = [];
async function listen(handler) {
  const server = createServer(handler);
  servers.push(server);
  server.listen(0,'127.0.0.1');
  await once(server,'listening');
  return '127.0.0.1:'+server.address().port;
}
async function read(req) {
  const chunks = [];
  for await (const chunk of req) chunks.push(chunk);
  return JSON.parse(Buffer.concat(chunks).toString());
}
const {promise,resolve,reject} = Promise.withResolvers();
async function queue(req,res) {
  try {
    assert.equal(req.headers['x-amz-target'],'AmazonSQS.SendMessage');
    assert.match(req.headers.authorization,/\/us-east-1\/sqs\/aws4_request/);
    const {MessageBody,QueueUrl} = await read(req);
    assert.equal(QueueUrl,process.env.UBEEQ_MIGRATION_COMMANDS_QUEUE_URL);
    calls.push(JSON.parse(MessageBody));
    if (current.id==='lost-reply') return req.socket.destroy();
    res.setHeader('content-type','application/x-amz-json-1.0');
    if (current.id==='queue-denied') {
      res.statusCode=403;
      return res.end(JSON.stringify({__type:'AccessDeniedException',message:'private-queue-diagnostic'}));
    }
    res.end(JSON.stringify({MessageId:randomUUID(),MD5OfMessageBody:createHash('md5').update(MessageBody).digest('hex')}));
  } catch (error) { reject(error); res.destroy(); }
}
const pages = {routes:[routes[0]],next:[routes[1]],cells:[cell],checkpoints:[checkpoint]};
let cursor;
async function event(c) {
  current=c;
  if (c.corrupt) await put({...key,route:{...routes[0],routingRevision:0}});
  const encoded = c.enqueue==='resume';
  return {rawPath:'/v1/operations/regional/'+c.path,
    rawQueryString:c.after?'cursor='+cursor:c.query,
    requestContext:{http:{method:c.method??'GET'},authorizer:{iam:{userArn:c.caller??operator}}},
    isBase64Encoded:encoded,
    body:encoded?Buffer.from('{"rollbackWindowSeconds":120,"ignore":"private"}').toString('base64'):c.body};
}
async function verify(c,response) {
  if (c.corrupt) await db.send(new DeleteCommand({TableName:table,Key:key}));
  const body=JSON.parse(response.body);
  assert.equal(response.statusCode,c.status,c.id);
  assert.equal(response.headers['cache-control'],'no-store');
  if (c.status===200) {
    assert.deepEqual(body.items,pages[c.id],c.id);
    if (c.id==='routes') {
      cursor=body.nextCursor;
      assert.deepEqual(JSON.parse(Buffer.from(cursor,'base64url')),{pk:'route',sk:'a'});
      // Map order is immaterial in DynamoDB pagination keys.
      body.nextCursor=JSON.parse(Buffer.from(cursor,'base64url'));
    } else assert.equal(body.nextCursor,undefined);
  } else if (c.status===202) {
    assert.deepEqual(body,{migrationId:'job',operation:c.enqueue,state:'queued'});
  } else {
    assert.equal(body.error.code,({403:'operator_authorization_denied',404:'not_found',500:'control_plane_error'})[c.status],c.id);
    assert.ok(!response.body.includes('private-queue-diagnostic'));
  }
  const sent=calls.splice(0);
  assert.equal(sent.length,c.enqueue?1:0,c.id);
  if(c.enqueue) assert.deepEqual(sent[0],{migrationId:'job',operation:c.enqueue,
    ...(c.enqueue==='resume'?{rollbackWindowSeconds:120}:{})});
  return {status:c.status,headers:response.headers,body,sent};
}

let child,timer,created=false;
try {
  await db.send(new CreateTableCommand({TableName:table,BillingMode:'PAY_PER_REQUEST',
    KeySchema:[{AttributeName:'pk',KeyType:'HASH'},{AttributeName:'sk',KeyType:'RANGE'}],
    AttributeDefinitions:['pk','sk'].map(AttributeName=>({AttributeName,AttributeType:'S'}))}));
  created=true;
  await seed();
  const sqs='http://'+await listen(queue);
  for (const key of Object.keys(process.env)) {
    if (/^(AWS_|UBEEQ_|(https?|all)_proxy)/i.test(key)) delete process.env[key];
  }
  const env={AWS_REGION:region,AWS_ACCESS_KEY_ID:credentials.accessKeyId,
    AWS_SECRET_ACCESS_KEY:credentials.secretAccessKey,AWS_EC2_METADATA_DISABLED:'true',
    AWS_CONFIG_FILE:'/dev/null',AWS_SHARED_CREDENTIALS_FILE:'/dev/null',
    AWS_ENDPOINT_URL_DYNAMODB:endpoint.origin,AWS_ENDPOINT_URL_SQS:sqs,
    UBEEQ_ROUTING_DIRECTORY_TABLE_NAME:table,UBEEQ_ROUTING_DIRECTORY_REGION:region,
    UBEEQ_MIGRATION_OPERATOR_PRINCIPAL_ARN:operator,UBEEQ_MIGRATION_COMMANDS_QUEUE_URL:sqs+'/123456789012/migrations'};
  Object.assign(process.env,env);
  const {migrationControlApi} = await import('../apps/reference-api/dist/lambda.js');
  const expected=[];
  for(const c of fixture.cases) {
    const result=await Promise.race([migrationControlApi(await event(c)),promise]);
    expected.push(await verify(c,result));
  }
  cursor=undefined;
  let index=0;
  const prefix='/2018-06-01/runtime/invocation/';
  const runtime=await listen(async(req,res)=>{
    try {
      const c=fixture.cases[index];
      if(req.url===prefix+'next') {
        if (!c) return;
        const input=await event(c);
        res.writeHead(200,{'lambda-runtime-aws-request-id':c.id,
          'lambda-runtime-deadline-ms':String(Date.now()+30000),'content-type':'application/json'});
        return res.end(JSON.stringify(input));
      }
      assert.equal(req.url,prefix+c.id+'/response');
      assert.deepEqual(await verify(c,await read(req)),expected[index],c.id);
      index++;
      res.writeHead(202).end();
      if(index===fixture.cases.length) resolve();
    } catch(error) {reject(error);res.destroy();}
  });
  child=spawn(binary,[],{env:{...env,AWS_LAMBDA_RUNTIME_API:runtime,AWS_LAMBDA_FUNCTION_NAME:'operator',
    AWS_LAMBDA_FUNCTION_VERSION:'1',AWS_LAMBDA_FUNCTION_MEMORY_SIZE:'256'},stdio:['ignore','ignore','inherit']});
  child.once('error',reject);
  child.once('exit',code=>reject(Error('Unexpected bootstrap exit '+code)));
  timer=setTimeout(()=>reject(Error('Timeout at '+current?.id)),90000);
  await promise;
  console.log(index+' migration operator events matched the Rust bootstrap.');
} finally {
  clearTimeout(timer);
  child?.kill();
  for(const server of servers){server.closeAllConnections();server.close();}
  try { if(created) await db.send(new DeleteTableCommand({TableName:table})); }
  finally {db.destroy();}
}
