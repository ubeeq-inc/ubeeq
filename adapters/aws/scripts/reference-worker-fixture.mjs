// Observe append-only evidence on a single temporary DynamoDB Local table.
import {DynamoDBClient} from '@aws-sdk/client-dynamodb';
import {DynamoDBDocumentClient,ScanCommand} from '@aws-sdk/lib-dynamodb';
import {migrationTable} from './migration-fixture.mjs';

export function workerDatabase(address){
  const local=migrationTable(address,{regional:true});
  const db=DynamoDBDocumentClient.from(new DynamoDBClient({
    region:local.region,endpoint:local.endpoint.origin,credentials:local.credentials,
  }));
  return {...local,
    async evidence(){
      const rows=[];
      let start;
      do{
        const page=await db.send(new ScanCommand({TableName:local.table,ConsistentRead:true,ExclusiveStartKey:start}));
        rows.push(...page.Items.filter(item=>item.sk==='record'));
        start=page.LastEvaluatedKey;
      }while(start);
      return rows;
    },
    async close(){db.destroy();await local.close();},
  };
}
