// Local-only DynamoDB fixture for the migration operator, worker and regional cells.
import {randomUUID} from 'node:crypto';
import {DynamoDBClient,CreateTableCommand,DeleteTableCommand} from '@aws-sdk/client-dynamodb';
import {DynamoDBDocumentClient,PutCommand,GetCommand,DeleteCommand} from '@aws-sdk/lib-dynamodb';

export function migrationTable(address, {regional=false}={}) {
  const endpoint = new URL(address);
  if (endpoint.href !== 'http://127.0.0.1:'+endpoint.port+'/') {
    throw Error('A loopback DynamoDB Local endpoint with an explicit port is required.');
  }
  const credentials = {accessKeyId:'DUMMYLOCALTEST',secretAccessKey:'DUMMYLOCALTEST'};
  const region = 'us-east-1';
  const table = 'migration-fixture-'+randomUUID();
  const db = DynamoDBDocumentClient.from(new DynamoDBClient({endpoint:endpoint.origin,region,credentials}));
  let created = false;
  return {
    table, region, endpoint, credentials,
    async open() {
      await db.send(new CreateTableCommand({
        TableName:table, BillingMode:'PAY_PER_REQUEST',
        KeySchema:[{AttributeName:'pk',KeyType:'HASH'},{AttributeName:'sk',KeyType:'RANGE'}],
        ...(regional ? {GlobalSecondaryIndexes:[{
          IndexName:'repository-id-index',
          KeySchema:[{AttributeName:'repository',KeyType:'HASH'},{AttributeName:'id',KeyType:'RANGE'}],
          Projection:{ProjectionType:'ALL'},
        }]} : {}),
        AttributeDefinitions:(regional?['pk','sk','repository','id']:['pk','sk']).map(AttributeName=>({AttributeName,AttributeType:'S'})),
      }));
      created = true;
    },
    put: Item=>db.send(new PutCommand({TableName:table,Item})),
    remove: Key=>db.send(new DeleteCommand({TableName:table,Key})),
    async get(pk,sk) {
      return (await db.send(new GetCommand({TableName:table,Key:{pk,sk},ConsistentRead:true}))).Item;
    },
    async close() {
      try {
        if (created) await db.send(new DeleteTableCommand({TableName:table}));
      } finally {
        db.destroy();
      }
    },
  };
}
