import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {execFileSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import {createRequire} from 'node:module';
const ts=createRequire(new URL('../migration/parity-tooling/package.json',import.meta.url))('typescript');
const root=fileURLToPath(new URL('../',import.meta.url)),fixture=JSON.parse(readFileSync(new URL('../migration/instagram-recovery-parity.json',import.meta.url),'utf8')),cases=fixture.cases;
assert.ok(!fixture.node.source.split('/').includes('..')&&!fixture.node.source.startsWith('/'));
assert.ok(!fixture.rust.manifest.split('/').includes('..')&&!fixture.rust.manifest.startsWith('/'));
const code=ts.transpileModule(readFileSync(new URL('../'+fixture.node.source,import.meta.url),'utf8'),{compilerOptions:{module:ts.ModuleKind.ESNext,target:ts.ScriptTarget.ES2022}}).outputText;
const module=await import('data:text/javascript;base64,'+Buffer.from(code).toString('base64'));
const node=[];
for(const c of cases){const calls=[];try{const value=await(async()=>{let lists=0,authorizations=0;
const port={async authorize(command){calls.push({kind:'authorize',command});if(++authorizations===c.failAuthorizeAt)throw Error('fixture authorization denied');},async listOwnedMedia(command,cursor){calls.push({kind:'list',command,cursor:cursor??null});if(c.listError)throw Error('fixture provider read failed');return c.pages[Math.min(lists++,c.pages.length-1)];},async getMedia(command){calls.push({kind:'get',command});if(c.getError)throw Error('fixture provider read failed');return structuredClone(c.media);},async commit(command,media){calls.push({kind:'commit',command,media});if(c.commitError)throw Error('fixture commit ambiguous');}};
return module[fixture.node.export](port,structuredClone(c.input));})();node.push({ok:true,value,calls});}catch(error){node.push({ok:false,error:error.message,calls});}}
const rust=JSON.parse(execFileSync('cargo',['+1.100.0','run','--locked','--offline','--quiet','--manifest-path',fixture.rust.manifest,'--bin',fixture.rust.bin],{cwd:root,input:JSON.stringify(cases),encoding:'utf8',maxBuffer:8*1024*1024,timeout:300000}));
assert.equal(rust.length,cases.length);
for(let index=0;index<cases.length;index++){assert.equal(node[index].ok,cases[index].expectedOk,'Node: '+cases[index].id);assert.equal(rust[index].ok,cases[index].expectedOk,'Rust: '+cases[index].id);assert.deepEqual(rust[index],node[index],'Node/Rust state and callback parity: '+cases[index].id);}
console.log(cases.length+' instagram-recovery fixtures passed against actual Node and Rust implementations.');
