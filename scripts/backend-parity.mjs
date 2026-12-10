import {createHash} from 'node:crypto';
import {readFileSync,readdirSync,statSync,existsSync,realpathSync} from 'node:fs';
import {resolve,sep,join,isAbsolute} from 'node:path';
import {createRequire} from 'node:module';
import {pathToFileURL} from 'node:url';

const hash=value=>createHash('sha256').update(value).digest('hex');
const normalize=value=>value.split(sep).join('/');
function inside(root,path) {
 if(typeof path!=='string'||!path||isAbsolute(path)||path.split(/[\\/]/).includes('..'))throw Error('Parity paths must be repository-relative.');
 return resolve(root,path);
}
function files(root,paths) {
 const found=new Set();
 const walk=path=>{const absolute=inside(root,path);if(!existsSync(absolute))throw Error(`Missing backend source path: ${path}`);const stat=statSync(absolute);if(stat.isDirectory()){for(const child of readdirSync(absolute).sort())if(!['node_modules','dist','target','.git'].includes(child))walk(normalize(join(path,child)));}else found.add(normalize(path));};
 for(const path of paths)walk(path);return [...found].sort();
}
export function scanBackend(root,configuration) {
 if(configuration.schemaVersion!==1||!Array.isArray(configuration.sourceRoots)||!configuration.sourceRoots.length||!Array.isArray(configuration.additionalEntryNames)||!Array.isArray(configuration.fingerprintFiles))throw Error('Invalid backend parity configuration.');
 let ts;try{ts=createRequire(resolve(root,'migration/parity-tooling/package.json'))('typescript');}catch(error){if(error.code!=='MODULE_NOT_FOUND')throw error;ts=createRequire(resolve(root,'package.json'))('typescript');}
 const sources=files(root,configuration.sourceRoots).filter(path=>/\.(?:[cm]?[jt]s)$/.test(path)&&!/(?:^|\/)(?:test|tests|fixtures|scripts)\/|\.(?:test|spec)\./.test(path));
 const names=new Set(['handler','workerHandler',...configuration.additionalEntryNames]);
 const entries=[];
 for(const path of sources) {
  const text=readFileSync(inside(root,path),'utf8'),source=ts.createSourceFile(path,text,ts.ScriptTarget.Latest,true);const exports=new Set();
  const binding=node=>{if(ts.isIdentifier(node)){if(names.has(node.text))exports.add(node.text);}else if(ts.isObjectBindingPattern(node)||ts.isArrayBindingPattern(node)){for(const part of node.elements)if(ts.isBindingElement(part))binding(part.name);}};
  for(const node of source.statements) {
   const exported=node.modifiers?.some(modifier=>modifier.kind===ts.SyntaxKind.ExportKeyword);
   if(exported&&ts.isFunctionDeclaration(node)&&node.name)binding(node.name);
   if(exported&&ts.isVariableStatement(node))for(const item of node.declarationList.declarations)binding(item.name);
   if(ts.isExportDeclaration(node)&&node.exportClause&&ts.isNamedExports(node.exportClause))for(const item of node.exportClause.elements)binding(item.name);
   if(ts.isExpressionStatement(node)&&ts.isBinaryExpression(node.expression)) {
    const left=node.expression.left;
    if(ts.isPropertyAccessExpression(left)&&['exports','module.exports'].includes(left.expression.getText(source)))binding(left.name);
    if(left.getText(source)==='module.exports'&&ts.isObjectLiteralExpression(node.expression.right))for(const item of node.expression.right.properties)if(item.name&&ts.isIdentifier(item.name))binding(item.name);
   }
  }
  for(const name of exports)entries.push({id:`${path}#${name}`,nodePath:path,nodeExport:name,nodeSha256:hash(text)});
 }
 const fingerprintPaths=[...new Set([...sources,...files(root,configuration.fingerprintFiles)])].sort();
 const dependencyFingerprint=hash(fingerprintPaths.map(path=>`${path}\0${hash(readFileSync(inside(root,path)))}`).join('\n'));
 return {dependencyFingerprint,sourceFiles:sources.length,entries:entries.sort((a,b)=>a.id.localeCompare(b.id))};
}
export function checkBackendParity(root,manifest,{requireParity=false}={}) {
 const scan=scanBackend(root,manifest),rows=manifest.entries;
 if(!Array.isArray(rows)||!Array.isArray(manifest.retainedEntryBaseline)||new Set(manifest.retainedEntryBaseline).size!==manifest.retainedEntryBaseline.length||new Set(rows.map(row=>row.id)).size!==rows.length)throw Error('Distinct backend parity entries are required.');
 const current=new Map(scan.entries.map(row=>[row.id,row])),blocked=[];
 for(const id of manifest.retainedEntryBaseline)if(!rows.some(row=>row.id===id))throw Error(`Retained Node baseline entry removed: ${id}`);
 for(const row of rows)if(!manifest.retainedEntryBaseline.includes(row.id))throw Error(`Backend entry must be recorded in the retained baseline: ${row.id}`);
 for(const entry of scan.entries)if(!rows.some(row=>row.id===entry.id))throw Error(`Uninventoried Node backend entry: ${entry.id}`);
 for(const row of rows) {
  if(!['blocked','local-parity'].includes(row.status))throw Error(`Invalid parity status: ${row.id}`);
  const entry=current.get(row.id);
  if(!entry)throw Error(`Node backend entry removed before retirement review: ${row.id}`);
  if(entry.nodePath!==row.nodePath||entry.nodeExport!==row.nodeExport)throw Error(`Node entry identity mismatch: ${row.id}`);
  if(entry.nodeSha256!==row.nodeSha256)throw Error(`Node backend changed; refresh its parity review: ${row.id}`);
  if((row.rust!==null&&(!row.rust?.source||!row.rust?.manifest))||row.status==='blocked'&&(!Array.isArray(row.blockers)||!row.blockers.length||row.blockers.some(value=>typeof value!=='string'||!value)))throw Error(`Rust mapping and explicit blockers required: ${row.id}`);
  for(const path of row.rust?[row.rust.source,row.rust.manifest]:[])if(!existsSync(inside(root,path)))throw Error(`Missing Rust target for ${row.id}: ${path}`);
  if(row.status==='local-parity') {
   if(!row.rust)throw Error(`Rust implementation required: ${row.id}`);
   const proof=row.proof;
   if(!proof||!proof.driver||proof.command!==`node ${proof.driver.path}`||hash(readFileSync(inside(root,proof.driver.path)))!==proof.driver.sha256||proof.dependencyFingerprint!==scan.dependencyFingerprint||!Array.isArray(proof.fixtures)||!proof.fixtures.length||!Array.isArray(proof.rustSources)||!proof.rustSources.length||typeof proof.command!=='string'||!proof.command.startsWith('node scripts/verify-'))throw Error(`Current executable parity proof required: ${row.id}`);
   for(const item of [...proof.fixtures,...proof.rustSources])if(hash(readFileSync(inside(root,item.path)))!==item.sha256)throw Error(`Parity evidence changed: ${row.id}: ${item.path}`);
   const caseIds=new Set();
   for(const item of proof.fixtures){
    const fixture=JSON.parse(readFileSync(inside(root,item.path),'utf8'));
    if(fixture.node?.source!==row.nodePath||fixture.node?.export!==row.nodeExport||fixture.rust?.manifest!==row.rust.manifest||fixture.rust?.productionSource!==row.rust.source)throw Error(`Fixture target does not match backend entry: ${row.id}`);
    if(!Array.isArray(fixture.cases)||!fixture.cases.length)throw Error(`Shared executable fixtures required: ${row.id}`);
    for(const c of fixture.cases){if(typeof c.id!=='string'||!c.id||caseIds.has(c.id))throw Error(`Distinct fixture IDs required: ${row.id}`);caseIds.add(c.id);}
   }
   for(const category of ['success','invalid-input','authorization','replay','partial-failure','ambiguous-outcome']) {
    const evidence=proof.behaviors?.[category];
    if(!evidence||(!Array.isArray(evidence.cases)||!evidence.cases.length)&&!(typeof evidence.notApplicable==='string'&&evidence.notApplicable.length>15))throw Error(`Missing behavior coverage ${category}: ${row.id}`);
    if(evidence.cases?.some(id=>!caseIds.has(id)))throw Error(`Unknown fixture in ${category}: ${row.id}`);
   }
  } else blocked.push({id:row.id,blockers:row.blockers});
 }
 if(manifest.dependencyFingerprint!==scan.dependencyFingerprint)throw Error('Backend dependency fingerprint changed; refresh the reviewed inventory.');
 if(requireParity&&blocked.length)throw Error(`${blocked.length} Node backend entries still lack behavioral Rust parity:\n${blocked.map(row=>row.id+': '+row.blockers.join('; ')).join('\n')}`);
 return {entries:rows.length,localParity:rows.filter(row=>row.status==='local-parity').length,blocked:blocked.length,nodeRemovalAuthorized:false,dependencyFingerprint:scan.dependencyFingerprint};
}
if(process.argv[1]&&import.meta.url===pathToFileURL(realpathSync(process.argv[1])).href) {
 const root=resolve(process.env.BACKEND_PARITY_ROOT||process.cwd());
 const manifest=JSON.parse(readFileSync(join(root,'migration/backend-parity.json'),'utf8'));
 const report=checkBackendParity(root,manifest,{requireParity:process.argv.includes('--require-parity')});
 console.log(JSON.stringify(report,null,2));
}
