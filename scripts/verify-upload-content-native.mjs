import assert from "node:assert/strict";
import https from "node:https";
import { once } from "node:events";
import { mkdtemp, readFile, writeFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { execFile, execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
const directory = await mkdtemp(join(tmpdir(), "ubeeq-upload-tls-"));
const certificate = join(directory, "ca.crt"),
  serverCertificate = join(directory, "server.crt"),
  serverKey = join(directory, "server.key");
const modes = [
  "success",
  "failure",
  "redirect",
  "stream-success",
  "stream-failure",
  "stream-redirect",
];
const body = [1, 2, 3],
  checksum = createHash("sha256").update(Uint8Array.from(body)).digest("hex");
const nodeScript = `
import {writeBoundedUploadContent,writeBoundedUploadStream} from './packages/storage/dist/index.js';
let s='';for await(const chunk of process.stdin)s+=chunk;const c=JSON.parse(s),url=new URL(c.upload.parts[0].url);
if(url.protocol!=='https:'||url.hostname!=='127.0.0.1'||!url.port)throw Error('Explicit TLS loopback required');
let ok=true;try{if(c.stream)await writeBoundedUploadStream({uploads:{},upload:c.upload,cellId:'cell',creatorId:'creator',openBody:async function*(){for(const b of c.body)yield Uint8Array.of(b)}});else await writeBoundedUploadContent({uploads:{},upload:c.upload,cellId:'cell',creatorId:'creator',body:Uint8Array.from(c.body)});}catch{ok=false;}
console.log(JSON.stringify({ok}));`;
function child(cmd, args, input, env = {}) {
  return new Promise((resolve, reject) => {
    const p = execFile(
      cmd,
      args,
      {
        timeout: 120000,
        maxBuffer: 8 * 1024 * 1024,
        env: { ...process.env, ...env },
      },
      (error, stdout, stderr) =>
        error
          ? reject(Object.assign(error, { stderr }))
          : resolve(JSON.parse(stdout)),
    );
    p.stdin.end(JSON.stringify(input));
  });
}
try {
  await writeFile(
    join(directory, "ca.cnf"),
    "[req]\nprompt=no\ndistinguished_name=dn\nx509_extensions=ext\n[dn]\nCN=Ephemeral Ubeeq test CA\n[ext]\nbasicConstraints=critical,CA:TRUE\nkeyUsage=critical,keyCertSign,cRLSign\n",
  );
  await writeFile(
    join(directory, "server.cnf"),
    "basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature,keyEncipherment\nextendedKeyUsage=serverAuth\nsubjectAltName=DNS:localhost,IP:127.0.0.1\n",
  );
  const ssl = (args) =>
    execFileSync("openssl", args, { stdio: ["ignore", "ignore", "pipe"] });
  ssl([
    "req",
    "-x509",
    "-newkey",
    "rsa:2048",
    "-nodes",
    "-keyout",
    join(directory, "ca.key"),
    "-out",
    certificate,
    "-days",
    "1",
    "-sha256",
    "-config",
    join(directory, "ca.cnf"),
  ]);
  ssl([
    "req",
    "-newkey",
    "rsa:2048",
    "-nodes",
    "-keyout",
    serverKey,
    "-out",
    join(directory, "server.csr"),
    "-subj",
    "/CN=localhost",
  ]);
  ssl([
    "x509",
    "-req",
    "-in",
    join(directory, "server.csr"),
    "-CA",
    certificate,
    "-CAkey",
    join(directory, "ca.key"),
    "-CAcreateserial",
    "-out",
    serverCertificate,
    "-days",
    "1",
    "-sha256",
    "-extfile",
    join(directory, "server.cnf"),
  ]);
  const tls = {
    key: await readFile(serverKey),
    cert: await readFile(serverCertificate),
  };
  async function run(language, mode) {
    const stream = mode.startsWith("stream-");
    mode = mode.replace(/^stream-/, "");
    const calls = [];
    let serverError,
      socketClosed = false,
      close;
    const closed = new Promise((resolve) => (close = resolve));
    const server = https.createServer(tls, async (req, res) => {
      try {
        req.socket.on("close", () => {
          socketClosed = true;
          close();
        });
        const chunks = [];
        for await (const chunk of req) chunks.push(chunk);
        const bytes = Buffer.concat(chunks);
        calls.push({
          method: req.method,
          path: req.url,
          headers: {
            "x-owned": req.headers["x-owned"],
            "content-length": req.headers["content-length"],
          },
          body: [...bytes],
        });
        assert.equal(req.method, "PUT");
        assert.equal(req.url, "/upload");
        assert.equal(req.headers["x-owned"], "bound");
        assert.deepEqual([...bytes], body);
        if (mode === "redirect") {
          res.writeHead(307, { location: "/follow" });
          res.end();
          return;
        }
        // Leave a huge response unfinished. Collecting it would hang; cancellation
        // or dropping the provider response must allow the call to finish promptly.
        res.writeHead(mode === "failure" ? 500 : 200, {
          "content-length": String(1024 ** 3),
        });
        res.flushHeaders();
      } catch (e) {
        serverError = e;
        res.destroy();
      }
    });
    server.listen(0, "127.0.0.1");
    await once(server, "listening");
    const upload = {
      uploadId: "owned",
      expiresAt: "2099-01-01T00:00:00.000Z",
      object: {
        key: "cells/cell/creators/creator/exports/output",
        scope: "private",
        byteLength: body.length,
        checksum,
      },
      parts: [
        {
          partNumber: 1,
          url: "https://127.0.0.1:" + server.address().port + "/upload",
          headers: { "x-owned": "bound" },
        },
      ],
    };
    let result;
    try {
      result =
        language === "node"
          ? await child(
              process.execPath,
              ["--input-type=module", "-e", nodeScript],
              { upload, body, stream },
              { NODE_EXTRA_CA_CERTS: certificate, NO_PROXY: "127.0.0.1" },
            )
          : await child(
              "cargo",
              [
                "+1.100.0",
                "run",
                "--locked",
                "--offline",
                "--quiet",
                "--manifest-path",
                "rust/packages/storage/Cargo.toml",
                "--bin",
                "native-content-parity",
              ],
              { upload, body, certificate, stream },
              { NO_PROXY: "127.0.0.1" },
            );
      let timer;
      await Promise.race([
        closed,
        new Promise(
          (_, reject) =>
            (timer = setTimeout(
              () => reject(Error("Response body was not released")),
              5000,
            )),
        ),
      ]).finally(() => clearTimeout(timer));
    } finally {
      server.closeAllConnections();
      await new Promise((resolve) => server.close(resolve));
    }
    if (serverError) throw serverError;
    assert.equal(socketClosed, true);
    assert.equal(calls.length, 1, "Redirect must not issue another write");
    assert.equal(result.ok, mode === "success");
    return { result, calls };
  }
  for (const mode of modes)
    assert.deepEqual(
      await run("rust", mode),
      await run("node", mode),
      "Actual TLS byte transport: " + mode,
    );
  if (process.env.UPLOAD_CONTENT_NATIVE_RECEIPT) {
    const hash = (s) => createHash("sha256").update(s).digest("hex"),
      sourceSha256 = {};
    for (const path of [
      "package-lock.json",
      "packages/storage/src/bounded-upload-content.ts",
      "packages/storage/src/bounded-upload-stream.ts",
      "rust/packages/ecmascript-date/src/lib.rs",
      "rust/packages/ecmascript-date/src/parser.rs",
      "rust/packages/storage/src/upload_stream.rs",
      "packages/storage/src/object-key-scope.ts",
      "rust/packages/storage/Cargo.toml",
      "rust/packages/storage/Cargo.lock",
      "rust/packages/storage/src/lib.rs",
      "rust/packages/storage/src/bin/native-content-parity.rs",
      "scripts/verify-upload-content-native.mjs",
    ])
      sourceSha256[path] = hash(await readFile(path));
    await writeFile(
      process.env.UPLOAD_CONTENT_NATIVE_RECEIPT,
      JSON.stringify(
        {
          schemaVersion: 1,
          scope: "actual-tls-upload-transport",
          cases: modes.length,
          ids: modes,
          fixtureSha256: hash(
            JSON.stringify({
              modes,
              body,
              responseByteLength: 1024 ** 3,
              headers: { "x-owned": "bound" },
              redirect: 307,
              error: 500,
            }),
          ),
          sourceSha256,
          platform: process.platform,
          architecture: process.arch,
        },
        null,
        2,
      ) + "\n",
    );
  }
  console.log(
    "6 Node/Rust TLS comparisons passed for buffered and streamed uploads.",
  );
} finally {
  await rm(directory, { recursive: true, force: true });
}
