import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { announcementDestinationKey, evaluateCollectionReleaseReadiness, finishCollectionReleaseReservation, recordCollectionReleaseExposure } from '@ubeeq/core';

const now = '2026-10-06T12:00:00.250Z';
const releaseId = 'release-77';
const url = 'https://example.test/item?locale=en';
const target = {provider:'destination', accountId:'account', connectionId:'connection', targetId:'page', postType:'collection'};
const destinationKey = announcementDestinationKey(target);
const copy = (i, kind='native') => ({
  resultId:'result-'+i, publicationId:'copy-'+i, workId:'work-'+i, target:{...target},
  contentRevision:'rev-2', collectionRevision:'rev-3', placementId:'place', audience:'members', required:true, kind,
  ...(kind==='website' ? {deploymentRevision:'deploy'} : {})
});
const observation = ({kind,required,deploymentRevision,...row}) => ({
  ...row, releaseId, observedAt:now, state:'confirmed',
  evidence:{kind, reference:'proof-'+row.resultId, publishedAt:'2026-10-06T09:00:00-02:00',
    publicationLive:true, placementConfirmed:true, audienceAvailable:true, durableUrl:url,
    ...(kind==='website' ? {activeDeploymentRevision:deploymentRevision} : {}),
    ...(kind==='adapter' ? {revisionCompletionSupported:true} : {}),
    ...(kind==='collection_forum' ? {requiredMessagesConfirmed:true, remoteIds:['message']} : {})}
});
const link = (...resultIds) => ({label:'Collection',destinationKey,resultIds});
const fixture = (requirements=[copy(1)]) => ({
  releaseId, now, requirements, observations:requirements.map(observation), rule:{mode:'all_required'}
});
const cases = [];
function add(name, input, change=()=>{}) {
  const record=structuredClone(input);
  change(record,record.observations[0],record.requirements[0]);
  cases.push({name,record});
}

add('no results',fixture([]));
for (const kind of ['native','external_gallery','website','collection_forum','adapter']) {
  const base=fixture([copy(1,kind)]);
  add(kind,base);
  add(kind+' absent',base,v=>v.observations=[]);
  for (const state of ['pending','failed','unknown','unsupported','confirmed']) {
    add(kind+' '+state,base,(_,o)=>o.state=state);
    add(kind+' stale '+state,base,(_,o)=>{o.state=state;o.contentRevision='old';});
    for (const first of [true,false]) add(kind+' duplicate '+state+' '+first,base,(v,o)=>{
      const second={...o,state};
      v.observations=first ? [o,second] : [second,o];
    });
  }
  for (const key of ['publicationId','workId','contentRevision','collectionRevision','placementId','audience','releaseId','resultId'])
    add(kind+' '+key,base,(_,o)=>o[key]='different');
  for (const key of Object.keys(target))
    add(kind+' binding '+key,base,(_,o)=>o.target={...target,[key]:'different'});
  for (const key of ['publicationLive','placementConfirmed','audienceAvailable','requiredMessagesConfirmed','revisionCompletionSupported'])
    add(kind+' '+key,base,(_,o)=>o.evidence[key]=false);
  for (const [key,value] of Object.entries({reference:'  ',kind:'other',activeDeploymentRevision:'old',remoteIds:['message',' ']}))
    add(kind+' '+key,base,(_,o)=>o.evidence[key]=value);
  for (const key of ['evidence','target','observedAt']) add(kind+' no '+key,base,(_,o)=>delete o[key]);
  add(kind+' future',base,(_,o)=>o.evidence.availableAt='2026-10-06T12:00:00.251Z');
  add(kind+' boundary',base,(_,o)=>o.evidence.availableAt='2026-10-06T14:00:00.250+02:00');
  add(kind+' published after observation',base,(_,o)=>o.observedAt='2026-10-06T10:59:59Z');
  for (const value of [url,'//example.test',undefined,'https://example.test/?access_token=fixture',
    'https://example.test/?next=https%3A%2F%2Fexample.test%2F%3Fkey%3Dfixture','https://example.test/#token=fixture']) {
    add(kind+' link '+String(value),base,(v,o)=>{v.links=[link('result-1')];o.evidence.durableUrl=value;});
  }
}

