// Isolated Windows Mainnet PassiveSync positive E2E.
// Source and child both enforce outbound-only; this test attests actual local listeners.
import assert from "node:assert/strict";
import path from "node:path";
import {execFileSync} from "node:child_process";
import {artifactRoot,ensureDir,writeJson} from "../helpers/paths.mjs";
import {parseKeyValueLine} from "../helpers/assertions.mjs";
import {waitForPort} from "../helpers/windows.mjs";
import {invoke,waitForOwnerStatus,waitForStopped,stopOwnedOfficialNodeOnce} from "../helpers/tauri-app.mjs";
const network="mainnet",rpc=19720,p2p=19721;
const evidence={kind:"R26_PASSIVE_SYNC_REAL_CIM_OS_SOCKET_V4",started:new Date().toISOString(),network,rpc,p2p,noCpuMining:true};
async function save(){await ensureDir(artifactRoot);await writeJson(path.join(artifactRoot,"passive-outbound-only-attestation.json"),evidence);}
describe("Mainnet PassiveSync isolated official worker",function(){
 this.timeout(7*60*1000);
 it("starts an outbound-only worker and gracefully releases local RPC/P2P",async()=>{
  let started=false,pid=0;
  try{
   evidence.request=String(await invoke("kgw_kgw_apply_node_settings_v1",{
    network,nodeKind:"integrated-as-passive-sync",bridgeKind:"disable",runtimeRole:"node",
    effectiveNodeSettings:{ramScale:0.1,rpcListen:`127.0.0.1:${rpc}`,
     p2pListen:`127.0.0.1:${p2p}`,inboundLimit:0,outboundTarget:1,
     disableDnsSeeding:false,disableUpnp:true,enableUnsyncedMining:false,
     externalIp:null,unsafeRpc:false,resetDb:false,utxoIndex:false}
   },120000)).slice(0,600);
   started=true;
   const current=await waitForOwnerStatus({network,runtimeRole:"node",timeoutMs:130000});
   pid=Number(current.pid);
   const fields=parseKeyValueLine(current.status);
   evidence.node={pid,fields};
   assert.equal(fields.node_kind,"integrated-as-passive-sync");
   assert.equal(fields.rpc_network,"mainnet");
   assert.equal(fields.rpc_ready,"true");
   assert.equal(fields.cpu_enabled,"false");
   assert.equal(fields.rpc,`127.0.0.1:${rpc}`);
   assert.equal(fields.p2p,`127.0.0.1:${p2p}`);
   await waitForPort("127.0.0.1",rpc,15000);
   // Inbound limit zero may create no P2P listening socket.
   // Require actual Windows OS socket table and exclude nonlocal/wildcard binds.
   // Windows CIM OS table; retry observation rather than relying on netstat output.
   evidence.osSockets=[];
   for(let n=0;n<18;n++){
     const ps=`Get-NetTCPConnection -ErrorAction SilentlyContinue | Where-Object { $_.OwningProcess -eq ${pid} -and ($_.LocalPort -eq ${rpc} -or $_.LocalPort -eq ${p2p}) -and $_.RemotePort -eq 0 } | Select-Object LocalAddress,LocalPort,OwningProcess,RemotePort | ConvertTo-Json -Compress`;
     const raw=execFileSync("powershell.exe",["-NoProfile","-NonInteractive","-Command",ps],{encoding:"utf8",timeout:18000}).trim();
     if(raw){ const data=JSON.parse(raw);evidence.osSockets=Array.isArray(data)?data:[data]; }
     if(evidence.osSockets.some(x=>Number(x.LocalPort)===rpc && Number(x.OwningProcess)===pid))break;
     await new Promise(resolve=>setTimeout(resolve,300));
   }
   assert.ok(evidence.osSockets.some(x=>Number(x.LocalPort)===rpc && String(x.LocalAddress)==="127.0.0.1" && Number(x.OwningProcess)===pid),
    "RPC must listen on owned loopback");
   assert.ok(evidence.osSockets.every(x=>["127.0.0.1","::1"].includes(String(x.LocalAddress))),
    "PassiveSync must have no wildcard/nonlocal scoped inbound sockets");
   evidence.socket_verified=true;
   evidence.stop=String(await stopOwnedOfficialNodeOnce(network,{expectedPid:pid,timeoutMs:240000}));
   assert.match(evidence.stop,/graceful=true/);assert.match(evidence.stop,/forced=false/);
   assert.match(evidence.stop,/core_shutdown=true/);assert.match(evidence.stop,/core_join=true/);
   await waitForStopped({network,runtimeRole:"node",timeoutMs:30000});
   started=false;evidence.status="PASS_PASSIVE_SYNC_OWNED_STOP_AND_LOOPBACK_CONFIG";
  }catch(e){evidence.error=String(e?.stack||e);throw e;}
  finally{
   if(started){
    try{
     evidence.postfailStop=String(pid?
      await stopOwnedOfficialNodeOnce(network,{expectedPid:pid,timeoutMs:240000})
      :await invoke("kgw_kgw_disable_network_v1",{network,runtimeRole:"node"},240000));
     await waitForStopped({network,runtimeRole:"node",timeoutMs:30000});
    }catch(e){evidence.postfailStopError=String(e);}
   }
   evidence.finished=new Date().toISOString();await save();
   console.log("R26_PASSIVE_SYNC_REAL_RESULT="+JSON.stringify(evidence));
  }
  assert.equal(evidence.status,"PASS_PASSIVE_SYNC_OWNED_STOP_AND_LOOPBACK_CONFIG");
  assert.ok(!evidence.postfailStopError);
 });
});
