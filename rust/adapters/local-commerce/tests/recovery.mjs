// Use the SDK's migrations, actual credential writer and encrypted Commerce codec.
import { LocalSqliteDatabase, LocalIdentityAdapter, SqliteCommerceStore } from "../../../../adapters/local/dist/index.js";
import { createCustomerAccounts } from "../../../../packages/commerce-runtime/dist/index.js";
import { CommerceService } from "../../../../packages/commerce/dist/index.js";
import { join } from "node:path";
import { readFileSync } from "node:fs";
import { randomUUID } from "node:crypto";

const [directory,kind]=process.argv.slice(2);
const key="synthetic-member-fixture-for-local-tests";
const file=join(directory,"commerce.sqlite");
if (kind==="inspect") {
  const store=new SqliteCommerceStore("tenant",file,key);
  console.log(JSON.stringify(await inspect(store)));
  store.close();
} else {
  const local=new LocalSqliteDatabase({
    databasePath: join(directory,"sdk.sqlite"),
    dataDirectory: directory,
    cellId: "test",
  });
  const identity=new LocalIdentityAdapter(local);
  const provider=identity.customerAccounts;
  const email="reader@example.invalid";
  function runtime(path,profile) {
    const store=new SqliteCommerceStore("tenant",path,key);
    const service=new CommerceService({store,tokenKey:key,publicBaseUrl:"http://localhost"});
    const accounts=createCustomerAccounts({
      identity,identityProvider:provider,tenantId:"tenant",
      ordinaryCustomer:async()=>true,
      getUserProfile:async()=>profile,
      createUserProfileIfAbsent:async()=>profile,
      passwordAuthority:async(_,accept)=>accept(),
    },{store,service});
    return {store,service,accounts};
  }
  if (kind==="verify") {
    const password=readFileSync(0,"utf8");
    const user=await provider.findByEmail(email);
    const {store,accounts}=runtime(file,{userId:user.userId,username:"reader",status:"active"});
    const result=await accounts.passwordSignIn(email,password);
    const auth=await accounts.resolveAuth(result.token);
    if (auth?.id!==user.userId) throw Error("unexpected authenticated identity");
    store.close();
    local.close();
    console.log(JSON.stringify({accepted:!!result}));
    process.exitCode=result?0:1;
  } else {
    const {userId}=await provider.provisionVerifiedEmail(email);
    const first=randomUUID(), second=randomUUID();
    const fresh=kind==="fresh";
    const initial=fresh?undefined:await provider.setInitialPassword(userId,first);
    const prior=fresh?undefined:await identity.authenticate({email,password:first});
    const effect=kind==="change"?await provider.changePassword(userId,first,second):initial;
    const sdk=fresh?undefined:await identity.authenticate({email,password:kind==="change"?second:first});
    const profile={userId,username:"reader",status:"active"};
    async function fixture(path,reference){
      const {store,service,accounts}=runtime(path,profile);
      const subject=await accounts.commerceSubjectForAuth({id:userId});
      const {token}=await service.issueAccountSession(subject,userId);
      const {token:other}=await service.issueAccountSession(subject,userId);
      await store.transaction(tx=>{
        const row=tx.list("memberAccount")[0];
        row.passwordSetupRequired=fresh||kind==="initial";
        if (!fresh) row.customerAccountLifecycle.password={
          id:effect.operationId,userId,kind,sessionId:token.split(".")[0],
          startedAt:effect.appliedAt,phase:kind==="change"?"unknown":"prepared",
        };
        tx.put("memberAccount",row);
      });
      const result=reference?{auth:await accounts.resolveAuth(token),state:await inspect(store)}:{token,other};
      store.close();
      return result;
    }
    const data=await fixture(file,false);
    const reference=await fixture(":memory:",true);
    console.log(JSON.stringify({...data,reference,profile,sdk:sdk?.token,prior:prior?.token,first}));
    local.close();
  }
}
async function inspect(store){
  return store.transaction(tx=>{
    const member=tx.list("memberAccount")[0];
    const {phase,effect}=member.customerAccountLifecycle.password??{};
    return {phase,effect,setup:member.passwordSetupRequired,sessions:tx.list("session").length};
  });
}
