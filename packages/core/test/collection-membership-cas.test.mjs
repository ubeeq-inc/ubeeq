import test from 'node:test';
import assert from 'node:assert/strict';
import {addScopedCollectionMembers} from '../dist/index.js';
const input={scope:{tenantId:'tenant',creatorId:'creator',cellId:'cell'},actorId:'actor',collectionId:'collection',operationId:'op',addMemberIds:['new']};
test('concurrent additive operations preserve both additions and existing members',async()=>{
 let state={revision:0,memberIds:['existing']};const evidence=[];
 const port={async authorize(target){assert.deepEqual(target.scope,input.scope);},async read(){return structuredClone(state);},async compareAndSwap(commit){if(commit.expectedRevision!==state.revision)return false;state={revision:state.revision+1,memberIds:[...commit.memberIds]};evidence.push(commit);return true;}};
 await Promise.all([addScopedCollectionMembers(port,input),addScopedCollectionMembers(port,{...input,operationId:'op2',addMemberIds:['other']})]);
 assert.deepEqual(new Set(state.memberIds),new Set(['existing','new','other']));assert.equal(evidence.length,2);
 const replay=await addScopedCollectionMembers(port,input);assert.equal(replay.changed,false);assert.equal(evidence.length,2);
});
test('authorization failures prevent reads and commits',async()=>{
 let touched=false;await assert.rejects(addScopedCollectionMembers({async authorize(){throw Error('denied');},async read(){touched=true;},async compareAndSwap(){touched=true;}},input),/denied/);assert.equal(touched,false);
});
test('ambiguous commits are never automatically retried',async()=>{
 let commits=0;await assert.rejects(addScopedCollectionMembers({async authorize(){},async read(){return {revision:1,memberIds:[]};},async compareAndSwap(){commits++;throw Error('unknown commit result');}},input),/unknown commit result/);assert.equal(commits,1);
});
test('explicit conflicts are bounded and authorization is rechecked each attempt',async()=>{
 let checks=0;await assert.rejects(addScopedCollectionMembers({async authorize(){checks++;},async read(){return {revision:1,memberIds:[]};},async compareAndSwap(){return false;}},input),/changed repeatedly/);assert.equal(checks,3);
});
test('malformed scopes and unsafe revisions fail before a mutation',async()=>{
 const port={async authorize(){},async read(){return {revision:Number.MAX_SAFE_INTEGER,memberIds:[]};},async compareAndSwap(){assert.fail('must not commit');}};
 await assert.rejects(addScopedCollectionMembers(port,{...input,scope:{tenantId:'tenant'}}),/Invalid scoped/);
 await assert.rejects(addScopedCollectionMembers(port,input),/Invalid collection/);
});
