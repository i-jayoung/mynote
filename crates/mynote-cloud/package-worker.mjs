// Build Output Specification v1. Keep the compiled Wasm module private.
import { mkdir, writeFile, copyFile, rename, access } from "node:fs/promises";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
process.chdir(fileURLToPath(new URL(".", import.meta.url)));
const mode = process.argv[2] ?? "staging";
if (!["staging", "production"].includes(mode)) throw Error("Expected staging or production");
execFileSync("worker-build", ["--release", "--no-opt"], {stdio:"inherit"});
const enableUpdates = (process.env.MYNOTE_ENABLE_UPDATES ?? (mode==="production" ? "1" : "0"))==="1";
const suffix = mode === "production" ? "" : "-staging";
const name = "mynote-sync" + suffix;
const root = ".cloudflare/output/v1";
const dir = root + "/workers/default";
await mkdir(dir+"/bundle",{recursive:true});
try { await access(dir+"/assets"); await rename(dir+"/assets", ".cloudflare/unused-assets-"+Date.now()); }
catch(e){ if(e.code!=="ENOENT")throw e; }
for(const item of ["index.js","index_bg.wasm"]) await copyFile("build/"+item,dir+"/bundle/"+item);
// Worker-rs 0.9 also runs on runtimes predating the optional span API.
await copyFile("entry.mjs",dir+"/bundle/entry.mjs");
await writeFile(root+"/config.json",JSON.stringify({buildContext:{isPreview:false,mode}}));
await writeFile(dir+"/worker.config.json",JSON.stringify({
 name,compatibilityDate:"2026-07-30",
 env:{...(enableUpdates ? {UPDATES:{type:"r2",name:"mynote-updates"+suffix}} : {}),
 BOOTSTRAP:{type:"secret"},SYNC:{type:"r2",name},BACKUPS:{type:"r2",name:"mynote-backups"+suffix},
 COORDINATOR:{type:"durable-object",worker:name,exportName:"Coordinator"}},
 exports:{default:{type:"worker"},Coordinator:{type:"durable-object",storage:"sqlite"}},
 manifest:{type:"complete",mainModule:"entry.mjs",modules:{"entry.mjs":{type:"esm"},"index.js":{type:"esm"},"index_bg.wasm":{type:"wasm"}}}
}));
