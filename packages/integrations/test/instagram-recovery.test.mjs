import test from 'node:test';
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {recoverInstagramPublication} from '../dist/index.js';
const command={scope:{tenantId:'tenant',creatorId:'creator',cellId:'cell'},actorId:'actor',operationId:'recovery',publication:{id:'pub',workId:'work',accountId:'account',revision:1,status:'unknown',publishingConfirmed:true,placement:'IMAGE',captionSha256:createHash('sha256').update('caption').digest('hex')},remoteMediaId:'123',confirmed:true};
function fixture(overrides={}){const calls=[];return {calls,port:{async authorize(c){calls.push(['authorize',c]);},async listOwnedMedia(c,cursor){calls.push(['list',cursor]);return {ids:['123']};},async getMedia(){return {id:'123',caption:'caption',mediaType:'IMAGE'};},async commit(c,media){calls.push(['commit',c,media]);},...overrides}};}
test('adopts only matching owned media and rechecks authorization before the atomic commit',async()=>{
 const f=fixture();assert.deepEqual(await recoverInstagramPublication(f.port,command),{remoteId:'123',idempotent:false});assert.deepEqual(f.calls.map(c=>c[0]),['authorize','list','authorize','commit']);assert.equal(f.calls.at(-1)[1].publication.revision,1);
});
test('unverified ownership and repeated or oversized catalogue pages cannot adopt',async()=>{
 for(const response of [{ids:[],nextCursor:'same'},{ids:Array(51).fill('123')},{ids:[]}]){const f=fixture({async listOwnedMedia(){return response;}});await assert.rejects(recoverInstagramPublication(f.port,command),/OWNERSHIP/);assert.equal(f.calls.some(c=>c[0]==='commit'),false);}
});
test('a different media ID, caption or placement cannot be adopted',async()=>{
 for(const media of [{id:'456',caption:'caption',mediaType:'IMAGE'},{id:'123',caption:'other',mediaType:'IMAGE'},{id:'123',caption:'caption',mediaType:'VIDEO'}]){const f=fixture({async getMedia(){return media;}});await assert.rejects(recoverInstagramPublication(f.port,command),/INTENT_MISMATCH/);assert.equal(f.calls.some(c=>c[0]==='commit'),false);}
});
test('scope/confirmation failures and mid-flight permission revocation prevent commits',async()=>{
 for(const changed of [{...command,confirmed:false},{...command,scope:{}},{...command,publication:{...command.publication,placement:'invalid'}}])await assert.rejects(recoverInstagramPublication(fixture().port,changed),/Invalid scoped/);
 let checks=0;const f=fixture({async authorize(){if(++checks===2)throw Error('revoked');}});await assert.rejects(recoverInstagramPublication(f.port,command),/revoked/);assert.equal(f.calls.some(c=>c[0]==='commit'),false);
});
test('idempotent live replay performs no provider work; ambiguous adoption is not retried',async()=>{
 const f=fixture();assert.equal((await recoverInstagramPublication(f.port,{...command,publication:{...command.publication,status:'live',remoteId:'123'}})).idempotent,true);assert.equal(f.calls.length,1);
 let writes=0;const uncertain=fixture({async commit(){writes++;throw Error('unknown commit');}});await assert.rejects(recoverInstagramPublication(uncertain.port,command),/unknown commit/);assert.equal(writes,1);
});
