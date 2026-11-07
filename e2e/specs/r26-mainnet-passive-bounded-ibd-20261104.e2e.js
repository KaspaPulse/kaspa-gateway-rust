// R26: bounded real Mainnet passive-sync peer/DAA observation, NOT full IBD proof.
// No public listener, miners, wallets, fixed credentials, or production data.
import assert from "node:assert/strict";
import path from "node:path";
import {execFileSync} from "node:child_process";
import {artifactRoot,ensureDir,writeJson} from "../helpers/paths.mjs";
import {parseKeyValueLine} from "../helpers/assertions.mjs";
import {invoke,waitForOwnerStatus,waitForStopped,stopOwnedOfficialNodeOnce} from "../helpers/tauri-app.mjs";
const network="mainnet",rpc=19920,p2p=19921;
const proof={scope:"R26_BOUNDED_REAL_MAINNET_PASSIVE_OUTBOUND_IBD_OBSERVATION_V1",
  started:new Date().toISOString(),network,rpc,p2p,full_sync_proven:false,
  noCpuMining:true,noInbounds:true,durationWindowMs:60000,samples:[]};
async function save(){await ensureDir(artifactRoot);await writeJson(path.join(artifactRoot,"passive-sync-bounded-ibd.json"),proof);}
const sleep=ms=>new Promise(resolve=>setTimeout(resolve,ms));
describe("R26 Mainnet PassiveSync bounded real IBD observations",function(){
 this.timeout(8*60*1000);
 it("observes outbound peers/DAA under local-only bind and gracefully checkpoints",async()=>{
  let started=false,pid=0;
  try{
   proof.startReceipt=String(await invoke("kgw_kgw_apply_node_settings_v1",{
      network,nodeKind:"integrated-as-passive-sync",bridgeKind:"disable",runtimeRole:"node",
      effectiveNodeSettings:{ramScale:0.1,rpcListen:`127.0.0.1:${rpc}`,p2pListen:`127.0.0.1:${p2p}`,
       disableUpnp:true,disableDnsSeeding:false,enableUnsyncedMining:false,unsafeRpc:false,
       utxoIndex:false,inboundLimit:0,outboundTarget:4,resetDb:false}
   },120000)).slice(0,500);
   started=true;
   const start=await waitForOwnerStatus({network,runtimeRole:"node",timeoutMs:140000});
   pid=Number(start.pid);
   const initial=parseKeyValueLine(start.status);
   assert.equal(initial.node_kind,"integrated-as-passive-sync");
   assert.equal(initial.rpc_network,"mainnet");
   assert.equal(initial.rpc_ready,"true");
   assert.equal(initial.cpu_enabled,"false");
   assert.equal(initial.rpc,`127.0.0.1:${rpc}`);
   proof.pid=pid;
   for(let i=0;i<13;i++){
     const status=String(await invoke("kgw_runtime_owner_status_v1",{network,runtimeRole:"node"},15000));
     const fields=parseKeyValueLine(status);
     assert.equal(fields.cpu_enabled,"false");
     assert.equal(fields.rpc_network,"mainnet");
     // Real OS handles; Windows CIM State may be null even for valid listeners.
     const ps=`Get-NetTCPConnection -ErrorAction SilentlyContinue | Where-Object { $_.OwningProcess -eq ${pid} -and $_.RemotePort -ne 0 -and $_.RemoteAddress -notin @("127.0.0.1","::1","0.0.0.0") } | Select-Object RemoteAddress,RemotePort,LocalAddress,LocalPort,OwningProcess | ConvertTo-Json -Compress`;
     const raw=execFileSync("powershell.exe",["-NoProfile","-NonInteractive","-Command",ps],{encoding:"utf8",timeout:20000}).trim();
     const peerConnections=raw?(Array.isArray(JSON.parse(raw))?JSON.parse(raw):[JSON.parse(raw)]):[];
     const socketPs=`Get-NetTCPConnection -ErrorAction SilentlyContinue | Where-Object { $_.OwningProcess -eq ${pid} -and $_.RemotePort -eq 0 -and ($_.LocalPort -eq ${rpc} -or $_.LocalPort -eq ${p2p}) } | Select-Object LocalAddress,LocalPort,OwningProcess | ConvertTo-Json -Compress`;
     const sr=execFileSync("powershell.exe",["-NoProfile","-NonInteractive","-Command",socketPs],{encoding:"utf8",timeout:20000}).trim();
     const osListen=sr?(Array.isArray(JSON.parse(sr))?JSON.parse(sr):[JSON.parse(sr)]):[];
     assert.ok(osListen.some(x=>Number(x.LocalPort)===rpc&&Number(x.OwningProcess)===pid));
     assert.ok(osListen.every(x=>["127.0.0.1","::1"].includes(String(x.LocalAddress))),"unexpected public inbound listener");
     const sample={tSeconds:i*5,daa:Number(fields.virtual_daa_score||0),synced:fields.synced,
       outboundSocketCount:peerConnections.length,rawObservationState:fields.observation_state,
       loopbackRpcSocket:true,noPublicListener:true};
     proof.samples.push(sample);
     if(i<12)await sleep(5000);
   }
   proof.daaDelta=Math.max(...proof.samples.map(x=>x.daa))-proof.samples[0].daa;
   proof.maxOutboundSockets=Math.max(...proof.samples.map(x=>x.outboundSocketCount));
   proof.syncProgressObserved=proof.daaDelta>0;
   proof.outboundConnectionsObserved=proof.maxOutboundSockets>0;
   proof.lastSynced=proof.samples.at(-1).synced;
   const stopped=String(await stopOwnedOfficialNodeOnce(network,{expectedPid:pid,timeoutMs:240000}));
   proof.stopReceipt=stopped;
   assert.match(stopped,/graceful=true/);assert.match(stopped,/forced=false/);
   assert.match(stopped,/core_shutdown=true/);assert.match(stopped,/core_join=true/);
   await waitForStopped({network,runtimeRole:"node",timeoutMs:30000});
   started=false;
   proof.status="PASS_BOUNDED_IBD_OBSERVATION_AND_GRACEFUL_STOP_NOT_FULL_SYNC";
  }catch(e){proof.error=String(e?.stack||e);throw e;}
  finally{
   if(started){
     try{
       proof.postfailStop=String(pid?
        await stopOwnedOfficialNodeOnce(network,{expectedPid:pid,timeoutMs:240000}):
        await invoke("kgw_kgw_disable_network_v1",{network,runtimeRole:"node"},240000));
       await waitForStopped({network,runtimeRole:"node",timeoutMs:30000});
     }catch(e){proof.postfailStopError=String(e);}
   }
   proof.finished=new Date().toISOString();
   await save();
   console.log("R26_BOUNDED_PASSIVE_MAINNET_IBD="+JSON.stringify(proof));
  }
  assert.equal(proof.status,"PASS_BOUNDED_IBD_OBSERVATION_AND_GRACEFUL_STOP_NOT_FULL_SYNC");
  assert.ok(!proof.postfailStopError);
 });
});
