import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {readFile,writeFile,stat} from 'node:fs/promises';
import {execFileSync} from 'node:child_process';
import {dirname,basename} from 'node:path';
import {fileURLToPath} from 'node:url';
import {FfmpegAudioProcessor,FfmpegVideoProcessor,FfmpegPosterProcessor} from '../adapters/media-ffmpeg/dist/index.js';
import {validateAudioFfprobeOutput,validateFfprobeOutput} from '../packages/processing/dist/index.js';
const root=fileURLToPath(new URL('../',import.meta.url));
const fixture=JSON.parse(readFileSync(new URL('../rust/adapters/media-ffmpeg/processor-parity.json',import.meta.url),'utf8'));
// Expand immutable case defaults before either production path sees its input.
const cases=fixture.cases.map(row=>{
 const c={...structuredClone(fixture.defaults[row.operation]),id:row.id,operation:row.operation,expectedOk:row.expectedOk};
 const parent=path=>{const keys=path.split('.'),key=keys.pop();let object=c;for(const k of keys)object=object[k];return {object,key};};
 for(const [path,value] of row.set??[]){const {object,key}=parent(path);object[key]=structuredClone(value);}
 for(const path of row.remove??[]){const {object,key}=parent(path);delete object[key];}
 return c;
});
assert.equal(new Set(cases.map(c=>c.id)).size,cases.length);
const nodes=[];
for(const c of cases){
 const trace=[],directories=[];
 const record=row=>{trace.push(row);if(c.failAt===trace.length)throw Error('Synthetic media tool failure');};
 const encode=async(op,source,target,options)=>{record({op,source:[...await readFile(source)],mode:(await stat(source)).mode&0o777,options});await writeFile(target,Uint8Array.from(c.body));};
 const tools={async probe(path){directories.push(dirname(path));const source=basename(path)==='source';record({op:'probe',path:source?'source':basename(path)});return structuredClone(c[source?'sourceProbe':'outputProbe']);},async encodeAudio(s,t,l){return encode('audio',s,t,l);},async encodeVideo(s,t,l){return encode('video',s,t,l);},async extractFrame(s,t,at){return encode('frame',s,t,{timestampMs:at});}};
 let row;try{
  let result;
  if(c.operation.endsWith('-metadata'))result={metadata:(c.operation==='audio-metadata'?validateAudioFfprobeOutput:validateFfprobeOutput)(structuredClone(c.sourceProbe),structuredClone(c.profile)),renditions:[],measuredUnits:1};
  else {const processor=c.operation==='audio'?new FfmpegAudioProcessor(tools,c.profile,c.limits):c.operation==='video'?new FfmpegVideoProcessor(tools,c.profile,c.limits):new FfmpegPosterProcessor(tools,c.profile,c.limits.maxOutputBytes);result=await processor.process({...structuredClone(c.input),source:Uint8Array.from(c.input.source)});result.renditions=result.renditions.map(r=>({...r,body:[...r.body]}));}
  row={ok:true,result:JSON.parse(JSON.stringify(result))};
 }catch{row={ok:false};}
 row.trace=trace;row.cleaned=(await Promise.all(directories.map(async p=>{try{await stat(p);return false;}catch(e){if(e.code==='ENOENT')return true;throw e;}}))).every(Boolean);
 assert.equal(row.cleaned,true,'Private files cleaned: '+c.id);assert.equal(row.ok,c.expectedOk,'Actual Node result: '+c.id);nodes.push(row);
}
const rust=JSON.parse(execFileSync('cargo',['+1.100.0','run','--locked','--offline','--quiet','--manifest-path','rust/adapters/media-ffmpeg/Cargo.toml','--bin','processor-parity'],{cwd:root,input:JSON.stringify(cases),encoding:'utf8',maxBuffer:64*1024*1024,timeout:600_000}));
assert.equal(rust.length,nodes.length);const differences=[];
for(let i=0;i<rust.length;i++){try{assert.deepEqual(rust[i],nodes[i]);}catch(error){differences.push({id:cases[i].id,detail:error.message});}}
assert.deepEqual(differences,[],'Node/Rust media metadata, source-bound outputs, tool calls and cleanup');
console.log(`${nodes.length} actual Node/Rust media processor cases passed.`);
