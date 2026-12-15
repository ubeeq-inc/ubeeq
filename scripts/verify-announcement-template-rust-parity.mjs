import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { announcementLayoutPreset, announcementTemplateBlocks, announcementTemplateLinks, announcementTemplatePresentation, renderAnnouncementTemplate, renderAnnouncementTemplateText } from '@ubeeq/core';

const url = 'https://example.test/new?page=2';
const values = {
  'collection.title': 'Summer ☀️', 'collection.description': 'Three works', 'creator.name': 'A & B',
  'release.kind': 'additions', 'release.newWorkCount': 1, 'release.totalPublishedWorkCount': 3,
  'release.publishedAt': '2026-12-01T00:00:00Z', 'primaryLink.url': url, 'primaryLink.label': 'View'
};
const message = (id, text) => ({id, type:'paragraph', text});
const group = (links, heading='{{collection.title}}') => ({
  id:'links', type:'paragraph', linkGroup:{heading,links}
});
const primary = {id:'first', label:'{{primaryLink.label}}', source:{kind:'primary'}};
const publication = {id:'more', label:'More', appearance:'native', showCount:true, countUnit:'works',
  source:{kind:'publication',collectionId:'second',destinationKey:'feed'}};
const secondary = JSON.stringify(['publication','second','feed']);
const inputs = [];
const add = (blocks, extra={}, template={}) => inputs.push({template:{blocks,...template},values,...extra});
for (const name of [...Object.keys(values),'series.name','release.label']) {
  inputs.push({text:'A {{'+name+'}} / {{'+name+'}}',values});
  inputs.push({text:'{{'+name+'}}',values:{}});
}
for (const text of ['{{unknown}}','{{x.y + 1}}','{{}}','{{','}}','{{creator.name}}}}','{{{creator.name}}}','{{creator.name}}']){
  inputs.push({text,values:{'creator.name':'{{opaque}}'}});
}
for (const count of [-1,0,1.5,9007199254740991,9007199254740992,'5',null]) {
  inputs.push({text:'{{release.newWorkCount}}',values:{'release.newWorkCount':count}});
}
add([message('a','{{release.totalPublishedWorkCount}}')],{sharedCountsAvailable:false});
add([{id:'root',type:'group',children:[{id:'list',type:'list',items:['{{series.name}}','{{release.label}}']},
  {id:'poll',type:'poll',question:'{{collection.title}}?',answers:['{{creator.name}}']}]}],{},
  {fields:{seriesName:'Edition',eventLabel:'Latest'}});
for (const field of ['title','caption','quote','author','alt','label','html','opaque']){
  add([{id:'a',type:'paragraph',[field]:'{{collection.title}}'}]);
}
for (const value of [url,'ftp://example.test','https://user@example.test','https://example.test/?token=x',
  'https://example.test/?amp;X-Amz-Credential=x','https://example.test/#secret%3Dx','https://example.test/#%XX',
  'https://example.test/?next=https%3A%2F%2Fexample.test%2F%3Fcode%3Dx',
  'https://example.test/?next=https%3A%2F%2Fexample.test%2F','https://cdn.discordapp.net/a?ex=x']){
  add([{id:'link',type:'link',url:'{{primaryLink.url}}'}],{values:{'primaryLink.url':value}});
  add([{id:'link',type:'link',url:value}]);
}
const base=[message('a','first'),message('b','second')];
const custom={
  platformCustomizations:{discord:{blockOverrides:{b:null,c:message('c','platform')},order:['c','a']}},
  destinationOverrides:{full:[message('d','complete')]},
  destinationCustomizations:{dest:{blockOverrides:{a:message('a','destination')},order:['a']}}
};
for (const platform of ['discord-journal','native']){
  for(const destinationKey of ['dest','full','other'])add(base,{platform,destinationKey},custom);
}
for (const patch of [{order:['a','a']},{blockOverrides:{x:message('wrong','text')}},{presentation:{title:'invalid'}}]){
  add(base,{}, {destinationCustomizations:{unused:patch}});
}
add([message('a','a'),message('a','b')]);
add([message('a','x'.repeat(200000))]);
add([group([primary]),{id:'nested',type:'group',children:[message('links-first','collision'),message('links-heading','collision')]}]);
add([group([{...primary,source:{kind:'url',url}}])]);
add([group([primary,primary])]);
add([group([{...primary,source:{kind:'url',url},showCount:true}])]);
for (const required of [true,false]){
  for (const resolved of [null,{url},{url,publishedWorkCount:0},{url,publishedWorkCount:-2},
    {url,publishedWorkCount:5,publishedCollectionCount:2},{url:'https://example.test/?key=x'}]){
    add([group([{...publication,required}])],{links:{[secondary]:resolved}});
  }
}
for(const platform of ['discord-journal','native']){
  for(const destinationKey of ['dest','other']){
    add(base,{platform,destinationKey,presentationOnly:true},{
      presentation:{discord:'message',title:'body'},
      platformCustomizations:{discord:{presentation:{discord:'embed'}}},
      destinationCustomizations:{dest:{presentation:{title:'automatic'}}}
    });
  }
}
inputs.push({text:'{{series.name}}',values:{'series.name':42}});
for (const kind of ['release','update','simple','blank']) {
  const template=announcementLayoutPreset(kind,[{destinationKey:'site',label:'Collection'}]);
  const links={ [JSON.stringify(['publication','','site'])]:{url} };
  inputs.push({template,values,links});
  inputs.push({template,linksOnly:true});
}
add([{id:'root',type:'group',children:[group([primary])]}],{linksOnly:true},{
  destinationOverrides:{dest:[group([publication])]},
  platformCustomizations:{native:{blockOverrides:{links:group([primary])}}}
});
for (const destinationKey of ['dest','full','other']){
  add(base,{platform:'discord-journal',destinationKey,blocksOnly:true},custom);
}
const reference=inputs.map(input=>{
  try {
    if(input.linksOnly) return {output:announcementTemplateLinks(input.template)};
    if(input.blocksOnly) return {output:announcementTemplateBlocks(input.template,input.platform,input.destinationKey)};
    if(input.presentationOnly) return {output:announcementTemplatePresentation(input.template,input.platform,input.destinationKey)};
    return {output:input.text===undefined ? renderAnnouncementTemplate(input) : renderAnnouncementTemplateText(input.text,input.values)};
  }catch(error){
    if (!error.code && !/Content block/.test(error.message)) throw error;
    return {error:error.code??'INVALID_INPUT'};
  }
});
const child=spawnSync('cargo',['run','--locked','--offline','--quiet','--example','render',
  '--manifest-path','rust/packages/announcement-templates/Cargo.toml'],{
  input:JSON.stringify(inputs),encoding:'utf8',maxBuffer:8*1024*1024
});
if(child.error) throw child.error;
assert.equal(child.status,0,child.stderr);
const actual=JSON.parse(child.stdout);
assert.equal(actual.length,reference.length);
for(const [i,expected] of reference.entries())assert.deepEqual(actual[i],expected,'template fixture '+i);
console.log('Matched '+reference.length+' Node/Rust announcement cases ('+reference.filter(r=>r.output!==undefined).length+' successful outputs).');
