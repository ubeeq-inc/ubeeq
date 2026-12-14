import assert from "node:assert/strict";
import {CommerceService} from "../../../../packages/commerce/dist/index.js";
import {SqliteCommerceStore} from "../../../../adapters/local/dist/index.js";

const store=new SqliteCommerceStore("tenant",process.argv[2],"x".repeat(32));
const [session,state]=process.argv.slice(3);
const roles=[{id:"20",name:"Reader"}];
const service=new CommerceService({
  store,tokenKey:"x".repeat(32),publicBaseUrl:"https://shop.example.test",
  now:()=>new Date("2024-01-31T12:34:56.789Z"),
  authorizeCreator:async actor=>assert.deepEqual(actor,{subjectId:"alice",ownerId:"writer"}),
  discordTokens:{read:async reference=>{assert.equal(reference,"tenant/ref");return "fixture";}},
  discord:{
    validateGuild:async (token,id)=>{assert.equal(token,"fixture");assert.equal(id,"10");},
    roles:async()=>roles
  }
});
try {
  assert.deepEqual(await service.discordSetupRoles({subjectId:"alice",ownerId:"writer"},session,"10"),roles);
  await assert.rejects(service.discordFlow("alice",state),{code:"invalid_oauth_state"});
} finally {
  store.close();
}
