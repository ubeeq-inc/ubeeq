import {CommerceService} from "../../../../packages/commerce/dist/index.js";
import {SqliteCommerceStore} from "../../../../adapters/local/dist/index.js";
import assert from "node:assert/strict";
const now=new Date("2024-01-31T12:34:56.789Z"), at=now.toISOString();
const scope={deploymentId:"tenant",ownerId:"writer",environment:"sandbox",createdAt:at,updatedAt:at};
const app={...scope,id:"app",revision:1,state:"configured",acceptsCheckouts:true,merchantId:"seller",credentialReference:"tenant/test"};
for(const [index,path] of process.argv.slice(2).entries()){
 const store=new SqliteCommerceStore("tenant",path,"x".repeat(32));
 const service=new CommerceService({store,now:()=>now,publicBaseUrl:"https://shop.example.test",tokenKey:"x".repeat(32),
   connection:async()=>app,withConnectionLock:async(_,fn)=>fn(),assertEligible:async()=>{},
   volumeDiscountCollections:async()=>["z","a","a"]});
 if(process.env.READ_BACK){
   const order=await service.checkout("member","volume","checkout-key");
   assert.equal(order.amountMinor,752);
   assert.equal(order.state,"creating");
   assert.equal((await store.transaction(tx=>tx.list("checkout"))).length,1);
   store.close();continue;
 }
 await store.withLock(app,()=>store.save(app,0,{actorId:"fixture",action:"setup",at}));
 const {id:customerId}=await service.customerProfile("member");
 await store.transaction(tx=>{
   tx.put("customer",{...tx.get("customer",customerId),verifiedEmails:["reader@example.test"]});
   for(const id of ["volume","a","z","annual","external"]){
     tx.insert("offer",{...scope,id,offerId:id,title:id,version:1,currency:"USD",amountMinor:1003,connectionId:"app",published:true,files:[],
       benefits:[{type:"gallery",resourceId:id}],...(id==="annual"?{billing:"year"}:{}),...(id==="external"?{external:{mappingId:"sku"}}:{})});
   }
   tx.insert("gift",{...scope,id:"gift",offerVersionId:"z",recipientEmail:"reader@example.test",state:"pending"});
   tx.insert("purchase",{...scope,id:"purchase",paymentId:"paid",customerId,offerVersionId:"a",state:"active"});
   tx.insert("entitlement",{...scope,id:"access",purchaseId:"purchase",customerId,state:"active",startsAt:at,benefit:{type:"gallery",resourceId:"a"}});
 });
 if(!index){
    const quote=await service.quote("member","volume");
    const order=await service.checkout("member","volume","checkout-key",quote.amountMinor);
    const job=await store.transaction(tx=>tx.list("job").find(j=>j.kind==="create_order"));
    const rate=await store.transaction(tx=>tx.list("rate").find(r=>r.count===1));
    console.log(JSON.stringify({quote,order,job,rate}));
 }
 store.close();
}
