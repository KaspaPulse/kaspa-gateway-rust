// E2E: two independent owned Mainnet Daemon startups with verified PID and graceful stops.
// No mining, no ASIC, no production endpoints or non-loopback listeners.
import assert from "node:assert/strict";
import path from "node:path";
import {artifactRoot,ensureDir,writeJson} from "../helpers/paths.mjs";
import {parseKeyValueLine} from "../helpers/assertions.mjs";
import {waitForPort} from "../helpers/windows.mjs";
import {invoke,waitForOwnerStatus,waitForStopped,stopOwnedOfficialNodeOnce} from "../helpers/tauri-app.mjs";

const network="mainnet",rpc=19710,p2p=19711;
const proof={kind:"R26_DAEMON_DISTINCT_PID_RESTART_V2",network,rpc,p2p,noCpuMining:true,cycles:[],started:new Date().toISOString()};
async function save(){await ensureDir(artifactRoot);await writeJson(path.join(artifactRoot,"daemon-distinct-restart.json"),proof);}
describe("R26 official Mainnet Daemon isolated child lifecycle",function(){
 this.timeout(9*60*1000);
 it("verifies two separate PIDs with RPC, loopback P2P and graceful official shutdown",async()=>{
  let activePid=0,activeStarted=false;
  try {
   for(let i=0;i<2;i++){
    let started=false;
    try {
     const receipt=String(await invoke("kgw_kgw_apply_node_settings_v1",{
      network,nodeKind:"integrated-as-daemon",bridgeKind:"disable",runtimeRole:"node",
      effectiveNodeSettings:{ramScale:0.1,rpcListen:`127.0.0.1:${rpc}`,p2pListen:`127.0.0.1:${p2p}`,
       disableUpnp:true,unsafeRpc:false,enableUnsyncedMining:false,inboundLimit:2,utxoIndex:false}
     },120000));
     started=true; activeStarted=true;
     const current=await waitForOwnerStatus({network,runtimeRole:"node",timeoutMs:130000});
     activePid=Number(current.pid);
     const fields=parseKeyValueLine(current.status);
     assert.equal(fields.node_kind,"integrated-as-daemon",JSON.stringify(fields));
     assert.equal(fields.rpc_network,"mainnet");
     assert.equal(fields.rpc_ready,"true");
     assert.equal(fields.cpu_enabled,"false");
     assert.equal(fields.rpc,`127.0.0.1:${rpc}`);
     assert.equal(fields.p2p,`127.0.0.1:${p2p}`);
     await waitForPort("127.0.0.1",rpc,10000);
     await waitForPort("127.0.0.1",p2p,10000);
     const stop=String(await stopOwnedOfficialNodeOnce(network,{expectedPid:activePid,timeoutMs:240000}));
     assert.match(stop,/graceful=true/);assert.match(stop,/forced=false/);
     assert.match(stop,/core_shutdown=true/);assert.match(stop,/core_join=true/);
     await waitForStopped({network,runtimeRole:"node",timeoutMs:30000});
     proof.cycles.push({pid:activePid,startReceipt:receipt.slice(0,600),fields,stopReceipt:stop});
     activePid=0;activeStarted=false;
    }catch(e){proof.error=String(e?.stack||e);throw e;}
   }
   assert.notEqual(proof.cycles[0].pid,proof.cycles[1].pid,"restart must create a new process");
   proof.status="PASS_TWO_REAL_DAEMON_PIDS_AND_GRACEFUL_STOPS";
  }finally{
   if(activeStarted){
    try {const stop=activePid
      ?await stopOwnedOfficialNodeOnce(network,{expectedPid:activePid,timeoutMs:240000})
      :await invoke("kgw_kgw_disable_network_v1",{network,runtimeRole:"node"},240000);
      proof.emergencyStop=String(stop);await waitForStopped({network,runtimeRole:"node",timeoutMs:30000});
    }catch(e){proof.emergencyStopError=String(e);}
   }
   proof.finished=new Date().toISOString();await save();
   console.log("R26_DAEMON_REAL_TWO_LIFECYCLE="+JSON.stringify(proof));
  }
  assert.equal(proof.status,"PASS_TWO_REAL_DAEMON_PIDS_AND_GRACEFUL_STOPS");
  assert.ok(!proof.emergencyStopError);
 });
});
