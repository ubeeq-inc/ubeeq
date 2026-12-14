// Run after the workspace build with a disposable DynamoDB Local endpoint.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { DynamoDBClient, CreateTableCommand, DeleteTableCommand } from '@aws-sdk/client-dynamodb';
import { DynamoDBDocumentClient } from '@aws-sdk/lib-dynamodb';
import { AwsJobQueue } from '@ubeeq/adapter-aws';

const endpoint = process.env.TEST_DYNAMODB_ENDPOINT;
assert.match(endpoint, /^http:\/\/127\.0\.0\.1:\d+$/);
const raw = new DynamoDBClient({endpoint, region:'us-east-2', maxAttempts:1,
  credentials:{accessKeyId:'SYNTHETIC',secretAccessKey:'SYNTHETIC'}});
const tableName = 'dispatch-test-' + randomUUID();
const keys = (partition, sort) => [
  {AttributeName:partition,KeyType:'HASH'}, {AttributeName:sort,KeyType:'RANGE'}
];
let created = false;
try {
  await raw.send(new CreateTableCommand({
    TableName:tableName, BillingMode:'PAY_PER_REQUEST', KeySchema:keys('pk','sk'),
    AttributeDefinitions:['pk','sk','repository','id'].map(AttributeName=>({AttributeName,AttributeType:'S'})),
    GlobalSecondaryIndexes:[{IndexName:'repository-id-index',KeySchema:keys('repository','id'),Projection:{ProjectionType:'ALL'}}]
  }));
  created = true;
  const jobs = new AwsJobQueue(DynamoDBDocumentClient.from(raw),{tableName,cellId:'local'},
    {async send(){return {}; }},'http://localhost/unused');
  const enqueue = (type, payload, cellId='local') => jobs.enqueue({
    cellId, type, idempotencyKey:type, maxAttempts:3, correlationId:'original-trace',
    availableAt:'2025-12-31T23:59:59.000Z', payload:{workspaceId:'workspace',...payload}
  });
  const foreign = await enqueue('website.deploy',{attemptId:'other'},'elsewhere');
  const build = await enqueue('website.build',{buildId:'build'});
  const deployment = await enqueue('website.deploy',{attemptId:'attempt'});
  execFileSync('cargo',['test','--offline','--locked','--test','dispatch','--','--ignored'],{
    cwd:new URL('../../../rust/adapters/aws-jobs/',import.meta.url), stdio:'inherit',
    env:{...process.env, TEST_DISPATCH_TABLE:tableName}
  });
  assert.deepEqual(await jobs.get(foreign.id),foreign);
  const completed = await jobs.get(build.id);
  assert.equal(completed.state,'completed');
  assert.equal(completed.correlationId,'original-trace');
  const pending = await jobs.get(deployment.id);
  assert.equal(pending.state,'retry_scheduled');
  assert.equal(pending.lastError.code,'website_reconciliation_pending');
  assert.equal(pending.availableAt,'2026-01-01T00:00:30.000Z');
  assert.equal(pending.attempt,1);
  assert.equal(pending.correlationId,'original-trace');
  assert.deepEqual(pending.payload,deployment.payload);
  assert.deepEqual(await enqueue('website.deploy',{attemptId:'attempt'}),pending);
  console.log('Verified original queue claims, deployment retry, build completion, replay and cell isolation.');
} finally {
  if (created) await raw.send(new DeleteTableCommand({TableName:tableName}));
  raw.destroy();
}
