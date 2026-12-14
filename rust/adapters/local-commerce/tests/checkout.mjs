import { CommerceService } from "../../../../packages/commerce/dist/index.js";
import { SqliteCommerceStore } from "../../../../adapters/local/dist/index.js";

const now = new Date("2024-01-31T12:34:56.789Z");
for (const [i,path] of process.argv.slice(2).entries()) {
  const store = new SqliteCommerceStore("tenant",path,"x".repeat(32));
  const service = new CommerceService({store,tokenKey:"x".repeat(32),publicBaseUrl:"https://shop.example.test",now:()=>now});
  const {id:customerId}=await service.customerProfile("member");
  const scope={deploymentId:"tenant",ownerId:"writer",environment:"sandbox"};
  await store.transaction(tx=>{
    tx.insert("offer",{...scope,id:"version",slug:"photos"});
    tx.insert("checkout",{...scope,id:"order",customerId,offerVersionId:"version",state:"pending",captureRequestId:"original"});
    tx.insert("payment",{...scope,id:"payment",checkoutId:"order"});
    tx.insert("purchase",{...scope,id:"sale",customerId,paymentId:"payment",state:"active"});
    tx.insert("entitlement",{...scope,id:"grant",customerId,purchaseId:"sale",state:"active",benefit:{type:"gallery"},startsAt:now.toISOString()});
  });
  if (i===0) {
    const status=await service.order("member","order");
    const capture=await service.capture("member","order");
    const job=await store.transaction(tx=>tx.list("job").find(j=>j.kind==="capture"));
    await store.transaction(tx=>tx.put("job",{...job,state:"failed",attempts:3,lastError:"timeout",dueAt:"2099-01-01T00:00:00.000Z"}));
    await service.capture("member","order");
    const retry=await store.transaction(tx=>tx.get("job",job.id));
    console.log(JSON.stringify({status:{...status,purchasePageUrl:"/buy/writer/photos?environment=sandbox"},capture,job,retry}));
  }
  store.close();
}
