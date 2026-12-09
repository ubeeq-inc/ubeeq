import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {execFileSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import {createRequire} from 'node:module';
const ts=createRequire(new URL('../migration/parity-tooling/package.json',import.meta.url))('typescript');
const root=fileURLToPath(new URL('../',import.meta.url));
const fixture=JSON.parse(readFileSync(new URL('../migration/customer-scope-parity.json',import.meta.url),'utf8')),cases=fixture.cases;
assert.ok(!fixture.node.source.split('/').includes('..')&&!fixture.node.source.startsWith('/'));
assert.ok(!fixture.rust.manifest.split('/').includes('..')&&!fixture.rust.manifest.startsWith('/'));
const source=readFileSync(new URL('../'+fixture.node.source,import.meta.url),'utf8');
const code=ts.transpileModule(source,{compilerOptions:{module:ts.ModuleKind.ESNext,target:ts.ScriptTarget.ES2022}}).outputText;
const module=await import('data:text/javascript;base64,'+Buffer.from(code).toString('base64'));
const previous=process.env.PRODUCT_BRAND,node=[];
try{for(const c of cases){try{const value=await(async()=>{const handler=module[fixture.node.export](c.configuration,c.delegateError?async()=>{throw Error('fixture delegate failure');}:c.delegated?async()=>structuredClone(c.delegated):undefined);return handler(structuredClone(c.event));})();node.push({ok:true,value});}catch{node.push({ok:false});}}}
finally{if(previous===undefined)delete process.env.PRODUCT_BRAND;else process.env.PRODUCT_BRAND=previous;}
const rust=JSON.parse(execFileSync('cargo',['+1.100.0','run','--locked','--offline','--quiet','--manifest-path',fixture.rust.manifest,'--bin',fixture.rust.bin],{cwd:root,input:JSON.stringify(cases),encoding:'utf8',maxBuffer:8*1024*1024,timeout:300000}));
assert.equal(rust.length,cases.length);
for(let index=0;index<cases.length;index++){const c=cases[index];assert.equal(node[index].ok,c.expectedOk,`Node: ${c.id}`);assert.equal(rust[index].ok,c.expectedOk,`Rust: ${c.id}`);assert.deepEqual(rust[index],node[index],`Node/Rust parity: ${c.id}`);}
console.log(`${cases.length} customer-scope fixtures passed against actual Node and Rust implementations.`);
