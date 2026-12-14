// A synthetic SSH endpoint with a minimal SFTP v3 filesystem. No disk access.
import assert from "node:assert/strict";
import {spawn} from "node:child_process";
import {createHash} from "node:crypto";
import {once} from "node:events";
import {createRequire} from "node:module";
const {Server,utils}=createRequire(new URL("../packages/integrations/package.json",import.meta.url))("ssh2");
const u32=n=>{const b=Buffer.alloc(4); b.writeUInt32BE(n); return b;};
const string=s=>Buffer.concat([u32(Buffer.byteLength(s)),Buffer.from(s)]);
function fixture(stream,files,atomic){
  let pending=Buffer.alloc(0);
  const packet=(type,...parts)=>stream.write(string(Buffer.concat([Buffer.of(type),...parts])));
  stream.on("data",chunk=>{
    pending=Buffer.concat([pending,chunk]);
    while(pending.length>=4){
      const end=4+pending.readUInt32BE();
      if(end>pending.length)return;
      const body=pending.subarray(4,end);
      pending=pending.subarray(end);
      const type=body[0],id=body.subarray(1,5);
      if(type===1){
        if(atomic)packet(2,u32(3),string("posix-rename@openssh.com"),string("1"));
        else packet(2,u32(3));
        continue;
      }
      let i=5;
      const integer=()=>{const n=body.readUInt32BE(i);i+=4;return n;};
      const bytes=()=>{const n=integer(),v=body.subarray(i,i+n);i+=n;return v;};
      const text=()=>bytes().toString();
      const status=n=>packet(101,id,u32(n),string(""),string(""));
      const name=p=>packet(104,id,u32(1),string(p),string(""),u32(0));
      const p=text();
      if(type===200){
        assert.equal(p,"posix-rename@openssh.com");
        const from=text(),to=text();
        assert.match(to,/^\/managed\/(current|\.ubeeq-probe-[a-f0-9]+\/b)$/);
        assert.ok(files.get(from)?.link);
        files.set(to,files.get(from));files.delete(from);status(0);
        continue;
      }
      if(type===20){
        // This fixture identifies as OpenSSH and uses its reversed field order.
        assert.match(p,/^(releases\/[a-f0-9]{64}|disabled-2|first|second)$/);
        const link=text();
        assert.match(link,/^\/managed\/\.(current-|ubeeq-probe-)/);
        files.set(link,{link:p});status(0);
        continue;
      }
      assert.match(p,/^\/managed(\/|$)/);
      const file=files.get(p);
      switch(type){
        case 3: {
          const flags=integer();
          if(flags===1)assert.ok(Buffer.isBuffer(file));
          else{
            assert.equal(flags,2|8|32);
            assert.equal(file,undefined);
            files.set(p,Buffer.alloc(0));
          }
          packet(102,id,string(p));break;
        }
        case 4: status(0);break;
        case 5: {
          const offset=Number(body.readBigUInt64BE(i));i+=8;
          const size=integer();
          if(offset>=file.length)status(1);
          else packet(103,id,string(file.subarray(offset,offset+size)));
          break;
        }
        case 6: {
          const offset=Number(body.readBigUInt64BE(i));i+=8;
          assert.equal(offset,file.length);
          files.set(p,Buffer.concat([file,bytes()]));status(0);break;
        }
        case 7:
          if(p==="/managed/denied")status(3);
          else if(!file)status(2);
          else packet(105,id,u32(4),u32(file.dir?0o40750:file.link?0o120777:0o100640));
          break;
        case 11: assert.ok(file.dir);packet(102,id,string(p));break;
        case 12: assert.equal(p,"/managed/disabled-2");status(1);break;
        case 13:
          assert.ok(Buffer.isBuffer(file)||file.link);files.delete(p);status(0);break;
        case 18: {
          const to=text();
          assert.ok(Buffer.isBuffer(file));
          assert.ok(!files.has(to));
          assert.ok(to==="/managed/index.html"||to==="/managed/ubeeq-release.json");
          files.set(to,file);files.delete(p);status(0);break;
        }
        case 14: assert.equal(file,undefined);files.set(p,{dir:true});status(0);break;
        case 15:
          assert.ok(file.dir);
          assert.ok(![...files.keys()].some(path=>path.startsWith(p+"/")));
          files.delete(p);status(0);break;
        case 16: name(p);break;
        case 19: name(file.link);break;
        default: assert.fail("Unexpected SFTP operation "+type);
      }
    }
  });
}
export async function verifySftpTransport(){
  const host=utils.generateKeyPairSync("ed25519");
  const client=utils.generateKeyPairSync("ed25519",{cipher:"aes256-ctr",passphrase:"local-test"});
  const publicKey=utils.parseKey(client.public);
  const fingerprint="SHA256:"+createHash("sha256").update(utils.parseKey(host.public).getPublicSSH()).digest("base64").replace(/=+$/,"");
  const files=new Map([["/managed",{dir:true}],["/managed/ubeeq-owner.txt",Buffer.from("a".repeat(64))]]);
  let connections=0,authenticated=0;
  const server=new Server({ident:"OpenSSH_9.6",hostKeys:[host.private]},peer=>{
    const n=++connections;
    peer.on("error",()=>{});
    peer.on("authentication",ctx=>{
      assert.notEqual(n,1,"authentication attempted with a mismatched host key");
      if(ctx.method!=="publickey"||ctx.username!=="test"||!ctx.key.data.equals(publicKey.getPublicSSH()))return ctx.reject();
      if(ctx.signature&&publicKey.verify(ctx.blob,ctx.signature)!==true)return ctx.reject();
      ctx.accept();
    });
    peer.on("ready",()=>{
      authenticated++;
      peer.on("session",accept=>accept().on("subsystem",(accept,reject,request)=>{
        assert.equal(request.name,"sftp");
        if(n===4)files.set("/managed/index.html",Buffer.from("old"));
        fixture(accept(),files,n===2);
      }));
    });
  });
  server.listen(0,"127.0.0.1");
  await once(server,"listening");
  try{
    const test=spawn("cargo",["test","--locked","--manifest-path","rust/integrations/website-hosting/Cargo.toml",
      "--test","transport","loopback","--","--ignored","--exact"],{stdio:["pipe","inherit","inherit"]});
    test.stdin.end(JSON.stringify({fingerprint,port:server.address().port,key:client.private}));
    const [code]=await once(test,"close");
    assert.equal(code,0);
    assert.ok(![...files.keys()].some(p=>p.includes(".ubeeq-probe-")));
    assert.equal(connections,4);
    assert.equal(authenticated,3);
    assert.ok(!files.has("/managed/index.html"));
    assert.ok(!files.has("/managed/ubeeq-release.json"));
    assert.equal(files.get("/managed/current").link,"disabled-2");
    assert.equal(files.get("/managed/releases/"+"d".repeat(64)+"/index.html").length,70001);
  }finally{server.close();}
}
