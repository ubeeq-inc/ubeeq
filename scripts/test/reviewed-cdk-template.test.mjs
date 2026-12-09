import test from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync,mkdirSync,writeFileSync,rmSync} from 'node:fs';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
import {verifyReviewedCdkTemplate} from '../verify-reviewed-cdk-template.mjs';
test('promotion rejects unreviewed resource, parameter, IAM and asset changes',()=>{
 const root=mkdtempSync(join(tmpdir(),'reviewed-plan-')),a=join(root,'review'),b=join(root,'synth');mkdirSync(a);mkdirSync(b);
 const template={Resources:{Worker:{Type:'AWS::Lambda::Function',Properties:{Code:{S3Key:'approved.zip'},Role:'approved-role'}}},Parameters:{Version:{Default:'1'}}};
 const save=(dir,value)=>writeFileSync(join(dir,'Stack.template.json'),JSON.stringify(value));
 try {
  save(a,template);save(b,template);assert.doesNotThrow(()=>verifyReviewedCdkTemplate(a,b));
  for(const mutate of [x=>x.Resources.Worker.Properties.Code.S3Key='unreviewed.zip',x=>x.Resources.Worker.Properties.Role='other-role',x=>x.Parameters.Version.Default='2',x=>x.Resources.Extra={Type:'AWS::S3::Bucket'}]){
   const changed=structuredClone(template);mutate(changed);save(b,changed);assert.throws(()=>verifyReviewedCdkTemplate(a,b),/differs from the approved Plan/);
  }
  writeFileSync(join(b,'Extra.template.json'),'{}');assert.throws(()=>verifyReviewedCdkTemplate(a,b),/Exactly one/);
 }finally{rmSync(root,{recursive:true,force:true});}
});
