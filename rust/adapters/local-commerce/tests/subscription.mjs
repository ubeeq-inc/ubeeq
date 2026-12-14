import { CommerceService } from "../../../../packages/commerce/dist/index.js";
import { SqliteCommerceStore } from "../../../../adapters/local/dist/index.js";

for (const [i,path] of process.argv.slice(3).entries()) {
  const store = new SqliteCommerceStore("tenant",path,"x".repeat(32));
  const service = new CommerceService({store,tokenKey:"x".repeat(32),publicBaseUrl:"https://shop.example.test",
    now:()=>new Date("2024-01-31T12:34:56.789Z"),provider:{cancelSubscription:async()=>{}}});
  const {id:customerId}=await service.customerProfile("member");
  const scope={deploymentId:"tenant",ownerId:"writer",environment:"sandbox"};
  await store.transaction(tx=>tx.insert("checkout",{...scope,id:"order",customerId,state:"completed",
    billing:process.argv[2],providerOrderId:"I-1",reference:"ref",providerPlanId:"P-1",connectionId:"app",subscriptionState:"ACTIVE"}));
  if (i===0) {
    const reply=await service.cancelSubscription("member","order");
    const rows=await store.transaction(tx=>({order:tx.get("checkout","order"),audit:tx.list("audit")[0]}));
    delete rows.audit.id;
    console.log(JSON.stringify({...rows,reply}));
  }
  store.close();
}
