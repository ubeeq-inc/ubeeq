// Exercise both public boundaries against the same immutable Cognito events.
// The only servers are a loopback Lambda Runtime API and a delegate stub.
import assert from 'node:assert/strict';
import {execFileSync, spawn} from 'node:child_process';
import {createHash} from 'node:crypto';
import {once} from 'node:events';
import {readFileSync} from 'node:fs';
import {createServer} from 'node:http';
import {fileURLToPath} from 'node:url';

const root = fileURLToPath(new URL('../', import.meta.url));
const read = name => readFileSync(new URL('../migration/'+name+'.json', import.meta.url));
const shared = read('customer-scope-parity');
const baseline = JSON.parse(shared);
function suite(kind) {
  const data = JSON.parse(read('customer-scope-'+kind+'-parity'));
  assert.equal(data.sharedSha256, createHash('sha256').update(shared).digest('hex'));
  assert.equal(data.rust.manifest, baseline.rust.manifest);
  const cases = data.cases.map(spec => {
    const c = baseline.cases.find(row => row.id === (spec.from ?? spec.id));
    assert.ok(c, spec.id);
    return {...c, ...spec};
  });
  for (const c of baseline.cases) assert.ok(cases.some(row => row.id === c.id), c.id);
  return {...data, cases};
}
const entry = suite('package'), lambda = suite('lambda');
assert.equal(entry.node.source, 'adapters/aws/src/index.ts');
assert.equal(lambda.node.source, 'deployments/aws-serverless/customer-scope-claims/customer-issued-scope-handler.mjs');
const build = execFileSync('cargo', ['+1.100.0','build','--locked','--offline',
  '--manifest-path',lambda.rust.manifest,'--bins','--message-format=json'], {
  cwd:root, encoding:'utf8', maxBuffer:32*1024*1024,
});
const artifacts = build.trim().split('\n').map(line => JSON.parse(line));
function binary(name) {
  const artifact = artifacts.find(a => a.target?.name === name && a.executable);
  assert.ok(artifact, name);
  return artifact.executable;
}
async function outcome(call) {
  try { return {ok:true,value:await call()}; }
  catch { return {ok:false}; }
}

const adapter = await import('@ubeeq/adapter-aws');
const factory = adapter[entry.node.export];
assert.equal(typeof factory,'function');
const rust = JSON.parse(execFileSync(binary(entry.rust.bin), [], {
  input: JSON.stringify(entry.cases), encoding:'utf8',
}));
assert.equal(rust.length,entry.cases.length);
for (const [i,c] of entry.cases.entries()) {
  const delegate = c.delegateError ? async () => { throw Error('fixture failure'); }
    : c.delegated ? async () => structuredClone(c.delegated) : undefined;
  const result = await outcome(() => factory(c.configuration,delegate)(structuredClone(c.event)));
  assert.equal(result.ok,c.expectedOk,c.id);
  assert.deepEqual(result,rust[i],c.id);
}
console.log(entry.cases.length+' compiled AWS adapter comparisons passed.');

const version = 'arn:aws:lambda:us-east-2:123456789012:function:fixture:7';
const prefix = '/2018-06-01/runtime/invocation/';
const bootstrap = binary(lambda.rust.bin);
// Do not inherit real credentials, endpoints, profiles or proxies.
for (const name of Object.keys(process.env)) {
  if (/^(AWS_|CUSTOMER_SCOPE_|(https?|all)_proxy)/i.test(name)) delete process.env[name];
}
const aws = {
  AWS_ACCESS_KEY_ID:'synthetic', AWS_SECRET_ACCESS_KEY:'synthetic',
  AWS_EC2_METADATA_DISABLED:'true', AWS_REGION:'us-east-1',
  AWS_CONFIG_FILE:'/dev/null', AWS_SHARED_CREDENTIALS_FILE:'/dev/null',
};
Object.assign(process.env,aws);
const { [lambda.node.export]: handler } = await import(new URL('../'+lambda.node.source,import.meta.url));
assert.equal(typeof handler,'function');

