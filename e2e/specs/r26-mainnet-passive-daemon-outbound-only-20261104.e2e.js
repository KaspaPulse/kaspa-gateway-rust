// One foreground test: two genuinely owned Mainnet modes, never miners or WAN listeners.
import assert from "node:assert/strict";
import path from "node:path";
import net from "node:net";
async function inboundTcpAccepted(host, port) {
  return await new Promise((resolve) => {
    const socket=net.connect({host,port});
    let settled=false;
    const finish=(accepted)=>{if(settled)return;settled=true;socket.destroy();resolve(accepted);};
    socket.once("connect",()=>finish(true));
    socket.once("error",()=>finish(false));
    socket.setTimeout(1500,()=>finish(false));
  });
}
import {artifactRoot,ensureDir,writeJson} from "../helpers/paths.mjs";
import {parseKeyValueLine} from "../helpers/assertions.mjs";
import {waitForPort} from "../helpers/windows.mjs";
import {invoke,waitForOwnerStatus,waitForStopped,stopOwnedOfficialNodeOnce} from "../helpers/tauri-app.mjs";

const network="mainnet";
const output={gate:"R26_MAINNET_PASSIVE_DAEMON_CHILD_MODE_IDENTITY",started:new Date().toISOString(),
    miningRequested:false,externalStratumRequested:false,productionTouched:false,results:[]};
async function save(){await ensureDir(artifactRoot);await writeJson(path.join(artifactRoot,"passive-daemon-modes.json"),output);}
describe("R26 Mainnet native self-worker mode inheritance and scoped shutdown",function(){
 this.timeout(11*60*1000);
 it("propagates and isolates PassiveSync and supervised Daemon without exposing ports",async()=>{
   for(const item of [
     {kind:"integrated-as-passive-sync",rpc:19610,p2p:19611},
     {kind:"integrated-as-daemon",rpc:19710,p2p:19711},
   ]){
     const rec={...item,requested:false,stopAttempts:0};
     output.results.push(rec);
     let pid=0;
     try {
       const effective={
         rpcListen:`127.0.0.1:${item.rpc}`,
         p2pListen:item.kind==="integrated-as-passive-sync"
           ?`0.0.0.0:${item.p2p}`:`127.0.0.1:${item.p2p}`,
         ramScale:0.1,disableUpnp:true,inboundLimit:item.kind==="integrated-as-passive-sync"?32:0,
         unsafeRpc:false,enableUnsyncedMining:false,resetDb:false
       };
       rec.requested=true;
       rec.start=String(await invoke("kgw_kgw_apply_node_settings_v1",{
         network,nodeKind:item.kind,bridgeKind:"disable",runtimeRole:"node",
         effectiveNodeSettings:effective
       },180000));
       const owner=await waitForOwnerStatus({network,runtimeRole:"node",timeoutMs:125000});
       pid=owner.pid;
       const fields=parseKeyValueLine(owner.status);
       rec.owner={pid,node_kind:fields.node_kind,network:fields.rpc_network,
         rpc_ready:fields.rpc_ready,cpu_enabled:fields.cpu_enabled,
         p2p_listen:fields.p2p_listen,status:owner.status.slice(0,3500)};
       assert.equal(fields.node_kind,item.kind,"native child mode must match UI-intent mode");
       assert.equal(fields.rpc_network,"mainnet");
       assert.equal(fields.rpc_ready,"true");
       assert.equal(String(fields.cpu_enabled),"false");
       await waitForPort("127.0.0.1",item.rpc,10000);
       assert.match(owner.status,new RegExp("p2p=127\\\\.0\\\\.0\\\\.1:"+item.p2p+"(?:;|$)"));
       const inboundAccepted=await inboundTcpAccepted("127.0.0.1",item.p2p);
       rec.inboundTcpAccepted=inboundAccepted;
       assert.equal(inboundAccepted,false,"inbound P2P must be unavailable in this isolated outbound-only profile");
       if(item.kind==="integrated-as-passive-sync"){
         assert.match(owner.status,/node_kind=integrated-as-passive-sync/);
       }
       rec.result="NATIVE_MODE_RPC_LOOPBACK_AND_P2P_NO_INBOUND_VERIFIED";
     }catch(e){
       rec.error=String(e?.stack||e);
       throw e;
     }finally{
       if(rec.requested){
         rec.stopAttempts++;
         try{
           rec.stopReceipt=pid
             ?String(await stopOwnedOfficialNodeOnce(network,{expectedPid:pid,timeoutMs:240000}))
             :String(await invoke("kgw_kgw_disable_network_v1",{network,runtimeRole:"node"},240000));
           await waitForStopped({network,runtimeRole:"node",timeoutMs:45000});
         }catch(error){rec.stopError=String(error);}
       }
       rec.finished=new Date().toISOString();
       await save();
     }
     assert.ok(!rec.stopError,JSON.stringify(rec.stopError));
     assert.match(rec.stopReceipt,/graceful=true/);
     assert.match(rec.stopReceipt,/forced=false/);
     assert.match(rec.stopReceipt,/core_join=true/);
   }
   output.status="PASS_BOTH_NATIVE_MODES_SAME_EXE_LOCAL_ONLY_GRACEFUL_STOP";
   output.finished=new Date().toISOString();
   await save();
 });
});
