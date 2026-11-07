// R26 Mainnet read-only persistent Remote gRPC: genuine server outage and recovery.
// A single isolated same-exe official node supplies RPC for this test only.
// No network exposure, mining, ASICs, external production or scheduled jobs.
import assert from "node:assert/strict";
import path from "node:path";
import {artifactRoot,ensureDir,writeJson} from "../helpers/paths.mjs";
import {parseKeyValueLine} from "../helpers/assertions.mjs";
import {invoke,waitForOwnerStatus,waitForStopped,stopOwnedOfficialNodeOnce} from "../helpers/tauri-app.mjs";
const network="mainnet",rpc=19810,p2p=19811,closed=19899;
const receipt={scope:"ISOLATED_MAINNET_PERSISTENT_REMOTE_RECONNECT_V1",network,rpc,p2p,closed,
  started:new Date().toISOString(),cycles:[],noMining:true,noPublicPort:true};
async function save(){await ensureDir(artifactRoot);await writeJson(path.join(artifactRoot,"persistent-remote-recovery.json"),receipt);}
async function pollSession(predicate,label,timeout=35000){
 let last;
 await browser.waitUntil(async()=>{
  last=await invoke("kgw_remote_session_status_v1",{},12000);
  return last && predicate(last);
 },{timeout,interval:500,timeoutMsg:`${label}, last=${JSON.stringify(last)}`});
 return last;
}
describe("R26 Mainnet genuine persistent read-only Remote session",function(){
 this.timeout(11*60*1000);
 it("validates network, repeated heartbeat, outage-detach, same-network reconnect, exact stops",async()=>{
  let nodePid=0,nodeStarted=false,remoteStarted=false;
  const startNode=async()=>{
   const result=String(await invoke("kgw_kgw_apply_node_settings_v1",{
     network,nodeKind:"integrated-inproc",bridgeKind:"disable",runtimeRole:"node",
     effectiveNodeSettings:{ramScale:0.1,rpcListen:`127.0.0.1:${rpc}`,p2pListen:`127.0.0.1:${p2p}`,
       disableUpnp:true,enableUnsyncedMining:false,unsafeRpc:false,utxoIndex:false,inboundLimit:0}
   },120000));
   nodeStarted=true;
   const status=await waitForOwnerStatus({network,runtimeRole:"node",timeoutMs:120000});
   const fields=parseKeyValueLine(status.status);
   assert.equal(fields.rpc_ready,"true");
   assert.equal(fields.rpc_network,"mainnet");
   assert.equal(fields.cpu_enabled,"false");
   assert.equal(fields.rpc,`127.0.0.1:${rpc}`);
   nodePid=Number(status.pid);
   assert.ok(nodePid>0);
   receipt.cycles.push({event:"node_started",pid:nodePid,receipt:result.slice(0,320)});
  };
  const stopNode=async()=>{
   if(!nodeStarted)return;
   const result=String(await stopOwnedOfficialNodeOnce(network,{expectedPid:nodePid,timeoutMs:240000}));
   assert.match(result,/graceful=true/);assert.match(result,/forced=false/);
   assert.match(result,/core_shutdown=true/);assert.match(result,/core_join=true/);
   await waitForStopped({network,runtimeRole:"node",timeoutMs:30000});
   nodeStarted=false;receipt.cycles.push({event:"node_gracefully_stopped",pid:nodePid});
   nodePid=0;
  };
  try{
   assert.equal(await invoke("kgw_remote_session_status_v1",{}),null);
   await startNode();
   const start=await invoke("kgw_remote_session_start_v1",{network,endpoint:`127.0.0.1:${rpc}`},10000);
   remoteStarted=true;receipt.remoteStart=start;
   assert.equal(start.local_core_started,false);
   assert.equal(start.mining_enabled,false);
   assert.equal(start.persistent_connection,true);
   assert.ok(!start.attached||(start.network_verified&&start.successful_heartbeats>=1),"attachment needs actual network-identity proof");
   const connected=await pollSession(x=>x.attached&&x.network_verified&&x.successful_heartbeats>=2,"genuine repeated official gRPC heartbeat");
   receipt.initial=connected;assert.equal(connected.state,"attached");
   assert.equal(connected.server_version,"2.1.0");
   const positive=await invoke("kgw_remote_probe_envelope_v2",{network,endpoint:`127.0.0.1:${rpc}`},16000);
   assert.equal(positive.ok,true);
   assert.equal(positive.result?.observed_network_id,"mainnet");
   receipt.positiveEnvelope=positive;
   let duplicateDenied=false;
   try{await invoke("kgw_remote_session_start_v1",{network,endpoint:`127.0.0.1:${rpc}`},10000);}
   catch(error){duplicateDenied=/already owned|explicit Stop/i.test(String(error));}
   assert.equal(duplicateDenied,true,"second remote owner must not be created");
   await stopNode();
   const detached=await pollSession(x=>!x.attached&&!x.network_verified&&x.connection_failures>0,"actual remote detached on stopped server",40000);
   receipt.detached=detached;
   await new Promise(resolve=>setTimeout(resolve,2000));
   await startNode();
   const recovered=await pollSession(x=>x.attached&&x.network_verified&&x.reconnections>=1&&x.generation>=2,"automatic same-network reconnect",55000);
   receipt.recovered=recovered;
   assert.equal(recovered.endpoint,`127.0.0.1:${rpc}`);
   const bad=await invoke("kgw_remote_probe_envelope_v2",{network:"testnet10",endpoint:`127.0.0.1:${rpc}`},16000);
   assert.equal(bad.ok,false);
   receipt.wrongNetwork=bad;
   // Native timeout must remain short, and the GUI must return a resolved IPC envelope.
   const t=performance.now();
   const negative=await invoke("kgw_remote_probe_envelope_v2",{network,endpoint:`127.0.0.1:${closed}`},16000);
   receipt.closedPort={...negative,wdioElapsedMs:performance.now()-t};
   assert.equal(negative.ok,false);
   assert.match(String(negative.error),/TCP|RPC|connect|unavailable|exceeded|timeout/i);
   assert.ok(negative.nativeElapsedMs<5000,`native deadline missed: ${JSON.stringify(negative)}`);
   assert.ok(receipt.closedPort.wdioElapsedMs<9000,`GUI deadline missed: ${JSON.stringify(receipt.closedPort)}`);
   const stopped=await invoke("kgw_remote_session_stop_v1",{},18000);
   remoteStarted=false;
   receipt.remoteStopped=stopped;
   assert.equal(stopped.state,"stopped");
   assert.equal(stopped.attached,false);assert.equal(stopped.persistent_connection,false);
   assert.equal(await invoke("kgw_remote_session_status_v1",{}),null);
   // A genuine Mainnet server must never become a verified Testnet10 session.
   const wrongStart=await invoke("kgw_remote_session_start_v1",{network:"testnet10",endpoint:`127.0.0.1:${rpc}`},10000);
   remoteStarted=true;
   assert.equal(wrongStart.attached,false);
   const mismatch=await pollSession(x=>x.state==="identity_mismatch"&&!x.attached&&!x.network_verified,"terminal wrong-network identity rejection",30000);
   receipt.persistentWrongNetwork=mismatch;
   const stoppedMismatch=await invoke("kgw_remote_session_stop_v1",{},18000);
   remoteStarted=false;
   assert.equal(stoppedMismatch.attached,false);
   await stopNode();
   receipt.status="PASS_PERSISTENT_RPC_LOSS_RECOVER_AND_GUI_BOUNDED_ENVELOPE";
  }catch(e){receipt.error=String(e?.stack||e);throw e;}
  finally{
   if(remoteStarted){
    try{receipt.postfailRemoteStop=await invoke("kgw_remote_session_stop_v1",{},20000);}
    catch(e){receipt.postfailRemoteError=String(e);}
   }
   if(nodeStarted){
    try{await stopNode();}
    catch(e){receipt.postfailNodeError=String(e);}
   }
   receipt.finished=new Date().toISOString();
   await save();
   console.log("R26_PERSISTENT_REMOTE_SESSION="+JSON.stringify(receipt));
  }
  assert.equal(receipt.status,"PASS_PERSISTENT_RPC_LOSS_RECOVER_AND_GUI_BOUNDED_ENVELOPE");
  assert.ok(!receipt.postfailNodeError&&!receipt.postfailRemoteError);
 });
});
