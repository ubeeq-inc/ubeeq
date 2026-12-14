// Loopback only. Both SDKs use the DynamoDB JSON protocol against this fixture.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {createHash} from 'node:crypto';
import {DynamoDBClient} from '@aws-sdk/client-dynamodb';
import {DynamoDBDocumentClient} from '@aws-sdk/lib-dynamodb';
import {DynamoCommerceStore} from '../dist/commerce.js';

const rows = new Map();
let race = true, uncertain = true, pages = 0;
const server = createServer(async (req,res)=>{
  const chunks=[];
  for await(const chunk of req) chunks.push(chunk);
  const input=JSON.parse(Buffer.concat(chunks));
  const method=req.headers['x-amz-target'].split('.')[1];
  const reply=(body,status=200)=>{
    res.writeHead(status,{'content-type':'application/x-amz-json-1.0'});
    res.end(JSON.stringify(body));
  };
  assert.equal(input.TableName ?? input.TransactItems[0].Put.TableName,'fixture');
  const key=input.Key ?? input.Item ?? input.TransactItems?.[0].Put.Item;
  if(key) assert.equal(key.P.S,'COMMERCE#test');
  if(method==='GetItem'){
    assert.equal(input.ConsistentRead,true);
    return reply({Item:rows.get(key.S.S)});
  }
  if(method==='Query'){
    assert.equal(input.ConsistentRead,true);
    assert.equal(input.ExpressionAttributeValues[':p'].S,'COMMERCE#test');
    const prefix=input.ExpressionAttributeValues[':s'].S;
    const keys=[...rows.keys()].filter(k=>k.startsWith(prefix)&&k>(input.ExclusiveStartKey?.S.S??'')).sort();
    if(input.ExclusiveStartKey) pages++;
    return reply({Items:keys.slice(0,1).map(k=>rows.get(k)),
      LastEvaluatedKey:keys.length>1?{P:{S:'COMMERCE#test'},S:{S:keys[0]}}:undefined});
  }
  if(method==='DeleteItem'){
    assert.ok(!key.S.S.startsWith(rows.get('HEAD').prefix.S));
    rows.delete(key.S.S);
    return reply({});
  }
  if(method==='PutItem'){
    assert.ok(input.ConditionExpression && !rows.has(key.S.S));
    assert.ok(key.value.S.length<=180000);
    rows.set(key.S.S,key);
    return reply({});
  }
  assert.equal(method,'TransactWriteItems');
  const put=input.TransactItems[0].Put;
  const rust=req.headers.authorization.includes('Credential=RUST/');
  if(rust && race){
    race=false;
    await store.transaction(tx=>tx.insert('audit',record('competing')));
  }
  const previous=rows.get('HEAD')?.revision.N;
  if(put.ExpressionAttributeValues?.[':r'].N!==previous){
    return reply({__type:'TransactionCanceledException',CancellationReasons:[{Code:'ConditionalCheckFailed'}]},400);
  }
  assert.equal(Number(key.revision.N),Number(previous??0)+1);
  rows.set('HEAD',key);
  if(rust && uncertain){
    uncertain=false;
    req.socket.destroy();
    return;
  }
  reply({});
});
await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));
const endpoint='http://127.0.0.1:'+server.address().port;
const client=DynamoDBDocumentClient.from(new DynamoDBClient({endpoint,region:'us-east-2',
  credentials:{accessKeyId:'NODE',secretAccessKey:'fixture'},maxAttempts:1}));
const store=new DynamoCommerceStore('test',client,'fixture','x'.repeat(32),{partition:'P',sort:'S'});
const record=id=>({id,ownerId:'customer',deploymentId:'test',environment:'live'});
await store.transaction(tx=>{
  const customerId=createHash('sha256').update(JSON.stringify(['customer','subject'])).digest('hex');
  tx.insert('customer',{...record(customerId),ownerId:customerId,subjectId:'subject'});
  tx.insert('session',{...record('session'),customerId,ownerId:customerId,
    createdAt:'2025-01-01T00:00:00Z',expiresAt:'2025-01-02T00:00:00Z',
    tokenHash:createHash('sha256').update('secret').digest('hex')},['binding']);
  tx.insert('audit',{...record('original'),notes:'a'.repeat(200000)},['unique']);
});
console.log(server.address().port);
process.stdin.once('data',async()=>{
  await store.transaction(tx=>{
    assert.equal(tx.get('session','session'),undefined);
    assert.equal(tx.get('audit','original').notes.length,200000);
    assert.ok(tx.get('audit','competing'));
    assert.equal(tx.get('audit','rust').detail,'retained');
    assert.equal(tx.get('audit','rollback'),undefined);
    tx.insert('session',record('replacement'),['binding']);
  });
  assert.ok(pages>0 && !race && !uncertain);
  client.destroy();
  server.close();
  process.stdin.destroy();
});
