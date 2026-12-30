import assert from 'node:assert/strict';
import {spawn,execFileSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {once} from 'node:events';
import {mkdtempSync,readFileSync,rmSync} from 'node:fs';
import {createServer, request} from 'node:http';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {gzipSync} from 'node:zlib';
import {web} from '../apps/reference-api/dist/lambda.js';
import {createReferenceHandler} from '../apps/web-reference/src/server.mjs';

const root = fileURLToPath(new URL('../',import.meta.url));
const dir = 'deployments/aws-serverless/reference-web-rust';
const raw = readFileSync(join(root,'migration/reference-web-lambda.json'));
const suite = JSON.parse(raw);
const http = JSON.parse(readFileSync(join(root,'migration/reference-web-handler.json')));
assert.equal(http.sharedSha256,createHash('sha256').update(raw).digest('hex'));
assert.deepEqual(http.cases,suite.cases.map(({id}) => ({id})));
assert.deepEqual(http.node,{source:'apps/web-reference/src/server.mjs',export:'createReferenceHandler'});
assert.deepEqual(suite.node,{source:'apps/reference-api/src/lambda.ts',export:'web'});
assert.deepEqual(suite.rust,http.rust);
assert.equal(suite.rust.manifest,dir+'/Cargo.toml');
const artifacts = execFileSync('cargo',['+1.100.0','build','--locked','--offline',
  '--manifest-path',suite.rust.manifest,'--bin','bootstrap','--message-format=json'],
  {cwd:root,encoding:'utf8',maxBuffer:32*1024*1024});
const binary = artifacts.trim().split('\n').map(line=>JSON.parse(line))
  .find(item=>item.target?.name==='bootstrap' && item.executable).executable;
const task = mkdtempSync(join(tmpdir(),'reference-web-parity-'));
const servers = [];
async function start(handle) {
  const server = createServer(handle);
  servers.push(server);
  server.listen(0,'127.0.0.1');
  await once(server,'listening');
  return '127.0.0.1:'+server.address().port;
}
async function bytes(request) {
  const chunks = [];
  for await (const chunk of request) chunks.push(chunk);
  return Buffer.concat(chunks);
}

const calls = [];
const binaryBody = Buffer.from([0,255,42]);
const headers = {
  authorization:'Bearer synthetic', 'idempotency-key':'fixture',
  origin:'https://example.invalid', 'paypal-transmission-id':'fixture',
  'content-type':'application/octet-stream',
};
const privateHeaders = {cookie:'private=synthetic','x-internal':'discard'};
async function upstream(req,res) {
  const body = await bytes(req);
  const observed = Object.fromEntries([...Object.keys(headers),...Object.keys(privateHeaders)]
    .filter(name=>name in req.headers).map(name=>[name,req.headers[name]]));
  calls.push({method:req.method,url:req.url,headers:observed,body});
  res.setHeader('set-cookie','discard=1');
  res.setHeader('x-internal','discard');
  if (req.url === '/api/offers' && req.method === 'POST') return req.socket.destroy();
  if (req.url === '/api/downloads/file') {
    res.writeHead(200,{'content-length':'100'});
    res.write('incomplete',()=>res.destroy());
    return;
  }
  if (req.url === '/v1/redirect') return res.writeHead(302,{location:'/never-follow'}).end();
  if (req.url === '/v1/empty') return res.writeHead(204).end();
  if (req.url.startsWith('/v1/files/')) {
    res.writeHead(206,{'content-type':'application/octet-stream','content-encoding':'gzip',
      'content-disposition':'attachment','cache-control':'private','x-request-id':'example',
      'access-control-allow-origin':headers.origin,'vary':'origin','etag':'"fixture"'});
    return res.end(gzipSync(binaryBody));
  }
  res.writeHead(req.url === '/api/me' ? 403 : req.url === '/api/checkouts' ? 201 : 200,
    {'content-type':'application/json'});
  res.end(JSON.stringify({path:req.url}));
}

function input(c) {
  const method = c.method ?? 'GET';
  const body = c.binary ? binaryBody : Buffer.from(c.size ? 'x'.repeat(c.size) : c.body ?? '');
  const event = {
    rawPath:c.path,rawQueryString:c.query ?? '',requestContext:{http:{method}},
    headers:{...headers,...privateHeaders},isBase64Encoded:!!c.binary,
    body:body.toString(c.binary?'base64':'utf8'),
  };
  return {method,body,event};
}
function verifyCalls(c) {
  const {method,body} = input(c);
  assert.deepEqual(calls.splice(0), c.target ? [{method,url:c.target,headers,body}] : [],c.id);
}
function canonical(c,status,values,body) {
  assert.equal(status,c.status,c.id);
  const selected = {'cache-control':'no-store',...values};
  for (const name of ['connection','content-length','keep-alive','transfer-encoding','date']) delete selected[name];
  assert.ok(!('set-cookie' in selected || 'x-internal' in selected),c.id);
  // HTTP HEAD suppresses the representation even when a bridge returned a body.
  if (c.method === 'HEAD') body = Buffer.alloc(0);
  if (c.binary) assert.deepEqual(body,binaryBody,c.id);
  const content = body.length && selected['content-type']?.includes('json')
    ? JSON.parse(body.toString()) : createHash('sha256').update(body).digest('hex');
  return {status,headers:selected,content};
}
function fromLambda(c,response) {
  assert.ok(response.headers['cache-control'],c.id);
  assert.equal(!!response.isBase64Encoded,!!c.binary,c.id);
  return canonical(c,response.statusCode,response.headers,
    Buffer.from(response.body,response.isBase64Encoded?'base64':'utf8'));
}

let child,timer;
try {
  execFileSync(process.execPath,[dir+'/package-assets.mjs',join(task,'assets')],{cwd:root});
  const api = 'http://'+await start(upstream);
  const app = 'http://'+await start(createReferenceHandler({referenceApiUrl:api}));
  process.env.UBEEQ_REFERENCE_WEB_API_URL = api;
  process.env.UBEEQ_REFERENCE_WEB_MODULE_PATH = new URL('../apps/web-reference/src/server.mjs',import.meta.url).href;
  const expected = [];
  for (const c of suite.cases) {
    const {method,body,event} = input(c);
    const result = fromLambda(c,await web(event));
    verifyCalls(c);
    const direct = await new Promise((resolve,reject)=>{
      const req = request(app+c.path+(c.query?'?'+c.query:''),{
        method,headers:{...event.headers,'content-length':body.length},
      },res=>bytes(res).then(data=>resolve({status:res.statusCode,headers:res.headers,data}),reject));
      req.once('error',reject);
      req.end(body);
    });
    assert.deepEqual(result,canonical(c,direct.status,direct.headers,direct.data),'HTTP '+c.id);
    verifyCalls(c);
    expected.push(result);
  }
  const prefix = '/2018-06-01/runtime/invocation/';
  const {promise,resolve,reject} = Promise.withResolvers();
  let index = 0;
  const runtime = await start(async (req,res)=>{
    try {
      const c = suite.cases[index];
      if (req.url === prefix+'next') {
        if (!c) return;
        res.writeHead(200,{'lambda-runtime-aws-request-id':c.id,
          'lambda-runtime-deadline-ms':String(Date.now()+30000),'content-type':'application/json'});
        return res.end(JSON.stringify(input(c).event));
      }
      assert.equal(req.url,prefix+c.id+'/response');
      const reply = JSON.parse((await bytes(req)).toString());
      if (c.method === 'HEAD') assert.equal(reply.body,'');
      assert.deepEqual(fromLambda(c,reply),expected[index],'Rust '+c.id);
      verifyCalls(c);
      index++;
      res.writeHead(202).end();
      if (index === suite.cases.length) resolve();
    } catch (error) { reject(error); res.destroy(); }
  });
  child = spawn(binary,[],{env:{AWS_LAMBDA_RUNTIME_API:runtime,AWS_LAMBDA_FUNCTION_NAME:'fixture',
    AWS_LAMBDA_FUNCTION_VERSION:'1',AWS_LAMBDA_FUNCTION_MEMORY_SIZE:'256',
    LAMBDA_TASK_ROOT:task,UBEEQ_REFERENCE_WEB_API_URL:api},stdio:['ignore','ignore','inherit']});
  child.once('error',reject);
  child.once('exit',code=>reject(Error('Unexpected bootstrap exit '+code)));
  timer = setTimeout(()=>reject(Error('Runtime timeout at '+suite.cases[index]?.id)),90000);
  await promise;
  console.log(index+' reference web events matched the Rust bootstrap.');
} finally {
  clearTimeout(timer);
  child?.kill();
  for (const server of servers) {
    server.closeAllConnections();
    server.close();
  }
  rmSync(task,{recursive:true,force:true});
}
