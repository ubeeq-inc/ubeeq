import {CommerceService} from "../../../../packages/commerce/dist/index.js";
import {SqliteCommerceStore} from "../../../../adapters/local/dist/index.js";
const store=new SqliteCommerceStore("tenant",process.argv[2],"x".repeat(32));
const actor={ownerId:"writer",subjectId:"admin"};
const scope={deploymentId:"tenant",ownerId:"writer",environment:"sandbox",createdAt:"2024-01-31T12:34:56.789Z",updatedAt:"2024-01-31T12:34:56.789Z"};
const service=new CommerceService({store,tokenKey:"x".repeat(32),publicBaseUrl:"https://shop.example.test",authorizeCreator:async()=>{}});
await store.transaction(tx=>{
 for(const [id,fields] of [["v1",{}],["v2",{version:2,financialOfferVersionId:"v1"}],["v3",{version:3,published:false}],
 ["foreign",{ownerId:"other"}],["different",{environment:"live"}],["another",{offerId:"other"}]]){
 tx.insert("offer",{...scope,id,offerId:"book",published:true,version:1,benefits:[{type:"gallery",resourceId:"books"}],...fields});
 }
 tx.insert("job",{...scope,id:"pending",leaseId:"private"});
});
if(process.argv[3]){
 await service.setOfferPublished(actor,"v2",false);
 await service.setOfferPublished(actor,"v3",true);
 const history=await service.creatorHistory(actor);
 history.audits=history.audits.map(({resourceId,actorId,action})=>({resourceId,actorId,action})).sort((a,b)=>a.resourceId.localeCompare(b.resourceId));
 history.offers.sort((a,b)=>a.id.localeCompare(b.id));
 console.log(JSON.stringify(history));
}
store.close();
