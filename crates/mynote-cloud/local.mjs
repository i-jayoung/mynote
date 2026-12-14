import { Log, LogLevel, Miniflare } from "miniflare";
const mf = new Miniflare({
  log: new Log(LogLevel.DEBUG),compatibilityDate: "2026-04-01", host: "127.0.0.1", port: Number(process.env.PORT || 8806),
  modules: true, scriptPath: ".cloudflare/output/v1/workers/default/bundle/entry.mjs",
  modulesRules: [{type: "ESModule",include:["**/*.js"]},{ type: "CompiledWasm", include: ["**/*.wasm"] }],
  bindings: { BOOTSTRAP: "local-only-fixture-for-integration-tests" },
  durableObjects: {COORDINATOR:{className:"Coordinator",useSQLite:true}},
  r2Buckets:["SYNC","BACKUPS","UPDATES"],
});
console.log(String(await mf.ready));
