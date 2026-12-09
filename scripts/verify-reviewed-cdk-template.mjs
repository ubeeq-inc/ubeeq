import {readFileSync,readdirSync} from 'node:fs';
import {join} from 'node:path';
import {isDeepStrictEqual} from 'node:util';

export function verifyReviewedCdkTemplate(reviewedDirectory, assemblyDirectory) {
 const template = directory => {
  const files=readdirSync(directory).filter(name=>name.endsWith('.template.json'));
  if(files.length!==1)throw Error('Exactly one reviewed stack template is required per assembly.');
  return JSON.parse(readFileSync(join(directory,files[0]),'utf8'));
 };
 if(!isDeepStrictEqual(template(reviewedDirectory),template(assemblyDirectory))) {
  throw Error('Synthesized template differs from the approved Plan; create and review a new plan.');
 }
}