const scope=fixture([copy(1),{...copy(2),required:false},{...copy(3),workId:'work-1'},
  {...copy(4),required:false,target:{...target,accountId:'backup'}}]);
const primary={mode:'primary_destination',destinationKey};
for (const rule of [{mode:'all_required'},primary,{...primary,destinationKey:'absent'}]) {
  for (const ids of [[],['result-1'],['result-4','result-2'],['removed'],['result-3','removed','result-2']]) {
    for (let mask=0;mask<16;mask++) {
      add(JSON.stringify([rule,ids,mask]),scope,v=>{
        v.rule=rule;
        if (ids.length) v.links=[link(...ids),{...link('result-1'),label:'Second link'}];
        v.observations.forEach((o,i)=>{if (mask&(1<<i)) o.state=['failed','pending','unknown','unsupported'][i];});
        v.observations.reverse();
      });
    }
  }
}
add('unknown release ignored',scope,(v,o)=>v.observations.unshift({...o,releaseId:'unrelated',state:'failed'}));
add('empty scope link',scope,v=>v.links=[link()]);
add('duplicate link ID',scope,v=>v.links=[link('result-1','result-1')]);
add('link whitespace label',scope,v=>v.links=[{...link('result-1'),label:' '}]);
add('no required primary',scope,v=>v.requirements.forEach(r=>r.required=false));
add('no selected but confirmed link',scope,v=>{v.requirements.forEach(r=>r.required=false);v.links=[link('result-1')];});
add('duplicate result ID',scope,v=>v.requirements[1].resultId='result-1');
add('duplicate copy',scope,v=>v.requirements[1].publicationId='copy-1');
add('invalid rule',scope,v=>v.rule={mode:'unsupported'});
add('invalid release ID',scope,v=>v.releaseId=' ');
add('invalid kind',scope,(_,o,r)=>r.kind='other');
add('missing deployment revision',fixture([copy(1,'website')]),(_,o,r)=>delete r.deploymentRevision);
add('required must be boolean',scope,(_,o,r)=>r.required=1);
for (const value of ['', ' space','x\u007f','\ufefflead','\u0085lead','⭐'.repeat(1000),'😀'.repeat(500),'😀'.repeat(501)]) {
  add('id '+value.length,scope,(_,o,r)=>{o.workId=r.workId=value;});
}
for (const value of [now,'2026-02-29T12:00:00Z','2024-02-29T00:00:00Z','2026-10-06T12:00:00',
  '2026-10-06 12:00:00Z','2026-10-06T11:59:60Z','2026-10-06T12:00:00.2501Z','2026-10-06T12:00:00Z',
  '2026-10-06T12:00:00+24:00','2026-10-06T24:00:00Z','2026-10-06T12:00:00z','2026-10-06T12:00:00.2-00:00']) {
  add('now '+value,scope,v=>v.now=value);
  add('observation '+value,scope,(_,o)=>o.observedAt=value);
  add('publication '+value,scope,(_,o)=>o.evidence.publishedAt=value);
}
const expected=cases.map(({record})=>{
  try { return {output:evaluateCollectionReleaseReadiness(record)}; }
  catch(error) {
    if(error.code!=='INVALID_INPUT') throw error;
    return {error:error.code};
  }
});
const result=spawnSync('cargo',['run','--locked','--offline','--quiet','--example','readiness',
  '--manifest-path','rust/packages/collection-release/Cargo.toml'],{
  input:JSON.stringify(cases.map(c=>c.record)),encoding:'utf8',maxBuffer:8*1024*1024
});
if(result.error) throw result.error;
assert.equal(result.status,0,result.stderr);
const actual=JSON.parse(result.stdout);
assert.equal(actual.length,expected.length);
for(const [i,reference] of expected.entries())assert.deepEqual(actual[i],reference,cases[i].name);
const count=expected.filter(r=>r.output?.ready).length,invalid=expected.filter(r=>r.error).length;
console.log('Matched '+expected.length+' Node/Rust release readiness cases ('+count+' ready, '+(expected.length-count-invalid)+' blocked, '+invalid+' invalid).');

