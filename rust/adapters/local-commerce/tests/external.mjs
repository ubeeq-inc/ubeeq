import {CommerceService} from "../../../../packages/commerce/dist/index.js";
import {SqliteCommerceStore} from "../../../../adapters/local/dist/index.js";
import {createHash,createHmac} from "node:crypto";
import assert from "node:assert/strict";
const at="2024-01-31T12:34:56.789Z";
const key="x".repeat(32);
const hash=parts=>createHash("sha256").update(JSON.stringify(parts)).digest("hex");
const scope={deploymentId:"tenant",ownerId:"writer",environment:"sandbox",createdAt:at,updatedAt:at};
const app={...scope,id:"app",clientId:"client",merchantId:"seller",webhookId:"WH",credentialReference:"tenant/test",state:"connected",revision:1};
const offer={...scope,connectionId:"app",merchantId:"seller",currency:"USD",amountMinor:1200,
  version:1,published:false,files:["file"],benefits:[{type:"download",resourceId:"file"}]};
const baseline={merchantId:"seller",currency:"USD",paidMinor:1200,refundedMinor:0,status:"completed",updatedAt:at,buyerEmail:"Reader@Example.test"};
const cases=[
  ["first","mapped"],["first","legacy"],["legacy","legacy"],["missing","unknown"],["ambiguous","duplicate"],
  ["price","mapped",{paidMinor:1100}],["email","mapped",{buyerEmail:undefined}],["unsupported","mapped",{unsupported:true}],
  ["first","mapped",{status:"partially_refunded",refunds:[{id:"R",state:"COMPLETED",amountMinor:200}]}],
  ["first","mapped",{status:"reversed"}],["first","mapped"]
];
if(process.argv[2]==="--redeem"){
  const store=new SqliteCommerceStore("tenant",process.argv[3],key);
  const service=new CommerceService({store,tokenKey:key,now:()=>new Date(at),publicBaseUrl:"https://local.example.test"});
  const proofs=await store.transaction(tx=>tx.list("claim"));
  assert.equal(proofs.length,2);
  await service.attachAccountCustomer("member","user","reader@example.test");
  for(const proof of proofs){
    const token=createHmac("sha256",key).update(JSON.stringify(["tenant","claim",proof.id])).digest("base64url");
    assert.equal(proof.tokenHash,createHash("sha256").update(token).digest("hex"));
    const purchase=await store.transaction(tx=>tx.get("purchase",proof.purchaseId));
    const redeem=()=>service.redeemClaim("member",proof.id,token);
    if(purchase.state==="active"){
      await assert.rejects(service.redeemClaim("stranger",proof.id,token),e=>e.code==="purchase_email_verification_required");
      assert.deepEqual(await redeem(),{purchaseId:purchase.id});
    }
    await assert.rejects(redeem(),e=>e.code==="invalid_claim");
  }
  store.close();
  process.exit(0);
}
const output=[];
for(const [index,path] of process.argv.slice(2).entries()){
  const store=new SqliteCommerceStore("tenant",path,key);
  const service=new CommerceService({store,tokenKey:key,now:()=>new Date(at),markVerified:async()=>{},publicBaseUrl:"https://local.example.test"});

  await store.withLock(app,()=>store.save(app,0,{actorId:"test",action:"setup",at}));
  await store.transaction(tx=>{
    for(const [id,sku] of [["book","mapped"],["old","legacy"],["one","duplicate"],["two","duplicate"]]){
      tx.insert("offer",{...offer,id,offerId:id,external:{mappingId:sku,validatedAt:at}});
    }
    const id=hash(["external-mapping","tenant","writer","sandbox","seller","mapped"]);
    tx.insert("externalMapping",{...scope,id,merchantId:"seller",mappingId:"mapped",offerVersionId:"book",evidenceId:"proof"},[id]);
  });
  for(const [step,[captureId,mappingId,changes]] of cases.entries()){
    const eventId="EV-"+step;
    const eventType=changes?.status==="reversed"?"PAYMENT.CAPTURE.REVERSED":"PAYMENT.CAPTURE.COMPLETED";
    const rawBody=Buffer.from(JSON.stringify({id:eventId,event_type:eventType,resource:{id:captureId}}));
    const evidence={...baseline,captureId,mappingId,orderId:"O-"+captureId,...changes};
    await store.acceptEvent({connection:app,eventId,eventType,rawBody,receivedAt:new Date(Date.parse(at)-1000+step).toISOString()});
    if(!index){
      await service.reconcile(scope,"app",[evidence],hash(["app","sandbox",eventId]));
      const records=await store.transaction(tx=>Object.fromEntries(["payment","purchase","entitlement","refund","claim","audit","job"].map(k=>[k,tx.list(k).filter(r=>k!=="job"||r.kind==="claim_email")])));
      output.push({evidence,records});
    }
  }
  store.close();
}
console.log(JSON.stringify(output));
