import {CommerceService} from "../../../../packages/commerce/dist/index.js";
import {SqliteCommerceStore} from "../../../../adapters/local/dist/index.js";
const store=new SqliteCommerceStore("tenant",process.argv[2],"x".repeat(32));
const now="2024-01-31T12:34:56.789Z";
const scope={deploymentId:"tenant",ownerId:"writer",environment:"sandbox",createdAt:now,updatedAt:now};
await store.transaction(tx=>{
  tx.insert("customer",{...scope,id:"buyer",ownerId:"buyer",environment:"live",discordUserId:"111"});
  tx.insert("entitlement",{...scope,id:"grant",customerId:"buyer",state:"active",startsAt:now,
    benefit:{type:"discord_role",resourceId:"10:20",guildId:"10",roleId:"20"}});
});
if(process.argv[3]){
  const locks=[],writes=[];
  const service=new CommerceService({store,tokenKey:"x".repeat(32),publicBaseUrl:"https://shop.example.test",
    now:()=>new Date(now),withConnectionLock:async(scope,fn)=>{locks.push(scope.ownerId);return fn();},
    discord:{member:async()=>({roles:[]}),validateRoles:async()=>{},addRole:async(...args)=>writes.push(args)}});
  await service.schedule();
  const job=await store.transaction(tx=>tx.list("job")[0]);
  await service.runNextJob("worker");
  const role=await store.transaction(tx=>tx.list("discordRole")[0]);
  console.log(JSON.stringify({job,role,locks,writes}));
}
store.close();