// Exercise the public baseline transitions independently of link readiness.
// Preserve original evidence even when a later observation supplies a new URL.
const proposals = [];
const baseline = {
  tenantId: 'tenant', creatorId: 'creator', collectionId: 'collection',
  schemaVersion: 1, initialized: true, revision: 3, releasedWorkIds: [], evidence: [],
  initialClaimReleaseId: releaseId, marker: {preserve: true},
  reservations: [
    {releaseId, kind: 'initial', workIds: ['work-1', 'work-2']},
    {releaseId: 'other', kind: 'additions', workIds: ['work-3']},
  ],
};
function propose(operation, input, saved = baseline, expectedRevision = saved.revision) {
  const record = {...input, operation, baseline: saved, expectedRevision};
  const first = structuredClone(record);
  let outcome;
  try {
    outcome = {output: operation === 'record' ? recordCollectionReleaseExposure(record)
      : finishCollectionReleaseReservation(saved, expectedRevision, input.releaseId)};
  } catch (error) {
    assert.ok(['INVALID_INPUT', 'REVIEW_REQUIRED', 'GENERATION_CONFLICT'].includes(error.code));
    outcome = {error: error.code};
  }
  assert.deepEqual(record, first);
  // Compare the persisted JSON form, where cleared optional fields are absent.
  proposals.push({record: first, outcome: JSON.parse(JSON.stringify(outcome))});
  return outcome.output;
}
for (const kind of ['native', 'website', 'external_gallery', 'collection_forum', 'adapter']) {
  const rows = [copy(1, kind), copy(2), {...copy(1, kind), resultId: 'secondary',
    publicationId: 'alt', target: {...target, targetId: 'second'}}, copy(3)];
  for (let mask = 0; mask < 16; mask++) {
    const input = fixture(rows);
    input.observations = input.observations.filter((_, i) => mask & (1 << i));
    input.observations.push({...observation(rows[0]), releaseId: 'other'});
    const saved = propose('record', input);
    assert.ok(saved);
    assert.ok(!saved.releasedWorkIds.includes('work-3'));
    const replay = structuredClone(input);
    for (const o of replay.observations) o.evidence.reference = 'different';
    assert.deepEqual(propose('record', replay, saved), saved);
    const released = propose('finish', input, saved);
    assert.deepEqual(released.evidence, saved.evidence);
    assert.deepEqual(propose('finish', input, released), released);
  }
}
const complete = fixture([copy(1),copy(2)]);
const previous = propose('finish', complete, propose('record', complete));
propose('record', fixture([{...copy(1),contentRevision:'later'}]), previous);
propose('record', fixture([copy(3)]), previous);
propose('record', {...complete, observations: [...complete.observations, complete.observations[0]]});
for (const operation of ['record','finish']) {
  propose(operation, complete, baseline, 1);
  propose(operation, complete, {...baseline, schemaVersion: 2});
  propose(operation, complete, {...baseline, initialized: false});
  propose(operation, complete, {...baseline, tenantId: ''});
  propose(operation, complete, {...baseline, initialClaimReleaseId:'other'});
}
const transitions = spawnSync('cargo', ['run','--locked','--offline','--quiet','--example','exposure',
  '--manifest-path','rust/packages/collection-release/Cargo.toml'], {
  input: JSON.stringify(proposals.map(p => p.record)), encoding:'utf8', maxBuffer:8*1024*1024
});
if (transitions.error) throw transitions.error;
assert.equal(transitions.status, 0, transitions.stderr);
const baselineResults = JSON.parse(transitions.stdout);
assert.equal(baselineResults.length, proposals.length);
for (const [i, comparison] of proposals.entries()) {
  assert.deepEqual(baselineResults[i], comparison.outcome, 'release baseline case '+i);
}
console.log('Matched '+proposals.length+' release exposure and reservation cases.');
