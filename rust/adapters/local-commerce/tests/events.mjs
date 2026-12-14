import {CommerceService} from "../../../../packages/commerce/dist/index.js";
import {SqliteCommerceStore} from "../../../../adapters/local/dist/index.js";
const now=()=>new Date("2024-01-31T12:34:56.789Z");
const connection={deploymentId:"tenant",ownerId:"creator",environment:"sandbox",id:"app"};
const scope={...connection,connectionId:connection.id,createdAt:now().toISOString(),updatedAt:now().toISOString()};
if(process.argv[2]==="--read"){
  const store=new SqliteCommerceStore("tenant",process.argv[3],"x".repeat(32));
  const rows=await store.transaction(tx=>tx.list("event"));
  if(rows.length!==7||rows.some(e=>JSON.parse(e.payload).id!==e.eventId))throw Error("payload mismatch");
  const app=await store.get("tenant","app");
  if(app.revision!==3||app.state!=="verified"||(await store.connectionAudits("creator")).length!==3)throw Error("verification mismatch");
  store.close();
  process.exit(0);
}
const snapshots=[];
for (const [index,path] of process.argv.slice(2).entries()){
  const store=new SqliteCommerceStore("tenant",path,"x".repeat(32));
  const service=new CommerceService({store,now,tokenKey:"x".repeat(32),publicBaseUrl:"https://shop.example.test"});
  await store.withLock(connection,()=>store.save({...scope,merchantId:"seller",clientId:"client",credentialReference:"tenant/fixture",state:"connected",webhookId:"WH",revision:1},0,{at:now().toISOString(),action:"setup",actorId:"fixture"}));
  const cases=[
    ["approved","CHECKOUT.ORDER.APPROVED","pending"],
    ["revoked","CHECKOUT.PAYMENT-APPROVAL.REVERSED","pending"],
    ["paid","CHECKOUT.PAYMENT-APPROVAL.REVERSED","completed"],
    ["late","CHECKOUT.ORDER.APPROVED","completed"]
  ];
  for(const [i,[id,eventType,state]] of cases.entries()){
    await store.transaction(tx=>tx.insert("checkout",{...scope,id,state,providerOrderId:"order-"+id}));
    const rawBody=Buffer.from(JSON.stringify({id,event_type:eventType,resource:{id:"order-"+id}}));
    await store.acceptEvent({connection,eventId:id,eventType,rawBody,receivedAt:new Date(+now()-10000+i).toISOString()});
  }
  if(!index)for(const row of cases){
    const job=await service.runNextJob("worker");
    if(job.kind!=="event"||job.state!=="done")throw Error("unexpected job");
    snapshots.push(await store.transaction(tx=>Object.fromEntries(["event","checkout","job","payment","entitlement"].map(kind=>[kind,tx.list(kind)]))));
  }
  store.close();
}
console.log(JSON.stringify(snapshots));
