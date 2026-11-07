// Bridge UI-only Mainnet E2E: external READ-ONLY loopback RPC from an already-running
// Windows node. Never starts or stops a node/service and never targets kas/ASIC.
import assert from "node:assert/strict";
import net from "node:net";
import path from "node:path";
import {artifactRoot,ensureDir,writeJson} from "../helpers/paths.mjs";
import {parseKeyValueLine} from "../helpers/assertions.mjs";
import {waitForPort} from "../helpers/windows.mjs";
import {openBridgeSettings,clickTestId,setControlValueByTestId,setControlValueById,
 readBridgeRuntimeSelection,waitForOwnerStatus,waitForStopped,invoke,saveDomState} from "../helpers/tauri-app.mjs";
const network="mainnet", rpc=16110,stratum=20266,metrics=22213;
const delay=(ms)=>new Promise(resolve=>setTimeout(resolve,ms));
const proof={scope:"Windows-only isolated Bridge GUI; current local Mainnet RPC read-only",
 noAsic:true,noKasContact:true,productionNodeUnchangedExpected:true,
 ports:{rpc,stratum,metrics},events:[],created:new Date().toISOString(),status:"INCOMPLETE"};
async function save(){await ensureDir(artifactRoot);await writeJson(path.join(artifactRoot,"bridge-gui-existing-node-proof.json"),proof);}
async function sendSubscribe(port){
 return new Promise((resolve,reject)=>{
  const socket=net.createConnection({host:"127.0.0.1",port});
  const timeout=setTimeout(()=>{socket.destroy();reject(new Error("STRATUM_RESPONSE_TIMEOUT"));},7000);
  socket.once("connect",()=>socket.write('{"id":1,"method":"mining.subscribe","params":["KGWWindowsUiTest/1.0"]}\n'));
  socket.once("data",b=>{clearTimeout(timeout);socket.end();resolve(b.toString("utf8"));});
  socket.once("error",e=>{clearTimeout(timeout);reject(e);});
 });
}
async function freshOwner(){
 const result=await waitForOwnerStatus({network,runtimeRole:"bridge",timeoutMs:90000});
 const fields=parseKeyValueLine(result.status);
 assert.equal(fields.role,"bridge");
 assert.equal(fields.running,"true");
 assert.equal(fields.rpc_network,"mainnet");
 assert.equal(fields.rpc_ready,"true");
 assert.equal(fields.cpu_enabled,"false");
 assert.equal(fields.rpc_endpoint,"127.0.0.1:16110");
 return {pid:Number(result.pid),fields};
}
async function startViaUi(cycle){
 await openBridgeSettings(network);
 // Both high-level and per-instance controls are set. Preflight validates
 // that the native owner used the value actually presented in the UI.
 await setControlValueByTestId("kgw-bridge-field-mainnet-kaspadAddress","127.0.0.1:16110");
 await setControlValueByTestId("kgw-bridge-field-mainnet-stratumPort",`127.0.0.1:${stratum}`);
 await setControlValueByTestId("kgw-bridge-field-mainnet-promPort",`127.0.0.1:${metrics}`);
 const selected=await readBridgeRuntimeSelection(network);
 assert.ok(selected.bridgeInstanceId,"No active Stratum instance");
 await setControlValueById(`bridge-mainnet-instancePort-${selected.bridgeInstanceId}`,`127.0.0.1:${stratum}`);
 await setControlValueById(`bridge-mainnet-instanceProm-${selected.bridgeInstanceId}`,`127.0.0.1:${metrics}`);
 await delay(1300);
 const before=await browser.execute((wanted)=>{
  const panel=document.querySelector('[data-testid="kgw-bridge-panel-mainnet"]');
  const ids=["kaspadAddress","stratumPort","promPort"];
  const values=Object.fromEntries(ids.map(k=>[k,panel.querySelector(`[data-testid="kgw-bridge-field-mainnet-${k}"]`)?.value]));
  values.instancePort=panel.querySelector(`#bridge-mainnet-instancePort-${wanted}`)?.value;
  values.instanceProm=panel.querySelector(`#bridge-mainnet-instanceProm-${wanted}`)?.value;
  values.preview=panel.querySelector('#bridge-mainnet-previewStatus')?.textContent?.slice(0,300);
  return values;
 },selected.bridgeInstanceId);
 proof.events.push({cycle,event:"BEFORE_GUI_START",values:before});
 await save();
 assert.equal(before.stratumPort,`127.0.0.1:${stratum}`);
 assert.equal(before.instancePort,`127.0.0.1:${stratum}`);
 await clickTestId("kgw-bridge-start-mainnet");
 const owner=await freshOwner();
 const nativeListener=String(owner.fields.listener||"");
 proof.events.push({cycle,event:"NATIVE_OWNER_STARTED",pid:owner.pid,requestedBasePort:stratum,expectedAllocatedPort:stratum+1,listener:nativeListener,
  prometheus:owner.fields.prometheus_listener,semanticReadiness:owner.fields.semantic_readiness});
 await save();
 assert.equal(nativeListener,`127.0.0.1:${stratum+1}`,"GUI selected Stratum port differs from real worker listener");
 assert.equal(String(owner.fields.prometheus_listener),`127.0.0.1:${metrics+1}`);
 await waitForPort("127.0.0.1",stratum+1,12000);
 const response=await sendSubscribe(stratum+1);
 assert.match(response,/EthereumStratum\/1\.0\.0/);
 proof.events.push({cycle,event:"SYNTHETIC_SUBSCRIBE_OK",pid:owner.pid,
  responseType:"EthereumStratum/1.0.0",miningSharesSent:0});
 return owner;
}
async function stopViaUi(cycle){
 await openBridgeSettings(network);
 await clickTestId("kgw-bridge-stop-mainnet");
 const stopped=await waitForStopped({network,runtimeRole:"bridge",timeoutMs:120000});
 proof.events.push({cycle,event:"GUI_BRIDGE_STOPPED",status:String(stopped.status).slice(0,500)});
 await save();
}
describe("R26 Windows Mainnet Bridge UI lifecycle using existing Windows-only node",function(){
 this.timeout(7*60*1000);
 it("starts and stops native external-node Stratum via actual GUI buttons in two cycles",async()=>{
  let requested=false;
  try{
   await browser.setTimeout({script:220000});
   for(let cycle=1;cycle<=2;cycle++){
    requested=true;
    const bridge=await startViaUi(cycle);
    await delay(2500);
    const still=parseKeyValueLine(String(await invoke("kgw_runtime_owner_status_v1",{network,runtimeRole:"bridge"})));
    assert.equal(still.running,"true");
    assert.equal(Number(still.pid),bridge.pid);
    proof.events.push({cycle,event:"HEALTH_STABLE",pid:bridge.pid});
    await stopViaUi(cycle);
    requested=false;
    if(cycle===1)await delay(2500);
   }
   assert.notEqual(proof.events.find(e=>e.cycle===1&&e.event==="NATIVE_OWNER_STARTED").pid,
     proof.events.find(e=>e.cycle===2&&e.event==="NATIVE_OWNER_STARTED").pid);
   proof.status="PASS_TWO_REAL_BRIDGE_UI_START_STOP_CYCLES_AND_LIVE_STRATUM";
  }catch(error){
   proof.error=String(error?.stack||error);proof.status="FAIL_CLOSED_GUI_BRIDGE";throw error;
  }finally{
   if(requested){
    try{
     proof.emergencyBridgeStop=String(await invoke("kgw_kgw_disable_network_v1",
      {network,runtimeRole:"bridge"},180000));
     await waitForStopped({network,runtimeRole:"bridge",timeoutMs:45000});
    }catch(e){proof.emergencyBridgeError=String(e);}
   }
   proof.finished=new Date().toISOString();
   await save();
   console.log("R26_WINDOWS_ONLY_BRIDGE_GUI="+JSON.stringify({
    status:proof.status,events:proof.events,error:proof.error,
    emergencyBridgeError:proof.emergencyBridgeError
   }));
  }
  assert.equal(proof.status,"PASS_TWO_REAL_BRIDGE_UI_START_STOP_CYCLES_AND_LIVE_STRATUM");
 });
});
