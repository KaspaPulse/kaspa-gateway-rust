import assert from "node:assert/strict";
import fs from "node:fs/promises";
import path from "node:path";
import { artifactRoot, ensureDir, writeJson } from "../helpers/paths.mjs";
import { invoke, openNodeSettings, setControlCheckedByTestId, setControlValueByTestId, clickTestId, stopRuntime, shutdownAllRuntimeWorkers } from "../helpers/tauri-app.mjs";
import { parseKeyValueLine } from "../helpers/assertions.mjs";
const network="testnet13";
const result={ network, mode:"explicit-owner-opt-in-isolated", startedAt:new Date().toISOString(), guards:{cpu:false, isolated:true, rpc:"127.0.0.1:16710", p2p:"127.0.0.1:16711"}, attempts:[] };
async function status() {
 try {const s=String(await invoke("kgw_runtime_owner_status_v1",{network,runtimeRole:"node"},12000));return {raw:s, fields:parseKeyValueLine(s)};}
 catch(e){return {error:String(e?.message||e)};}
}
async function attemptNode(){
 const step={kind:"node",begin:new Date().toISOString()};
 result.attempts.push(step);
 await openNodeSettings(network);
 step.defaultOptIn=await browser.execute(()=>Boolean(document.querySelector('[data-testid="kgw-node-policy-enabled-testnet13"]')?.checked));
 assert.equal(step.defaultOptIn,false,"TN13 should be opt-out by default");
 // Explicit owner consent was given in this conversation. Use the public
 // Rust/WASM policy setter in the disposable test profile, not a mocked Tauri
 // backend or a global app configuration change. Restore default-deny below.
 step.consent=await browser.executeAsync((done)=>{
   import("./generated/kgw_frontend_wasm/kgw_frontend_wasm.js")
     .then(m=>{
       m.nodeSetNetworkEnabled("testnet13",true);
       const checkbox=document.querySelector('[data-testid="kgw-node-policy-enabled-testnet13"]');
       if(checkbox)checkbox.checked=true;
       done({enabled:m.nodeNetworkEnabled("testnet13"),checked:Boolean(checkbox?.checked)});
     }).catch(e=>done({error:String(e)}));
 });
 step.optIn=step.consent.enabled===true;
 assert.equal(step.optIn,true,"Rust/WASM TN13 policy setter did not persist explicit isolated opt-in");
 await setControlValueByTestId("kgw-node-field-testnet13-rpcListenHost","127.0.0.1");
 await setControlValueByTestId("kgw-node-field-testnet13-rpcListenPort","16710");
 await setControlCheckedByTestId("kgw-node-field-testnet13-listenEnabled",true);
 await browser.waitUntil(async()=>await browser.execute(()=>{let a=document.querySelector('[data-testid="kgw-node-field-testnet13-listenHost"]');return !!a&&!a.disabled&&!a.readOnly;}),{timeout:15000,interval:200});
 await setControlValueByTestId("kgw-node-field-testnet13-listenHost","127.0.0.1");
 await setControlValueByTestId("kgw-node-field-testnet13-listenPort","16711");
 const before=await browser.execute(()=>{let ids=["ramScale","enableUnsyncedMining","cpuMining","utxoIndex"];let items=[...document.querySelectorAll('[data-testid^="kgw-node-field-testnet13-"]')];return items.filter(x=>ids.some(y=>x.dataset.testid?.toLowerCase().includes(y.toLowerCase()))).map(x=>({id:x.dataset.testid,value:x.value,checked:x.checked}));});
 step.safeFields=before;
 let ram=before.find(x=>x.id.toLowerCase().includes("ramscale"));
 if(ram) await setControlValueByTestId(ram.id,"0.1");
 for (let x of before.filter(x=>/enableunsyncedmining|cpumining/i.test(x.id))) if (x.checked) await setControlCheckedByTestId(x.id,false);
 step.preStart=await browser.execute(()=>({enabled:document.querySelector('[data-testid="kgw-node-policy-enabled-testnet13"]')?.checked,rpc:document.querySelector('[data-testid="kgw-node-field-testnet13-rpcListenPort"]')?.value,p2p:document.querySelector('[data-testid="kgw-node-field-testnet13-listenPort"]')?.value,startDisabled:document.querySelector('[data-testid="kgw-node-start-testnet13"]')?.disabled}));
 step.payload=await browser.executeAsync((done)=>{
   import("./generated/kgw_frontend_wasm/kgw_frontend_wasm.js")
     .then(m=>done(m.nodeRuntimeArgs("testnet13","kgw_kgw_apply_node_settings_v1")))
     .catch(e=>done({error:String(e)}));
 });
 assert.equal(step.payload.experimentalNetworkOptIn,true,"native payload missing owner-approved experimental opt-in");
 assert.equal(step.payload.network,"testnet13");
 step.startReturn=await invoke("kgw_kgw_apply_node_settings_v1",step.payload,30000);
 const start=Date.now();
 while(Date.now()-start<55000){
    step.owner=await status();
    if(step.owner?.fields?.running==="true" && step.owner?.fields?.rpc_ready==="true")break;
    if(step.owner?.fields?.runtime_error && step.owner.fields.runtime_error!=="none")break;
    await new Promise(r=>setTimeout(r,1200));
 }
 step.end=new Date().toISOString();
 step.launched=step.owner?.fields?.running==="true";
 step.rpcReady=step.owner?.fields?.rpc_ready==="true";
 step.synced=step.owner?.fields?.synced;
 step.virtualDaaScore=step.owner?.fields?.virtual_daa_score;
 step.readiness=step.owner?.fields?.semantic_readiness;
 step.startedElapsedMs=Date.now()-start;
 return step;
}
describe("TN13 explicit owner authorized isolated startup probe",function(){
 this.timeout(150000);
 it("starts an isolated TN13 node or returns exact native failure",async()=>{
   await ensureDir(artifactRoot);
   try{
     result.initialStatus=await status();
     const r=await attemptNode();
     assert.equal(r.launched,true, "experimental Testnet13 runtime did not start; inspect evidence");
     assert.equal(r.rpcReady,true, "experimental Testnet13 RPC was not ready; inspect evidence");
   }catch(e){result.error=String(e?.stack||e); throw e;}
   finally{
     result.statusBeforeStop=await status();
     try{await stopRuntime(network,"node");}catch(e){result.stopError=String(e);}
     try{result.stopAll=await shutdownAllRuntimeWorkers();}catch(e){result.shutdownAllError=String(e);}
     try{
       result.policyRestored=await browser.executeAsync(done=>{
         import("./generated/kgw_frontend_wasm/kgw_frontend_wasm.js")
           .then(m=>{m.nodeSetNetworkEnabled("testnet13",false);done(!m.nodeNetworkEnabled("testnet13"));})
           .catch(e=>done({error:String(e)}));
       });
     }catch(e){result.policyRestoreError=String(e);}
     result.statusAfterStop=await status();
     result.finishedAt=new Date().toISOString();
     await writeJson(path.join(artifactRoot,"testnet13-live-probe-result.json"),result);
   }
 });
});