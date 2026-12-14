import test from 'node:test';
import {execFileSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import {createHash} from 'node:crypto';
import assert from 'node:assert/strict';
import {mkdtempSync,mkdirSync,writeFileSync,symlinkSync,rmSync,readFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join,resolve} from 'node:path';
import {createRequire} from 'node:module';
import {scanBackend,checkBackendParity} from '../backend-parity.mjs';
const require=createRequire(import.meta.url);
function fixture(t) {
 const root=mkdtempSync(join(tmpdir(),'backend-parity-'));t.after(()=>rmSync(root,{recursive:true,force:true}));
 for(const dir of ['api','rust','node_modules'])mkdirSync(join(root,dir));
 writeFileSync(join(root,'package.json'),'{}');symlinkSync(resolve(require.resolve('typescript'),'../..'),join(root,'node_modules/typescript'),'dir');
 writeFileSync(join(root,'api/lambda.ts'),'export const {handler,workerHandler}=createHandlers();');writeFileSync(join(root,'rust/Cargo.toml'),'[package]');writeFileSync(join(root,'rust/main.rs'),'fn main() {}');
 const config={schemaVersion:1,sourceRoots:['api'],additionalEntryNames:[],fingerprintFiles:['package.json']};
 const scan=scanBackend(root,config);return {root,manifest:{...config,dependencyFingerprint:scan.dependencyFingerprint,retainedEntryBaseline:scan.entries.map(row=>row.id),entries:scan.entries.map(row=>({...row,status:'blocked',rust:{source:'rust/main.rs',manifest:'rust/Cargo.toml'},blockers:['Actual scoped API behavior is not ported.']}))}};
}
test('handler aliases and re-exports are inventoried without treating interfaces or comments as functions',t=>{
 const {root}=fixture(t);writeFileSync(join(root,'api/alias.mjs'),"export {actual as handler}; // export const workerHandler=1\n");const scan=scanBackend(root,{schemaVersion:1,sourceRoots:['api'],additionalEntryNames:[],fingerprintFiles:[]});assert.equal(scan.entries.length,3);
});
test('adding or deleting a Node backend entry cannot silently pass',t=>{
 const {root,manifest}=fixture(t);assert.equal(checkBackendParity(root,manifest).blocked,2);writeFileSync(join(root,'api/new.ts'),'export async function handler() {}');assert.throws(()=>checkBackendParity(root,manifest),/Uninventoried/);rmSync(join(root,'api/new.ts'));writeFileSync(join(root,'api/lambda.ts'),'export const handler=1;');assert.throws(()=>checkBackendParity(root,manifest),/changed|removed/);
});
test('a stub Rust target and a green build are insufficient evidence for parity',t=>{
 const {root,manifest}=fixture(t);assert.throws(()=>checkBackendParity(root,manifest,{requireParity:true}),/lack behavioral Rust parity/);manifest.entries[0].status='local-parity';assert.throws(()=>checkBackendParity(root,manifest),/executable parity proof/);
});
test('shared Node dependency changes invalidate the inventory',t=>{
 const {root,manifest}=fixture(t);writeFileSync(join(root,'api/shared.ts'),'export const behavior="new";');assert.throws(()=>checkBackendParity(root,manifest),/fingerprint/);
});

test('missing Rust implementations remain explicit blockers',t=>{
 const {root,manifest}=fixture(t);manifest.entries[0].rust=null;assert.equal(checkBackendParity(root,manifest).blocked,2);manifest.entries[0].status='local-parity';assert.throws(()=>checkBackendParity(root,manifest),/Rust implementation required/);
});
test('a qualified record binds its driver, fixtures, source and named behavioral cases',t=>{
 const {root,manifest}=fixture(t);mkdirSync(join(root,'scripts'));writeFileSync(join(root,'scripts/verify-fixture.mjs'),'// fixture driver');writeFileSync(join(root,'fixture.json'),JSON.stringify({node:{source:'api/lambda.ts',export:'handler'},rust:{manifest:'rust/Cargo.toml',productionSource:'rust/main.rs'},cases:[{id:'happy'}]}));
 const file=path=>({path,sha256:createHash('sha256').update(readFileSync(join(root,path))).digest('hex')});
 const proof={dependencyFingerprint:manifest.dependencyFingerprint,command:'node scripts/verify-fixture.mjs',driver:file('scripts/verify-fixture.mjs'),fixtures:[file('fixture.json')],rustSources:[file('rust/main.rs')],behaviors:Object.fromEntries(['success','invalid-input','authorization','replay','partial-failure','ambiguous-outcome'].map(key=>[key,{cases:['happy']}]))};
 manifest.entries[0]={...manifest.entries[0],status:'local-parity',proof};assert.equal(checkBackendParity(root,manifest).localParity,1);
 proof.behaviors.authorization.cases=['nonexistent'];assert.throws(()=>checkBackendParity(root,manifest),/Unknown fixture/);proof.behaviors.authorization.cases=['happy'];
 writeFileSync(join(root,'scripts/verify-fixture.mjs'),'// changed driver');assert.throws(()=>checkBackendParity(root,manifest),/executable parity proof/);
});

test('the CLI executes through an absolute symlink path and reports blocked entries',t=>{
 const {root,manifest}=fixture(t);mkdirSync(join(root,'migration'));writeFileSync(join(root,'migration/backend-parity.json'),JSON.stringify(manifest));
 const alias=join(root,'tool.mjs');symlinkSync(fileURLToPath(new URL('../backend-parity.mjs',import.meta.url)),alias);
 const report=JSON.parse(execFileSync(process.execPath,[alias],{encoding:'utf8',env:{...process.env,BACKEND_PARITY_ROOT:root}}));assert.equal(report.blocked,2);assert.equal(report.nodeRemovalAuthorized,false);
});

test('deleting both a source export and its current row still requires a baseline retirement review',t=>{
 const {root,manifest}=fixture(t);writeFileSync(join(root,'api/lambda.ts'),'export const handler=1;');manifest.entries=manifest.entries.filter(row=>row.nodeExport!=='workerHandler');assert.throws(()=>checkBackendParity(root,manifest),/baseline entry removed/);
});
test('fixture evidence cannot be assigned to another source by changing row identity fields',t=>{
 const {root,manifest}=fixture(t);manifest.entries[0].nodePath='api/other.ts';assert.throws(()=>checkBackendParity(root,manifest),/identity mismatch/);
});

test('application deployments reject Node and check the actual checkout before any AWS call', () => {
 const gate = fileURLToPath(new URL('../require-rust-backend.mjs', import.meta.url));
 const manifest = JSON.parse(readFileSync(new URL('../../migration/backend-parity.json',import.meta.url)));
 const blocked = manifest.entries.filter(row => row.status === 'blocked').length;
 const run = runtime => execFileSync(process.execPath, [gate], {
  cwd:tmpdir(), stdio:'pipe',
  env:{ ...process.env, UBEEQ_LAMBDA_RUNTIME:runtime, BACKEND_PARITY_ROOT:tmpdir() }
 });
 assert.throws(() => run('node'), /require Rust Lambda assets/);
 if (blocked) assert.throws(() => run('rust'), new RegExp(blocked+' Node backend entries still lack behavioral Rust parity'));
 else run('rust');
});

test('live application workflows are manually dispatched and gated before credentials', () => {
 for (const name of ['aws-dev-single-cell-rust','aws-dev-multi-cell-live','aws-live-conformance']) {
  const text=readFileSync(new URL('../../.github/workflows/'+name+'.yml',import.meta.url),'utf8');
  assert.match(text,/^on:\n  workflow_dispatch:/m);
  assert.doesNotMatch(text,/^  (push|pull_request|schedule):/m);
  assert.match(text,/if: github.ref == 'refs\/heads\/main'/);
  const gate=text.indexOf('run: node scripts/require-rust-backend.mjs');
  assert.ok(gate>0 && gate<text.indexOf('uses: aws-actions/configure-aws-credentials'), name);
 }
 const regional=readFileSync(new URL('../deploy-aws-serverless-regional-cells.mjs',import.meta.url),'utf8');
 assert.match(regional,/^import "\.\/require-rust-backend\.mjs";/);
 assert.doesNotMatch(regional,/package:lambda/);
 for (const cell of ['single-cell','multi-cell']) {
  const pkg=JSON.parse(readFileSync(new URL('../../deployments/aws-serverless/'+cell+'/package.json',import.meta.url)));
  assert.match(pkg.scripts.deploy,/require-rust-backend\.mjs && cdk deploy$/);
 }
});

test('customer scope claims only accepts the Rust Lambda runtime', () => {
 const template=JSON.parse(readFileSync(new URL('../../deploy/customer-account-runtime.template.json',import.meta.url)));
 assert.equal(template.Parameters.ClaimsImplementation.Default,'rust');
 assert.deepEqual(template.Parameters.ClaimsImplementation.AllowedValues,['rust']);
 assert.equal(template.Resources.ClaimsFunction.Properties.Runtime,'provided.al2023');
 assert.equal(template.Resources.ClaimsFunction.Properties.Handler,'bootstrap');
});
