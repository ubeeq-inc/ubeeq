import assert from 'node:assert/strict';
import {mkdtemp,readFile,writeFile,rm} from 'node:fs/promises';
import {join,isAbsolute} from 'node:path';
import {tmpdir} from 'node:os';
import {execFileSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import {FfmpegAudioProcessor,FfmpegVideoProcessor,FfmpegPosterProcessor,FfmpegVideoToolAdapter} from '../adapters/media-ffmpeg/dist/index.js';
const root=fileURLToPath(new URL('../',import.meta.url));
const ffmpeg=process.env.TEST_FFMPEG_PATH,ffprobe=process.env.TEST_FFPROBE_PATH;
assert.ok(ffmpeg&&ffprobe&&isAbsolute(ffmpeg)&&isAbsolute(ffprobe),'Explicit absolute TEST_FFMPEG_PATH and TEST_FFPROBE_PATH are required; no download or skipped qualification.');
const directory=await mkdtemp(join(tmpdir(),'ubeeq-native-media-parity-'));
const run=(args)=>execFileSync(ffmpeg,['-nostdin','-v','error',...args],{timeout:20_000,maxBuffer:4*1024*1024});
const cases=[],nodes=[];
try{
 const audioProfile={profile:'native-audio-v1',maxDurationSeconds:10,maxChannels:2,maxSampleRate:48000,maxStreams:2,allowedContainers:['wav','mp3'],allowedAudioCodecs:['pcm_s16le','mp3']};
 const videoProfile={profile:'native-video-v1',maxDurationSeconds:10,maxWidth:1920,maxHeight:1080,allowedContainers:['mov,mp4,m4a,3gp,3g2,mj2','matroska,webm'],allowedVideoCodecs:['h264','vp9'],frameIntervalSeconds:1,maxFrames:20,allowedAudioCodecs:['aac','opus'],maxAudioChannels:2,maxAudioSampleRate:48000};
 for(const kind of ['wav','mp3']){
  const path=join(directory,'source.'+kind);run(['-f','lavfi','-i','sine=frequency=440:duration=1','-metadata','title=synthetic-private-fixture',...(kind==='wav'?['-c:a','pcm_s16le']:['-c:a','libmp3lame']),'-n',path]);
  cases.push({id:kind,operation:'audio',profile:audioProfile,limits:{maxSourceBytes:1024*1024,maxOutputBytes:100_000},input:{source:[...await readFile(path)],sourceVersionId:'fixture:'+kind,contentType:kind==='wav'?'audio/wav':'audio/mpeg'}});
 }
 for(const audio of [false,true]){
  const path=join(directory,'source-'+audio+'.mp4');run(['-f','lavfi','-i','testsrc2=size=128x96:rate=30:duration=1',...(audio?['-f','lavfi','-i','sine=frequency=440:duration=1','-c:a','aac']:['-an']),'-c:v','libx264','-pix_fmt','yuv420p','-metadata','title=synthetic-private-fixture','-n',path]);
  for(const operation of ['video','poster'])cases.push({id:operation+'-audio-'+audio,operation,profile:videoProfile,limits:{maxSourceBytes:1024*1024,maxOutputBytes:1024*1024,maxWidth:64,maxHeight:64},input:{source:[...await readFile(path)],sourceVersionId:'fixture:'+operation+audio,contentType:'video/mp4'}});
 }
 const webm=join(directory,'source.webm');run(['-f','lavfi','-i','testsrc2=size=128x96:rate=30:duration=1','-an','-c:v','libvpx-vp9','-threads','1','-n',webm]);
 cases.push({id:'webm',operation:'video',profile:videoProfile,limits:{maxSourceBytes:1024*1024,maxOutputBytes:1024*1024,maxWidth:64,maxHeight:64},input:{source:[...await readFile(webm)],sourceVersionId:'fixture:webm',contentType:'video/webm'}});
 cases.push({...structuredClone(cases[0]),id:'audio-invalid-source',expectedOk:false,input:{source:[1,2,3],sourceVersionId:'fixture:bad',contentType:'audio/wav'}});
 cases.push({...structuredClone(cases[2]),id:'video-invalid-source',expectedOk:false,input:{source:[1,2,3],sourceVersionId:'fixture:bad',contentType:'video/mp4'}});
 cases.push({...structuredClone(cases[0]),id:'audio-output-too-small',expectedOk:false,limits:{maxSourceBytes:1024*1024,maxOutputBytes:1}});
 cases.push({...structuredClone(cases[2]),id:'video-output-too-small',expectedOk:false,limits:{maxSourceBytes:1024*1024,maxOutputBytes:1,maxWidth:64,maxHeight:64}});
 for(const c of cases){
  const tools=new FfmpegVideoToolAdapter({ffmpegPath:ffmpeg,ffprobePath:ffprobe,timeoutMs:10_000,maxFrameWidth:320});let result;
  try{const processor=c.operation==='audio'?new FfmpegAudioProcessor(tools,c.profile,c.limits):c.operation==='video'?new FfmpegVideoProcessor(tools,c.profile,c.limits):new FfmpegPosterProcessor(tools,c.profile,c.limits.maxOutputBytes);const media=await processor.process({...c.input,source:Uint8Array.from(c.input.source)});media.renditions=media.renditions.map(r=>({...r,body:[...r.body]}));result={ok:true,result:JSON.parse(JSON.stringify(media))};}catch{result={ok:false};}
  assert.equal(result.ok,c.expectedOk??true,'Native Node fixture: '+c.id);nodes.push(result);
 }
 const rust=JSON.parse(execFileSync('cargo',['+1.100.0','run','--quiet','--locked','--offline','--manifest-path','rust/adapters/media-ffmpeg/Cargo.toml','--bin','native-processor-parity'],{cwd:root,input:JSON.stringify({ffmpeg,ffprobe,cases}),encoding:'utf8',maxBuffer:64*1024*1024,timeout:600_000}));
 assert.equal(rust.length,nodes.length);
 for(let i=0;i<rust.length;i++){
  // Hash-only comparisons could hide length or metadata differences. Compare
  // complete private bytes, lineage and metadata before independent full decode.
  assert.deepEqual(rust[i],nodes[i],'Native Node/Rust full result: '+cases[i].id);
  if(rust[i].ok){const r=rust[i].result.renditions[0],path=join(directory,'verified-'+i);await writeFile(path,Uint8Array.from(r.body));run(['-xerror','-i',path,'-f','null','-']);const probe=JSON.parse(execFileSync(ffprobe,['-v','error','-show_format','-show_streams','-of','json',path],{encoding:'utf8',timeout:10_000}));assert.ok(!JSON.stringify(probe).includes('synthetic-private-fixture'),'Input tags removed: '+cases[i].id);}
 }
 console.log(`${cases.length} native Node/Rust media cases passed with identical bytes/metadata and full output decoding.`);
}finally{await rm(directory,{recursive:true,force:true});}
