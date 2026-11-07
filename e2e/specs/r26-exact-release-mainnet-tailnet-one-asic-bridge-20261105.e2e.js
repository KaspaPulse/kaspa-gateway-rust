// Live Mainnet official RPC local-only external Bridge readiness/rollback E2E.
// Runs Tauri test candidate in a distinct app data root; no ASICs, no mining, no node restart.
import assert from "node:assert/strict";
import path from "node:path";
import {artifactRoot,ensureDir,writeJson} from "../helpers/paths.mjs";
import {parseKeyValueLine} from "../helpers/assertions.mjs";
import {waitForPort} from "../helpers/windows.mjs";
import {invoke,waitForOwnerStatus,waitForStopped} from "../helpers/tauri-app.mjs";

const network="mainnet",stratum=5555,metrics=22114,realRpc=16110;
const proof={network,realRpc,stratum,metrics,scope:"EXACT_RELEASE_SHA_6807_live_mainnet_loopback_Tailnet_readiness_NO_MINERS",
  noMining:true,noAsic:true,appIsolated:true,started:new Date().toISOString()};
async function save(){await ensureDir(artifactRoot);await writeJson(path.join(artifactRoot,"live-mainnet-bridge-e2e-proof.json"),proof);}
describe("R26 actual running Mainnet RPC / local-only external Stratum Canary",function(){
 this.timeout(7*60*1000);
 it("attaches Mainnet RPC, serves loopback only and gracefully releases listeners",async()=>{
  let requested=false;
  try{
   requested=true;
   proof.startReceipt=String(await invoke("kgw_kgw_apply_node_settings_v1",{
    network,nodeKind:"disable",bridgeKind:"official-external-node",runtimeRole:"bridge",
    effectiveBridgeSettings:{version:1,global:{kaspaRpcEndpoint:`127.0.0.1:${realRpc}`,
       healthCheckListen:null,webDashboardListen:null,logToFile:false},
      instances:[{instanceId:"bridge-1",stratumListen:`127.0.0.1:${stratum}`,
        prometheusListen:`127.0.0.1:${metrics}`,minShareDiff:8192,logToFile:false}]}
   },180000)).slice(0,1000);
   const owner=await waitForOwnerStatus({network,runtimeRole:"bridge",timeoutMs:180000});
   const fields=parseKeyValueLine(owner.status);
   proof.bridge={pid:Number(owner.pid),fields};
   assert.equal(String(fields.rpc_network),"mainnet");
   assert.equal(String(fields.rpc_ready),"true");
   assert.match(String(fields.node_mode),/external/i);
   assert.equal(String(fields.cpu_enabled),"false");
   await waitForPort("127.0.0.1",stratum,15000);
   await waitForPort("127.0.0.1",metrics,15000);
   proof.listenerVerified=true;
   // Bounded period to test remote Tailnet Stratum handshake. No ASIC moved.
   console.log("R26_ONE_ASIC_TAILNET_STRATUM_READY=127.0.0.1:5555");
   await new Promise(resolve=>setTimeout(resolve,60000));
   proof.stopReceipt=String(await invoke("kgw_kgw_disable_network_v1",{network,runtimeRole:"bridge"},360000));
   assert.match(proof.stopReceipt,/graceful=true/);
   assert.match(proof.stopReceipt,/forced=false/);
   await waitForStopped({network,runtimeRole:"bridge",timeoutMs:45000});
   requested=false;
   proof.status="PASS_REAL_MAINNET_RPC_LOCAL_EXTERNAL_BRIDGE_AND_GRACEFUL_STOP";
  }catch(e){proof.error=String(e?.stack||e);throw e;}
  finally{
   if(requested){
    try{
     proof.postfailStop=String(await invoke("kgw_kgw_disable_network_v1",{network,runtimeRole:"bridge"},360000));
     await waitForStopped({network,runtimeRole:"bridge",timeoutMs:45000});
    }catch(e){proof.postfailStopError=String(e);}
   }
   proof.finished=new Date().toISOString();await save();
   console.log("R26_REAL_MAINNET_EXTERNAL_BRIDGE_CANARY="+JSON.stringify(proof));
  }
  assert.equal(proof.status,"PASS_REAL_MAINNET_RPC_LOCAL_EXTERNAL_BRIDGE_AND_GRACEFUL_STOP");
  assert.equal(proof.postfailStopError,undefined);
 });
});
