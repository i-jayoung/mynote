// Run after node package-worker.mjs staging. All R2 objects are in Miniflare only.
import { test } from "node:test";
import assert from "node:assert/strict";
import { generateKeyPairSync, verify } from "node:crypto";
import { fileURLToPath } from "node:url";
import { Miniflare } from "miniflare";
import { prepare } from "../../scripts/publish-updates.mjs";

test("signed desktop releases and regular health requests share the Worker", async () => {
  const mf = new Miniflare({
    compatibilityDate:"2026-04-01", host:"127.0.0.1", modules:true,
    scriptPath:fileURLToPath(new URL("./.cloudflare/output/v1/workers/default/bundle/entry.mjs", import.meta.url)),
    modulesRules:[{type:"ESModule",include:["**/*.js"]},{type:"CompiledWasm",include:["**/*.wasm"]}],
    durableObjects:{COORDINATOR:{className:"Coordinator", useSQLite:true}},
    r2Buckets:["SYNC","BACKUPS","UPDATES"],
  });
  try {
    const fetch = (path, options) => mf.dispatchFetch("https://localhost/v1/"+path, options);
    const bucket = await mf.getR2Bucket("UPDATES");
    const {privateKey, publicKey} = generateKeyPairSync("ed25519");
    const release = prepare("0.4.4","更新说明",name=>Buffer.from(name),privateKey);
    assert.equal(release.packages.size,8);
    assert.equal((await fetch("health")).status,200);
    assert.equal((await fetch("updates/latest.json")).status,404);
    await bucket.put("desktop/latest.json",release.envelope);
    const response = await fetch("updates/latest.json");
    assert.equal(response.headers.get("cache-control"),"no-store");
    const {payload, signature} = await response.json();
    assert(verify(null,Buffer.from(payload),publicKey,Buffer.from(signature,"base64")));
    for (const [path, data] of release.packages) {
      await bucket.put(path,data);
      const res=await fetch(path.replace("desktop/","updates/"));
      assert.equal(res.status,200);
      assert.deepEqual(Buffer.from(await res.arrayBuffer()),data);
    }
    assert.equal((await fetch("updates/latest.json",{method:"POST"})).status,404);
    assert.equal((await fetch("updates/0.3.10/manifest.json")).status,404);
  } finally {
    await mf.dispose();
  }
});
