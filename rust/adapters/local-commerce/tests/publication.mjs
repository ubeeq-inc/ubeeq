import {CommerceService} from "../../../../packages/commerce/dist/index.js";
import {SqliteCommerceStore} from "../../../../adapters/local/dist/index.js";
const store=new SqliteCommerceStore("tenant",process.argv[2],"x".repeat(32));
const actor={ownerId:"writer",subjectId:"admin"};
const scope={deploymentId:"tenant",ownerId:"writer",environment:"sandbox",createdAt:"2024-01-31T12:34:56.789Z",updatedAt:"2024-01-31T12:34:56.789Z"};
const app={...scope,id:"app",merchantId:"seller",acceptsCheckouts:true,state:"configured"};
const service=new CommerceService({store,tokenKey:"x".repeat(32),publicBaseUrl:"https://shop.example.test",
 now:()=>new Date(scope.createdAt),authorizeCreator:async()=>{},assertEligible:async()=>{},connection:async()=>app});
await store.transaction(tx=>{
 tx.insert("offer",{...scope,id:"old",offerId:"book",version:3,slug:"book",published:true,benefits:[{type:"gallery",resourceId:"gallery"}]});
 for(const [id,publicPreview] of [["file",false],["preview",true]])tx.insert("asset",{...scope,id,state:"available",publicPreview});
 tx.insert("purchase",{...scope,id:"purchase",offerVersionId:"old",customerId:"buyer",state:"active"});
 tx.insert("entitlement",{...scope,id:"grant",purchaseId:"purchase",customerId:"buyer",state:"active",startsAt:scope.createdAt,benefit:{type:"gallery",resourceId:"gallery"},assetIds:["old-file"]});
});
if(process.argv[3]){
 const command={environment:"sandbox",requestId:"publish-1",offerId:"book",slug:"book",title:"Book",supportEmail:"Seller@Example.test",currency:"USD",amountMinor:400,
 benefits:[{type:"gallery",resourceId:"gallery"},{type:"package",resourceId:"bundle"}],collectionRoots:["gallery","gallery"],files:["file","file"],previews:["preview"],terms:"Terms"};
 const published=await service.publishOffer(actor,command);
 await service.publishOffer(actor,command);
 const snapshot=await store.transaction(tx=>Object.fromEntries(["offer","purchase","entitlement","package","job"].map(k=>[k,tx.list(k).sort((a,b)=>a.id.localeCompare(b.id))])));
 console.log(JSON.stringify({command,app,published,snapshot}));
}
store.close();
