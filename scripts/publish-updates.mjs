// Run only on a trusted release host with final platform-signed installers.
import { createHash, createPrivateKey, createPublicKey, sign, verify } from "node:crypto";
import { readFileSync, writeFileSync, mkdtempSync, unlinkSync, rmdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { resolve, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { execFileSync } from "node:child_process";
import assert from "node:assert/strict";

const legacy = {
  "windows-x64": "windows-x64-Setup.exe",
  "macos-arm64": "macos-arm64.pkg",
  "macos-x86_64": "macos-x86_64.pkg",
};
const installers = {...legacy, "windows-arm64": "windows-arm64-Setup.exe"};
const suffixes = {
  ...installers,
  ...Object.fromEntries(Object.keys(installers).map(platform => [platform+"-portable", platform+"-portable.zip"])),
};
const limited = JSON.parse(readFileSync(new URL("./release-targets.json", import.meta.url), "utf8"));
function packagesFor(version) {
  if (rank(version) < rank("0.4.4")) return legacy;
  if (!Object.hasOwn(limited, version)) return suffixes;
  const targets = limited[version];
  assert(targets.length > 0 && targets.every(p => Object.hasOwn(installers, p)));
  return Object.fromEntries(targets.flatMap(p => [p, p + "-portable"]).map(p => [p, suffixes[p]]));
}
const latest = "desktop/latest.json";
const rank = v => {
  assert.equal(typeof v, "string");
  assert.match(v, /^(0|[1-9]\d?)\.(0|[1-9]\d?)\.(0|[1-9]\d?)$/);
  const [major, minor, patch] = v.split(".").map(Number);
  assert(major < 99);
  return major * 10000 + minor * 100 + patch;
};
const name = (v, suffix) => "MyNote-" + v + "-" + suffix;
const digest = data => createHash("sha256").update(data).digest("hex");

export function publicKey(key) {
  const jwk = createPublicKey(key).export({format:"jwk"});
  assert.equal(jwk.crv, "Ed25519");
  return Buffer.from(jwk.x, "base64url").toString("base64");
}

export function prepare(version, notes, read, key) {
  rank(version);
  assert([...notes].length <= 2000);
  const files = {}, packages = new Map();
  for (const [platform, suffix] of Object.entries(packagesFor(version))) {
    const file = name(version, suffix);
    const bytes = read(file);
    assert(bytes.length > 0 && bytes.length <= 256 * 1024 * 1024);
    files[platform] = { size: bytes.length, sha256: digest(bytes) };
    packages.set("desktop/" + version + "/" + file, bytes);
  }
  const payload = JSON.stringify({ version, notes, files });
  const signature = sign(null, Buffer.from(payload), key).toString("base64");
  return { version, packages, envelope: Buffer.from(JSON.stringify({payload, signature})) };
}

function verifyRelease(bytes, key) {
  const {payload, signature} = JSON.parse(bytes);
  assert(verify(null, Buffer.from(payload), createPublicKey(key), Buffer.from(signature, "base64")));
  const {version} = JSON.parse(payload);
  rank(version);
  return version;
}

// The marker is written last per version. Unrelated objects never enter the deletion set.
export function pruneKeys(keys, current) {
  const versions = keys.map(k => /^desktop\/([0-9.]+)\/manifest\.json$/.exec(k)?.[1])
    .filter(v => {
      try {return rank(v) < rank(current)} catch {return false}
    }).sort((a,b) => rank(b)-rank(a));
  return versions.slice(3).flatMap(v => {
    const prefix = "desktop/" + v + "/";
    return [...Object.values(packagesFor(v)).map(s => prefix + name(v,s)), prefix+"manifest.json"];
  });
}

export function publish(store, release, key) {
  const {version, packages, envelope} = release;
  const inventory = store.list();
  const old = inventory.find(item => item.Key === latest);
  let unchanged = false;
  if (old) {
    const previous = store.get(latest);
    const prior = verifyRelease(previous, key);
    unchanged = envelope.equals(previous);
    assert(rank(version) > rank(prior) || (version === prior && unchanged),
      "Refusing to downgrade or replace a published version");
  }
  const marker = "desktop/" + version + "/manifest.json";
  for (const [k, bytes] of [...packages, [marker, envelope]]) {
    if (!inventory.some(item => item.Key === k)) store.put(k, bytes, null);
    assert.equal(digest(store.get(k)), digest(bytes), "Remote content differs for " + k);
  }
  if (old) assert(old.ETag);
  if (!unchanged) store.put(latest, envelope, old?.ETag ?? null);
  assert(envelope.equals(store.get(latest)));
  for (const k of pruneKeys(inventory.map(o => o.Key), version)) store.remove(k);
}

// Single release host, using the project's authenticated cf CLI. Unlike S3,
// cf has no conditional PUT, so re-read the ETag immediately before writing.
function cfStore(work) {
  const cwd = fileURLToPath(new URL("../crates/mynote-cloud/", import.meta.url));
  const cf = (action, ...args) => execFileSync(process.execPath, [
    join(cwd, "node_modules/cf/bin/cf"), "r2", "objects", action,
    "--bucket-name", "mynote-updates", ...args,
  ], {cwd, windowsHide:true, timeout:300000, maxBuffer:8*1024*1024});
  const list = (prefix = "desktop/") =>
    JSON.parse(cf("list", "--prefix", prefix, "--per-page", "1000"))
      .map(o => ({Key:o.key, ETag:o.etag}));
  return {
    list: () => list("desktop/"),
    get(k) {
      if (k.endsWith("/manifest.json")) return cf("get", k);
      return download(k.slice("desktop/".length));
    },
    put(k, data, etag) {
      writeFileSync(work, data);
      const current = list(k).find(o => o.Key === k);
      if (etag) assert.equal(current?.ETag, etag, "Remote version changed");
      else assert(!current, "Object already exists");
      cf("put", k, "--file", work, "--content-type",
        k.endsWith(".json") ? "application/json" : "application/octet-stream");
    },
    remove(k) { cf("delete", k, "--force"); },
  };
}

export function download(path, run = execFileSync) {
  const args = [
    "--disable", "--fail", "--silent", "--show-error",
    "--connect-timeout", "15", "--max-time", "240",
    "https://mynote.demoo.org/v1/updates/" + path,
  ];
  // curl cannot rewind stdout on retry. Start with an empty buffer for each
  // request so a truncated response never prefixes the next complete one.
  for (let attempt = 1; ; attempt++) {
    try {
      return run("curl", args, {windowsHide:true, maxBuffer:257*1024*1024});
    } catch (error) {
      if (attempt >= 4 || !error.status) throw error;
    }
  }
}

export function verifyLive(version, pinned, read = download) {
  rank(version);
  const key = createPublicKey({format:"jwk", key:{
    kty:"OKP", crv:"Ed25519", x:Buffer.from(pinned, "base64").toString("base64url"),
  }});
  const {payload, signature} = JSON.parse(read("latest.json"));
  assert(verify(null, Buffer.from(payload), key, Buffer.from(signature, "base64")), "Bad update signature");
  const info = JSON.parse(payload);
  assert.equal(info.version, version, "Unexpected production version");
  for (const [platform, suffix] of Object.entries(packagesFor(version))) {
    const file = info.files[platform];
    assert(file?.size > 0 && file.size <= 256*1024*1024, "Invalid package size");
    const bytes = read(version + "/" + name(version, suffix));
    assert.equal(bytes.length, file.size, platform + " size mismatch");
    assert.equal(digest(bytes), file.sha256, platform + " checksum mismatch");
  }
}

function r2(account, mode, work) {
  assert.match(account, /^[a-f0-9]{32}$/);
  assert(["production","staging"].includes(mode));
  const bucket = mode === "production" ? "mynote-updates" : "mynote-updates-staging";
  const run = (action,...args) => execFileSync("aws",[
    "s3api",action,"--region","auto","--endpoint-url","https://"+account+".r2.cloudflarestorage.com",
    "--bucket",bucket,"--no-cli-pager","--output","json",...args
  ],{encoding:"utf8",maxBuffer:8*1024*1024});
  return {
    list:()=>JSON.parse(run("list-objects-v2","--prefix","desktop/") || "{}").Contents ?? [],
    get(k) {
      run("get-object","--key",k,work);
      return readFileSync(work);
    },
    put(k,data,etag) {
      writeFileSync(work,data);
      run("put-object","--key",k,"--body",work,...(etag ? ["--if-match",etag] : ["--if-none-match","*"]));
    },
    remove(k){run("delete-object","--key",k)},
  };
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const [mode, version, notesPath, dir="dist"] = process.argv.slice(2);
  const pinned = readFileSync(new URL("../crates/mynote-app/update-public-key.txt", import.meta.url),"utf8").trim();
  if (mode === "verify") {
    verifyLive(version, pinned);
    console.log("Production signature and all packages verified", version);
    process.exit(0);
  }
  assert(["prepare","production","production-cf","staging"].includes(mode), "Invalid mode");
  const source = process.env.MYNOTE_UPDATE_KEY_FILE;
  const key = createPrivateKey(readFileSync(source === "-" ? 0 : source));
  const expected = mode.startsWith("production") ? pinned : process.env.MYNOTE_UPDATE_PUBLIC_KEY?.trim() || pinned;
  assert.equal(publicKey(key), expected, "Wrong release signing key");
  if (mode === "staging") assert.notEqual(expected, pinned, "Use a separate staging key");
  const release = prepare(version, readFileSync(notesPath,"utf8").trim(), f=>readFileSync(join(dir,f)), key);
  if (mode === "prepare") {
    writeFileSync(join(dir,"latest.json"),release.envelope);
  } else {
    const temp = mkdtempSync(join(tmpdir(),"mynote-release-"));
    const work = join(temp,"object");
    try {
      const store = mode === "production-cf" ? cfStore(work) : r2(process.env.CLOUDFLARE_ACCOUNT_ID,mode,work);
      publish(store, release, key);
    } finally {
      try {unlinkSync(work)} catch(e) {if(e.code!=="ENOENT") throw e}
      rmdirSync(temp);
    }
  }
  console.log(mode,version,"verified");
}
