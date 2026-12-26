import { test } from "node:test";
import assert from "node:assert/strict";
import { generateKeyPairSync, createPublicKey, verify } from "node:crypto";
import { download, prepare, publicKey, publish, pruneKeys, verifyLive } from "./publish-updates.mjs";

const {privateKey:key}=generateKeyPairSync("ed25519");
const make=v=>prepare(v,"更新说明",file=>Buffer.from(file),key);

test("a broken connection cannot prepend a partial package to the retry", () => {
  let calls = 0;
  const partial = Object.assign(new Error("short transfer"), {status:18, stdout:Buffer.from("ABCD")});
  const bytes = download("example.zip", (_, args) => {
    calls++;
    if (args.includes("--retry")) return Buffer.from("ABCDABCDEFGH");
    if (calls === 1) throw partial;
    return Buffer.from("ABCDEFGH");
  });
  assert.equal(bytes.toString(), "ABCDEFGH");
  assert.equal(calls, 2);
  calls = 0;
  assert.throws(() => download("example.zip", () => { calls++; throw partial; }), /short transfer/);
  assert.equal(calls, 4);
});

test("four native installers and four portable ZIPs must all verify before rollout",()=>{
  const store=memoryStore();
  publish(store,make("0.4.0"),key);
  const release=make("0.4.4");
  const previous=store.get("desktop/latest.json");
  assert.equal(release.packages.size,8);
  const bad="desktop/0.4.4/MyNote-0.4.4-windows-arm64-portable.zip";
  assert.throws(()=>publish({...store,get:path=>path===bad?Buffer.from("corrupt"):store.get(path)},release,key));
  assert.equal(store.get("desktop/latest.json"),previous);
  publish(store,release,key);
  verifyLive("0.4.4",publicKey(key),path=>store.get("desktop/"+path));
  const files=JSON.parse(JSON.parse(release.envelope).payload).files;
  for (const platform of ["windows-x64","windows-arm64","macos-x86_64","macos-arm64"]) {
    assert.notEqual(files[platform].sha256,files[platform+"-portable"].sha256);
  }
});

test("0.6.4 signs both formats for two targets and preserves the previous downloads",()=>{
  const store = memoryStore();
  const previous = make("0.6.3");
  publish(store, previous, key);
  const release = make("0.6.4");
  const files = JSON.parse(JSON.parse(release.envelope).payload).files;
  assert.deepEqual(Object.keys(files).sort(), ["macos-arm64","macos-arm64-portable","windows-x64","windows-x64-portable"]);
  publish(store, release, key);
  verifyLive("0.6.4",publicKey(key),path=>store.get("desktop/"+path));
  for (const [path, bytes] of previous.packages) assert.deepEqual(store.get(path), bytes);
  assert.equal(make("0.6.5").packages.size, 4);
  assert.equal(make("0.6.6").packages.size, 4);
  assert.equal(make("0.6.7").packages.size, 4);
  assert.equal(make("0.6.8").packages.size, 4);
  assert.equal(make("0.7.0").packages.size, 4);
  assert.equal(make("0.7.3").packages.size, 4);
  assert.equal(make("0.7.2").packages.size, 4);
  assert.equal(make("0.7.1").packages.size, 4);
  assert.equal(make("0.6.9").packages.size, 4);
  assert.equal(make("0.6.10").packages.size, 8);
});

function memoryStore() {
  const objects=new Map();
  return {
    objects,
    list:()=>[...objects.keys()].map(Key=>({Key,ETag:"test"})),
    get:k=>objects.get(k),
    put(k,data,etag) {
      assert.equal(etag,objects.has(k)?"test":null);
      objects.set(k,data);
    },
    remove:k=>objects.delete(k),
  };
}

test("packages precede the signed pointer, three previous releases survive numeric ordering",()=>{
  const store=memoryStore();
  for(const v of ["0.3.7","0.3.8","0.3.9","0.3.10","0.3.11","0.4.0"]) publish(store,make(v),key);
  const expected=["0.3.9","0.3.10","0.3.11","0.4.0"];
  assert.equal(store.objects.size,17);
  for(const v of expected) assert(store.objects.has("desktop/"+v+"/manifest.json"));
  const {payload,signature}=JSON.parse(store.get("desktop/latest.json"));
  assert.equal(JSON.parse(payload).version,"0.4.0");
  assert.equal(Buffer.from(publicKey(key),"base64").length,32);
  assert(verify(null,Buffer.from(payload),createPublicKey(key),Buffer.from(signature,"base64")));
  assert.throws(()=>publish(store,make("0.3.10"),key));
  assert.throws(()=>publish(store,prepare("0.4.0","changed",()=>Buffer.from("changed"),key),key));
  publish(store,make("0.4.0"),key);
  assert.equal(store.objects.size,17);
});
test("failed upload leaves the old release and its history intact",()=>{
  const store=memoryStore();
  for(const v of ["1.0.0","1.0.1","1.0.2","1.0.3"]) publish(store,make(v),key);
  const old=store.get("desktop/latest.json");
  const broken={...store,get:k=>k.endsWith(".exe") ? Buffer.from("partial") : store.get(k)};
  assert.throws(()=>publish(broken,make("1.0.4"),key));
  assert.equal(store.get("desktop/latest.json"),old);
  assert(store.objects.has("desktop/1.0.0/manifest.json"));
  publish(store,make("1.0.4"),key);
  assert(!store.objects.has("desktop/1.0.0/manifest.json"));
});
test("retention ignores unrelated and future objects",()=>{
  assert.deepEqual(pruneKeys(["backup/0.1.0/manifest.json","desktop/../manifest.json","desktop/1.0.5/manifest.json","desktop/0.1.0/other.md"],"1.0.1"),[]);
  for(const v of ["0.01.0","v1.0.0","1.0.0-rc.1","99.0.0","../test"]) assert.throws(()=>make(v));
});

test("repeating a successful release checks every object without rewriting it",()=>{
  const store=memoryStore();
  const release=make("0.3.13");
  publish(store,release,key);
  const writes=[];
  publish({...store,put:k=>writes.push(k)},release,key);
  assert.deepEqual(writes,[]);
  store.objects.set([...release.packages.keys()][0],Buffer.from("partial"));
  assert.throws(()=>publish(store,release,key),/Remote content differs/);
});

test("live checks reject an old pointer, wrong key, or a changed installer",()=>{
  const release=make("0.3.13");
  const read=path=>path==="latest.json"?release.envelope:release.packages.get("desktop/"+path);
  verifyLive("0.3.13",publicKey(key),read);
  assert.throws(()=>verifyLive("0.3.14",publicKey(key),read),/version/);
  const other=generateKeyPairSync("ed25519").privateKey;
  assert.throws(()=>verifyLive("0.3.13",publicKey(other),read),/signature/);
  assert.throws(()=>verifyLive("0.3.13",publicKey(key),path=>
    path.endsWith("arm64.pkg")?Buffer.alloc(read(path).length):read(path)),/checksum/);
});
