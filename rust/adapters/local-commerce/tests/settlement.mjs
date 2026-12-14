import { CommerceService } from "../../../../packages/commerce/dist/index.js";
import { SqliteCommerceStore } from "../../../../adapters/local/dist/index.js";

const at="2024-01-31T12:34:56.789Z";
const scope={deploymentId:"tenant",ownerId:"writer",environment:"sandbox"};
const money={merchantId:"seller",currency:"USD",connectionId:"app",amountMinor:1200};
const benefits=[
  {type:"gallery",resourceId:"book"},{type:"download",resourceId:"file"},
  {type:"package",resourceId:"bundle"},{type:"discord_role",resourceId:"role",guildId:"guild",roleId:"role"}
];
const now=()=>new Date(at);
const results=[];
for(const [index,path] of process.argv.slice(2).entries()){
  let verified=false;
  const store=new SqliteCommerceStore("tenant",path,"x".repeat(32));
  const service=new CommerceService({store,now,tokenKey:"x".repeat(32),publicBaseUrl:"https://shop.example.test",
    markVerified:async()=>{verified=true;}});
  const {id:customerId}=await service.customerProfile("member");
  const scenarios=[];
  for(const mode of ["static","collection","month","year","review","reversal"]){
    const recurring=mode==="month"||mode==="year";
    const version=mode+"-version";
    const offer={...scope,...money,id:version,offerId:mode,version:1,title:"Book",benefits,files:["file"],published:false,
      ...(mode==="collection"?{collectionRoots:["book"]}:{}),...(recurring?{billing:mode}:{durationSeconds:3600})};
    const order={...scope,...money,id:mode,customerId,reference:"ref-"+mode,providerOrderId:"remote-"+mode,
      offerVersionId:version,state:"pending",captureRequestId:"stable-"+mode,...(recurring?{billing:mode,providerPlanId:"plan"}:{})};
    await store.transaction(tx=>{
      tx.insert("checkout",order);
      tx.insert("offer",offer);
      if(mode==="collection")tx.insert("offer",{...offer,id:"latest",version:2,amountMinor:5000,files:["new"],benefits:[benefits[0]]});
      tx.insert("event",{...scope,id:"event-"+mode,connectionId:"app",verification:"verified"});
    });
    const evidence={captureId:"capture-"+mode,merchantId:"seller",currency:"USD",paidMinor:1200,refundedMinor:0,status:"completed",
      updatedAt:at,buyerEmail:"Reader@Example.test",reference:order.reference,orderId:order.providerOrderId,
      ...(recurring?{subscriptionInterval:mode,subscriptionPlanId:"plan",paidAt:mode==="year"?"2020-02-29T00:00:00Z":at}:{})};
    const refund={id:"refund-1",state:"COMPLETED",amountMinor:400};
    const cases={
      static:[{status:"pending"},{},{},{status:"failed",updatedAt:"2024-01-01T00:00:00Z"},
        {refunds:[refund]},{refunds:[{...refund,state:"PENDING"}]},
        {refunds:[{...refund,id:"refund-2",amountMinor:800}]},{}],
      collection:[{},{}],month:[{subscriptionPlanId:"another"},{}],year:[{}],
      review:[{paidMinor:1201},{unsupported:true}],reversal:[{},{status:"reversed",dispute:"OPEN"},{}],
    };
    for(const patch of cases[mode])scenarios.push({mode,evidence:{...evidence,...patch}});
  }
  if(index===0){
    for(const {mode,evidence} of scenarios){
      verified=false;
      const payments=await service.reconcile(scope,"app",[evidence],"event-"+mode);
      const rows=await store.transaction(tx=>Object.fromEntries(["checkout","payment","refund","purchase","entitlement","asset","package","job","audit"].map(k=>[k,tx.list(k)])));
      results.push({mode,evidence,verified,payments,rows});
    }
  }
  store.close();
}
console.log(JSON.stringify(results));
