import {CommerceService} from "../../../../packages/commerce/dist/index.js";
import {SqliteCommerceStore} from "../../../../adapters/local/dist/index.js";
const store=new SqliteCommerceStore("tenant",process.argv[2],"x".repeat(32));
const actor={ownerId:"writer",subjectId:"admin"};
const scope={deploymentId:"tenant",ownerId:"writer",environment:"sandbox",createdAt:"2024-01-31T12:34:56.789Z",updatedAt:"2024-01-31T12:34:56.789Z"};
const service=new CommerceService({store,tokenKey:"x".repeat(32),publicBaseUrl:"https://shop.example.test",authorizeCreator:async()=>{}});
await store.transaction(tx=>{
 for(const [id,objectId] of [["file","source"],["zip","built"],["pending",""]]){
  tx.insert("asset",{...scope,id,objectId,state:objectId?"available":"preparing",byteLength:1});
 }
 tx.insert("asset",{...scope,id:"foreign",ownerId:"other",byteLength:900});
 tx.insert("offer",{...scope,id:"offer",files:["file"]});
 for(const id of ["zip","pending"])tx.insert("package",{...scope,id,assetId:id,offerVersionId:"offer",state:"ready"});
});
if(process.argv[3]){
 const expected=[];
 for(const flag of [false,true]){
  await service.setAssetAvailability(actor,"file",flag);
  expected.push(await store.transaction(tx=>["package","asset"].map(kind=>Object.fromEntries(tx.list(kind).filter(r=>r.ownerId==="writer").map(r=>[r.id,r.state])))));
 }
 console.log(JSON.stringify(expected));
}
store.close();