async function compare(c) {
  const mode = c.delegate ?? (c.delegateError ? 'function-error' : c.delegated ? 'reply' : 'none');
  const arn = mode === 'none' ? '' : mode === 'alias' ? version.replace(/7$/,'current')
    : mode === 'unversioned' ? version.slice(0,-2) : version;
  const calls = [];
  const results = [];
  const count = c.id === 'replay' ? 2 : 1;
  let sent = 0;
  const {promise,resolve,reject} = Promise.withResolvers();
  const server = createServer(async (req,res) => {
    try {
      if (req.method === 'GET' && req.url === prefix+'next') {
        if (sent === count) return; // The runtime polls until terminated.
        res.writeHead(200,{
          'lambda-runtime-aws-request-id':'event-'+(++sent),
          'lambda-runtime-deadline-ms':String(Date.now()+15000),
          'lambda-runtime-invoked-function-arn':version,
          'content-type':'application/json',
        });
        return res.end(JSON.stringify(c.event));
      }
      const chunks = [];
      for await (const chunk of req) chunks.push(chunk);
      const body = JSON.parse(Buffer.concat(chunks).toString());
      assert.equal(req.method,'POST');
      if (req.url.startsWith(prefix)) {
        const id = prefix+'event-'+(results.length+1);
        assert.ok(req.url === id+'/response' || req.url === id+'/error', req.url);
        results.push(req.url.endsWith('/response') ? {ok:true,value:body} : {ok:false});
        res.writeHead(202).end();
        if (results.length === count) resolve(results);
        return;
      }
      assert.equal(decodeURIComponent(req.url.split('?')[0]),'/2015-03-31/functions/'+version+'/invocations');
      assert.equal(req.headers['x-amz-invocation-type'],'RequestResponse');
      assert.match(req.headers.authorization,/\/us-east-2\/lambda\/aws4_request/);
      calls.push(body);
      if (mode === 'lost-reply') return req.socket.destroy();
      if (mode === 'delegate-denied') return res.writeHead(403).end('{"message":"denied"}');
      if (mode === 'function-error') res.setHeader('x-amz-function-error','Unhandled');
      if (mode === 'accepted') res.statusCode = 202;
      res.end(mode === 'empty' ? '' : mode === 'invalid-json' ? '{' : JSON.stringify(c.delegated ?? c.event));
    } catch (error) {
      reject(error);
      res.destroy();
    }
  });
  server.listen(0,'127.0.0.1');
  await once(server,'listening');
  const address = '127.0.0.1:'+server.address().port;
  const env = {...aws, AWS_ENDPOINT_URL_LAMBDA:'http://'+address,
    CUSTOMER_SCOPE_CLIENT_IDS:c.configuration.clientIds.join(','),
    CUSTOMER_SCOPE_USER_POOL_ID:c.configuration.userPoolId,
    CUSTOMER_SCOPE_DELEGATE_ARN:arn,
  };
  Object.assign(process.env,env);
  let child;
  const timer = setTimeout(() => reject(Error(c.id+' timed out')), 25000);
  try {
    const expected = [];
    for (let i=0;i<count;i++) {
      const result = await Promise.race([outcome(() => handler(structuredClone(c.event))),promise]);
      assert.equal(result.ok,c.expectedOk,'Node '+c.id);
      expected.push(result);
    }
    const forwarded = mode !== 'none' && mode !== 'forbidden' && !c.startupError;
    const nodeCalls = calls.splice(0);
    assert.equal(nodeCalls.length,forwarded ? count : 0,'Node calls '+c.id);
    for (const event of nodeCalls) assert.deepEqual(event,c.event,c.id);
    child = spawn(bootstrap,[],{env:{...env,AWS_LAMBDA_RUNTIME_API:address,
      AWS_LAMBDA_FUNCTION_NAME:'fixture',AWS_LAMBDA_FUNCTION_VERSION:'1',
      AWS_LAMBDA_FUNCTION_MEMORY_SIZE:'128'},stdio:['ignore','ignore','pipe']});
    let diagnostic = '';
    child.stderr.on('data',data => { diagnostic += data; });
    child.once('error',reject);
    child.once('close',code => {
      if (c.startupError && code === 1 && !sent && diagnostic.includes(c.startupError)) resolve([{ok:false}]);
      else reject(Error(c.id+' unexpected exit '+code+' '+diagnostic));
    });
    assert.deepEqual(await promise,expected,'Rust '+c.id);
    assert.deepEqual(calls,nodeCalls,'Rust calls '+c.id);
  } finally {
    clearTimeout(timer);
    child?.kill();
    server.closeAllConnections();
    server.close();
  }
}
for (const c of lambda.cases) await compare(c);
console.log(lambda.cases.length+' Lambda bootstrap comparisons passed.');
