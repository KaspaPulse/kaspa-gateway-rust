// Positive Mainnet in-process bridge, explicit loopback Stratum AND Prometheus.
// No miners, no WAN, no project production data.
import assert from "node:assert/strict";
import path from "node:path";
import {artifactRoot,ensureDir,writeJson} from "../helpers/paths.mjs";
import {parseKeyValueLine} from "../helpers/assertions.mjs";
import {waitForPort} from "../helpers/windows.mjs";
import {invoke,waitForOwnerStatus,waitForStopped} from "../helpers/tauri-app.mjs";
const network="mainnet",rpc=19730,p2p=19731,stratum=19766,prom=2213;
const evidence={kind:"R26_MAINNET_INPROCESS_BRIDGE_STRATUM_PROMETHEUS_LOOPBACK",network,rpc,p2p,stratum,prom,noCpuMining:true,started:new Date().toISOString()};
async function save(){await ensureDir(artifactRoot);await writeJson(path.join(artifactRoot,"inprocess-bridge-listeners.json"),evidence);}
describe("R26 official Mainnet in-process Bridge real safe listeners",function(){
 this.timeout(10*60*1000);
 it("attests exact child mode, RPC, Stratum, Prometheus, graceful stop",async()=>{
  let started=false;
  try{
   evidence.startReceipt=String(await invoke("kgw_kgw_apply_node_settings_v1",{
    network,nodeKind:"integrated-inproc",bridgeKind:"official-inprocess-node",runtimeRole:"bridge",
    effectiveNodeSettings:{ramScale:0.1,rpcListen:`127.0.0.1:${rpc}`,p2pListen:`127.0.0.1:${p2p}`,
      disableUpnp:true,enableUnsyncedMining:false,unsafeRpc:false,utxoIndex:false,inboundLimit:0},
    effectiveBridgeSettings:{version:1,global:{kaspaRpcEndpoint:`127.0.0.1:${rpc}`,
      healthCheckListen:null,webDashboardListen:null,logToFile:false},
      instances:[{instanceId:"bridge-1",stratumListen:`127.0.0.1:${stratum}`,
        prometheusListen:`127.0.0.1:${prom}`,minShareDiff:8192,logToFile:false}]}
   },150000)).slice(0,1000);
   started=true;
   const owner=await waitForOwnerStatus({network,runtimeRole:"bridge",timeoutMs:160000});
   const fields=parseKeyValueLine(owner.status);
   evidence.bridge={pid:Number(owner.pid),fields};
   assert.equal(fields.bridge_kind,"official-inprocess-node");
   assert.equal(fields.node_kind,"integrated-inproc");
   assert.match(fields.node_mode||"",/inprocess/i);
   assert.equal(fields.rpc_network,"mainnet");
   assert.equal(fields.rpc_ready,"true");
   assert.equal(fields.cpu_enabled,"false");
   await waitForPort("127.0.0.1",rpc,15000);
   await waitForPort("127.0.0.1",p2p,15000);
   await waitForPort("127.0.0.1",stratum,15000);
   await waitForPort("127.0.0.1",prom,15000);
   evidence.stopReceipt=String(await invoke("kgw_kgw_disable_network_v1",{network,runtimeRole:"bridge"},360000));
   assert.match(evidence.stopReceipt,/graceful=true/);
   assert.match(evidence.stopReceipt,/forced=false/);
   await waitForStopped({network,runtimeRole:"bridge",timeoutMs:45000});
   started=false;
   evidence.status="PASS_REAL_INPROC_STRATUM_AND_PROM_WITH_GRACEFUL_STOP";
  }catch(e){evidence.error=String(e?.stack||e);throw e;}
  finally{
   if(started){
    try{
     evidence.postfailStop=String(await invoke("kgw_kgw_disable_network_v1",{network,runtimeRole:"bridge"},360000));
     await waitForStopped({network,runtimeRole:"bridge",timeoutMs:45000});
    }catch(e){evidence.postfailStopError=String(e);}
   }
   evidence.finished=new Date().toISOString();await save();
   console.log("R26_INPROCESS_BRIDGE_E2E_RESULT="+JSON.stringify(evidence));
  }
  assert.equal(evidence.status,"PASS_REAL_INPROC_STRATUM_AND_PROM_WITH_GRACEFUL_STOP");
  assert.ok(!evidence.postfailStopError);
 });
});
