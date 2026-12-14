import {CommerceService} from "../../../../packages/commerce/dist/index.js";
import {SqliteCommerceStore} from "../../../../adapters/local/dist/index.js";
const store=new SqliteCommerceStore("tenant",process.argv[2],"x".repeat(32));
const actor={ownerId:"writer",subjectId:"admin"};
const scope={deploymentId:"tenant",ownerId:"writer",environment:"sandbox",createdAt:"2024-01-31T12:34:56.789Z",updatedAt:"2024-01-31T12:34:56.789Z"};
const service=new CommerceService({store,tokenKey:"x".repeat(32),publicBaseUrl:"https://shop.example.test",
 now:()=>new Date(scope.createdAt),authorizeCreator:async()=>{},assertEligible:async()=>{}});
await store.transaction(tx=>{
 tx.insert("offer",{...scope,id:"v",offerId:"book",version:1,billing:"month",files:["f"],benefits:[{type:"gallery",resourceId:"gallery"}]});
 tx.insert("purchase",{...scope,id:"p",buyerEmail:"buyer@example.test",state:"active"});
 tx.insert("customer",{...scope,id:"customer",ownerId:"customer",environment:"live",verifiedEmails:[]});
});
if(process.argv[3]){
 const input={offerVersionId:"v",recipientEmail:"Buyer@Example.test",months:3,requestId:"gift-request"};
 const gift=await service.giftOffer(actor,input);
 await service.giftOffer(actor,input);
 const job=await store.transaction(tx=>tx.list("job")[0]);
 console.log(JSON.stringify({input,gift,job}));
}
store.close();
