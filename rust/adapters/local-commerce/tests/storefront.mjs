import {CommerceService} from "../../../../packages/commerce/dist/index.js";
import {SqliteCommerceStore} from "../../../../adapters/local/dist/index.js";
const store=new SqliteCommerceStore("tenant",process.argv[2],"x".repeat(32));
const scope={deploymentId:"tenant",ownerId:"writer",environment:"sandbox",createdAt:"2024-01-31T12:34:56.789Z",updatedAt:"2024-01-31T12:34:56.789Z"};
const app={...scope,id:"connection",merchantId:"secret-seller",clientId:"secret-client",revision:1,state:"configured",acceptsCheckouts:true};
await store.withLock(app,()=>store.save(app,0,{actorId:"fixture",action:"setup",at:scope.createdAt}));
const service=new CommerceService({store,tokenKey:"x".repeat(32),publicBaseUrl:"https://shop.example.test",
  assertEligible:async()=>{},assertOfferEligible:async(_,offer)=>{if(offer.id==="held")throw Error("held");},
  connection:async(owner,env,id)=>{if(id!==app.id)throw Error("unavailable");return app;}});
await store.transaction(tx=>{
 const offer={...scope,merchantId:app.merchantId,connectionId:app.id,version:1,published:true,title:"Book",
   slug:"book",amountMinor:400,currency:"USD",benefits:[{type:"gallery",resourceId:"gallery"}],
   files:["file","missing"],previews:["sample"],external:{url:"https://shop.example.test/item",mappingId:"sku",validatedAt:scope.createdAt}};
 for(const [id,offerId,changes] of [
   ["a","book",{}],["b","hidden",{}],["c","inactive",{connectionId:"missing"}],
   ["d","hidden",{version:2,published:false}],["e","book",{version:2,amountMinor:550}],
   ["f","other",{ownerId:"other"}],["g","different",{environment:"live"}],["held","held",{}],
   ["unproven","new",{external:{mappingId:"new",url:"https://shop.example.test/new"}}]
 ])tx.insert("offer",{...offer,id,offerId,...changes});
 for(const [id,publicPreview,state] of [["file",false,"available"],["sample",true,"available"],["removed",true,"unavailable"]]){
    tx.insert("asset",{...scope,id,publicPreview,state,label:"Book.pdf",objectId:"secret-object"});
 }
});
console.log(JSON.stringify(await service.storefront("writer","sandbox")));
store.close();
