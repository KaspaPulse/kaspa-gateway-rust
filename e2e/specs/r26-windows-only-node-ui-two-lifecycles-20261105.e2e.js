// Windows-only node GUI lifecycle, from the same current R26 test binary.
// Isolated Mainnet data folder. No bridge, kas Linux, ASIC, or production SCM mutation.
import assert from "node:assert/strict";
import net from "node:net";
import {artifactRoot,ensureDir,writeJson} from "../helpers/paths.mjs";
import {parseKeyValueLine} from "../helpers/assertions.mjs";
import {waitForPort} from "../helpers/windows.mjs";
import {openNodeSettings,clickTestId,setControlValueByTestId,setControlCheckedByTestId,
  waitForOwnerStatus,waitForStopped,invoke} from "../helpers/tauri-app.mjs";

const network="mainnet",rpc=20310,p2p=20311;
const delay=(ms)=>new Promise(resolve=>setTimeout(resolve,ms));
const proof={scope:"Windows Mainnet GUI node only; isolated loopback RPC/P2P",
 noKasContact:true,noAsicTouch:true,ports:{rpc,p2p},events:[],
 status:"INCOMPLETE",created:new Date().toISOString()};
async function save(){await ensureDir(artifactRoot);await writeJson(artifactRoot+"/windows-only-node-gui-proof.json",proof);}
async function portClosed(port){
 return await new Promise(resolve=>{
  const socket=net.createConnection({host:"127.0.0.1",port});
  const timer=setTimeout(()=>{socket.destroy();resolve(false);},850);
  socket.once("connect",()=>{clearTimeout(timer);socket.destroy();resolve(false);});
  socket.once("error",()=>{clearTimeout(timer);resolve(true);});
 });
}
async function startedNode(cycle){
 await openNodeSettings(network);
 await setControlValueByTestId("kgw-node-field-mainnet-ramScale","0.1");
 await setControlValueByTestId("kgw-node-field-mainnet-rpcListenHost","127.0.0.1");
 await setControlValueByTestId("kgw-node-field-mainnet-rpcListenPort",String(rpc));
 await setControlCheckedByTestId("kgw-node-field-mainnet-listenEnabled",true);
 await browser.waitUntil(()=>browser.execute(()=>{
   const h=document.querySelector('[data-testid="kgw-node-field-mainnet-listenHost"]');
   const p=document.querySelector('[data-testid="kgw-node-field-mainnet-listenPort"]');
   return h&&p&&!h.disabled&&!p.disabled&&!h.readOnly&&!p.readOnly;
 }),{timeout:20000,interval:200});
 await setControlValueByTestId("kgw-node-field-mainnet-listenHost","127.0.0.1");
 await setControlValueByTestId("kgw-node-field-mainnet-listenPort",String(p2p));
 await clickTestId("kgw-node-start-mainnet");
 const owner=await waitForOwnerStatus({network,runtimeRole:"node",timeoutMs:150000});
 const f=parseKeyValueLine(owner.status);
 assert.equal(f.running,"true");assert.equal(f.rpc_network,"mainnet");
 assert.equal(f.cpu_enabled,"false");assert.equal(f.rpc_endpoint,`127.0.0.1:${rpc}`);
 assert.equal(f.p2p,`127.0.0.1:${p2p}`);
 await waitForPort("127.0.0.1",rpc,15000);
 await waitForPort("127.0.0.1",p2p,15000);
 proof.events.push({cycle,event:"GUI_NODE_STARTED",pid:owner.pid,readiness:f.readiness,
  rpc:f.rpc,p2p:f.p2p});
 await save();return Number(owner.pid);
}
async function stoppedNode(cycle){
 await openNodeSettings(network);
 await clickTestId("kgw-node-stop-mainnet");
 const end=await waitForStopped({network,runtimeRole:"node",timeoutMs:180000});
 await delay(1250);
 assert.equal(await portClosed(rpc),true,"RPC remains open after GUI Stop");
 assert.equal(await portClosed(p2p),true,"P2P remains open after GUI Stop");
 proof.events.push({cycle,event:"GUI_NODE_STOPPED_AND_PORTS_CLOSED",status:String(end.status).slice(0,500)});
 await save();
}
describe("R26 Windows-only latest-source GUI node Start/Stop",function(){
 this.timeout(9*60*1000);
 it("uses the real Start and Stop buttons twice and releases local RPC/P2P",async()=>{
  let started=false;
  try{
   await browser.setTimeout({script:360000,pageLoad:120000});
   for(let cycle=1;cycle<=2;cycle++){
    started=true;
    const pid=await startedNode(cycle);
    await delay(2000);
    const still=parseKeyValueLine(String(await invoke("kgw_runtime_owner_status_v1",{network,runtimeRole:"node"})));
    assert.equal(still.running,"true");
    assert.equal(Number(still.pid),pid);
    proof.events.push({cycle,event:"NODE_HEALTH_STABLE",pid});
    await stoppedNode(cycle);
    started=false;
    if(cycle===1)await delay(2500);
   }
   const pids=proof.events.filter(x=>x.event==="GUI_NODE_STARTED").map(x=>Number(x.pid));
   assert.equal(pids.length,2);assert.notEqual(pids[0],pids[1]);
   proof.status="PASS_TWO_REAL_NODE_GUI_START_STOP_CYCLES";
  }catch(e){proof.status="FAIL_CLOSED_NODE_GUI";proof.error=String(e?.stack||e);throw e;}
  finally{
   if(started){
    try{
     proof.emergencyNodeStop=String(await invoke("kgw_kgw_disable_network_v1",{network,runtimeRole:"node"},360000));
     await waitForStopped({network,runtimeRole:"node",timeoutMs:45000});
    }catch(e){proof.emergencyNodeStopError=String(e);}
   }
   proof.finished=new Date().toISOString();await save();
   console.log("R26_WINDOWS_ONLY_NODE_GUI_FINAL="+JSON.stringify({
     status:proof.status,events:proof.events,error:proof.error,
     emergencyNodeStopError:proof.emergencyNodeStopError
   }));
  }
  assert.equal(proof.status,"PASS_TWO_REAL_NODE_GUI_START_STOP_CYCLES");
 });
});
