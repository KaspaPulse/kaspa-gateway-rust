// Windows-only, fresh-root R26 UI lifecycle test. Not a Kas Linux or ASIC test.
// Real Mainnet node+bridge, isolated data/ports, actual Tauri GUI Start/Stop clicks.
import assert from "node:assert/strict";
import path from "node:path";
import net from "node:net";
import {artifactRoot,ensureDir,writeJson} from "../helpers/paths.mjs";
import {parseKeyValueLine} from "../helpers/assertions.mjs";
import {waitForPort} from "../helpers/windows.mjs";
import {openNodeSettings,openBridgeSettings,clickTestId,setControlValueByTestId,
  setControlCheckedByTestId,setControlValueById,readBridgeRuntimeSelection,
  waitForOwnerStatus,waitForStopped,invoke,saveDomState} from "../helpers/tauri-app.mjs";

const network="mainnet", rpc=20910, p2p=20911, stratum=20966, metrics=22913;
const proof={scope:"Windows GUI only; kas Linux and all five ASICs excluded",
  role:"isolated real Mainnet official node and bridge",ports:{rpc,p2p,stratum,metrics},
  frontendActions:"actual GUI DOM click",noAsicChanges:true,productionNodeUntouched:true,
  noExternalRpc:true, started:new Date().toISOString(),events:[],status:"IN_PROGRESS"};
const pause=(ms)=>new Promise(resolve=>setTimeout(resolve,ms));
async function save(){await ensureDir(artifactRoot);await writeJson(path.join(artifactRoot,"r26-windows-only-gui-proof.json"),proof);}
async function liveSubscribe(targetPort){
 return await new Promise((resolve,reject)=>{
  const sock=net.createConnection({host:"127.0.0.1",port:targetPort});
  const timer=setTimeout(()=>{sock.destroy();reject(new Error("STRATUM_PROBE_TIMEOUT"));},5000);
  sock.once("connect",()=>sock.write('{"id":1,"method":"mining.subscribe","params":["R26WindowsOnlyUI/1.0"]}\n'));
  sock.once("data",b=>{clearTimeout(timer);sock.end();resolve(b.toString("utf8"));});
  sock.once("error",e=>{clearTimeout(timer);reject(e);});
 });
}
async function owner(role){
 const res=await waitForOwnerStatus({network,runtimeRole:role,timeoutMs:130000});
 const f=parseKeyValueLine(res.status);
 assert.equal(f.running,"true");
 assert.equal(f.rpc_network,"mainnet");
 assert.equal(f.cpu_enabled,"false");
 return {pid:res.pid,fields:f};
}
async function stopFromUi(role){
 if(role==="bridge")await openBridgeSettings(network);
 else await openNodeSettings(network);
 const name=role==="bridge"?"kgw-bridge-stop-mainnet":"kgw-node-stop-mainnet";
 await clickTestId(name);
 const ended=await waitForStopped({network,runtimeRole:role,timeoutMs:role==="node"?180000:90000});
 proof.events.push({event:"GUI_STOP",role,result:String(ended.status).slice(0,600)});
}
async function startNodeFromUi(){
 await openNodeSettings(network);
 await setControlValueByTestId("kgw-node-field-mainnet-ramScale","0.1");
 await setControlValueByTestId("kgw-node-field-mainnet-rpcListenHost","127.0.0.1");
 await setControlValueByTestId("kgw-node-field-mainnet-rpcListenPort",String(rpc));
 await setControlCheckedByTestId("kgw-node-field-mainnet-listenEnabled",true);
 await browser.waitUntil(()=>browser.execute(()=>{
  const a=document.querySelector('[data-testid="kgw-node-field-mainnet-listenHost"]');
  const b=document.querySelector('[data-testid="kgw-node-field-mainnet-listenPort"]');
  return a&&b&&!a.disabled&&!b.disabled&&!a.readOnly&&!b.readOnly;
 }),{timeout:20000,interval:200});
 await setControlValueByTestId("kgw-node-field-mainnet-listenHost","127.0.0.1");
 await setControlValueByTestId("kgw-node-field-mainnet-listenPort",String(p2p));
 await clickTestId("kgw-node-start-mainnet");
 const state=await owner("node");
 assert.equal(state.fields.rpc_endpoint, `127.0.0.1:${rpc}`);
 await waitForPort("127.0.0.1",rpc,15000);
 await waitForPort("127.0.0.1",p2p,15000);
 proof.events.push({event:"GUI_NODE_STARTED",pid:state.pid,readiness:state.fields.readiness});
 return state;
}
async function startBridgeFromUi(){
 await openBridgeSettings(network);
 await setControlValueByTestId("kgw-bridge-field-mainnet-kaspadAddress",`127.0.0.1:${rpc}`);
 await setControlValueByTestId("kgw-bridge-field-mainnet-stratumPort",`127.0.0.1:${stratum}`);
 await setControlValueByTestId("kgw-bridge-field-mainnet-promPort",`127.0.0.1:${metrics}`);
 const selection=await readBridgeRuntimeSelection(network);
 assert.ok(selection.bridgeInstanceId);
 await setControlValueById(`bridge-mainnet-instancePort-${selection.bridgeInstanceId}`,`127.0.0.1:${stratum}`);
 await setControlValueById(`bridge-mainnet-instanceProm-${selection.bridgeInstanceId}`,`127.0.0.1:${metrics}`);
 await pause(1400);
 const controls=await browser.execute(instanceId=>{
  const panel=document.querySelector('[data-testid="kgw-bridge-panel-mainnet"]');
  return {
   globalStratum:panel.querySelector('[data-testid="kgw-bridge-field-mainnet-stratumPort"]')?.value,
   globalProm:panel.querySelector('[data-testid="kgw-bridge-field-mainnet-promPort"]')?.value,
   instanceStratum:panel.querySelector(`#bridge-mainnet-instancePort-${instanceId}`)?.value,
   instanceProm:panel.querySelector(`#bridge-mainnet-instanceProm-${instanceId}`)?.value
  };
 },selection.bridgeInstanceId);
 proof.events.push({event:"GUI_BRIDGE_BASE_AND_INSTANCE_FIELDS",controls});
 assert.equal(controls.globalStratum,`127.0.0.1:${stratum}`);
 assert.equal(controls.globalProm,`127.0.0.1:${metrics}`);
 assert.equal(controls.instanceStratum,`127.0.0.1:${stratum}`);
 assert.equal(controls.instanceProm,`127.0.0.1:${metrics}`);
 const expectedPreview=`127.0.0.1:${stratum+1}`;
 const expectedProm=`127.0.0.1:${metrics+1}`;
 const expectedTestId=`kgw-bridge-effective-instance-mainnet-${selection.bridgeInstanceId}`;
 await browser.waitUntil(async()=>{
   const state=await browser.execute(tid=>{
     const field=document.querySelector(`[data-testid="${tid}"]`);
     return field?.value||"";
   },expectedTestId);
   return state.includes("NEXT START")&&state.includes(expectedPreview)&&state.includes(expectedProm);
 },{timeout:18000,interval:400,timeoutMsg:"Resolved effective instance UI never displayed both actual next-start listeners"});
 // The Instances section is a user-visible nested settings tab, not the default tab.
 const instanceSection=await browser.$('[data-bridge-network-panel="mainnet"] [data-bridge-section-tab="instances"]');
 await instanceSection.click();
 await browser.waitUntil(()=>browser.execute(()=>{
  const section=document.querySelector('[data-bridge-network-panel="mainnet"] [data-bridge-section-panel="instances"]');
  return !!section&&!section.hidden;
 }),{timeout:10000,interval:250,timeoutMsg:"Bridge Instances section did not become visible"});
 const visiblePreview=await browser.execute(tid=>{
   const field=document.querySelector(`[data-testid="${tid}"]`);
   return {text:field?.value||"",visible:!!field&&!!field.getClientRects().length,readonly:!!field?.readOnly};
 },expectedTestId);
 assert.equal(visiblePreview.visible,true);
 assert.equal(visiblePreview.readonly,true);
 assert.match(visiblePreview.text,/NEXT START/);
 proof.events.push({event:"VISUAL_NEXT_START_EFFECTIVE_PORTS_VERIFIED",preview:visiblePreview.text});
 await save();
 await clickTestId("kgw-bridge-start-mainnet");
 const b=await owner("bridge");
 const nativeListener=String(b.fields.listener||"");
 // Strictly validate the native owner listener; do not probe another process
 // except local loopback and only if the native owner reported it.
 const match=nativeListener.match(/^127\.0\.0\.1:(\d{4,5})$/);
 proof.events.push({event:"GUI_BRIDGE_NATIVE_OWNER",pid:b.pid,listener:nativeListener,
   rpc_endpoint:b.fields.rpc_endpoint,readiness:b.fields.readiness});
 await save();
 assert.ok(match,"Native bridge owner must report explicit local listener, got "+nativeListener);
 const actualPort=Number(match[1]);
 assert.equal(actualPort,stratum+1,"Native bridge R91 first instance allocation mismatch");
 assert.equal(String(b.fields.prometheus_listener),`127.0.0.1:${metrics+1}`);
 await openBridgeSettings(network);
 await browser.waitUntil(async()=>{
   const shown=await browser.execute(()=>document.querySelector('[data-testid="kgw-bridge-live-listeners-mainnet"]')?.textContent||"");
   return shown.includes("LIVE Stratum: "+nativeListener) && shown.includes("LIVE Prometheus: "+String(b.fields.prometheus_listener));
 },{timeout:15000,interval:500,timeoutMsg:"Live Monitor never displayed actual native worker endpoints"});
 const liveText=await browser.execute(()=>{
  const el=document.querySelector('[data-testid="kgw-bridge-live-listeners-mainnet"]');
  return {text:el?.textContent||"",visible:!!el&&!!el.getClientRects().length};
 });
 assert.equal(liveText.visible,true,"Live listener UI must be visible");
 assert.ok(liveText.text.includes(nativeListener));
 assert.ok(liveText.text.includes(String(b.fields.prometheus_listener)));
 proof.events.push({event:"VISUAL_LIVE_NATIVE_PORTS_VERIFIED",live:liveText.text});
 await save();
 await waitForPort("127.0.0.1",actualPort,18000);
 const response=await liveSubscribe(actualPort);
 assert.match(response,/EthereumStratum\/1\.0\.0/);
 proof.events.push({event:"GUI_BRIDGE_STARTED_AND_SUBSCRIBE",pid:b.pid,
  requested_port:stratum,actual_port:actualPort,
  selected_port_matches_actual:actualPort===stratum+1,
  rpc_network:b.fields.rpc_network,response_protocol:"EthereumStratum/1.0.0"});
 return b;
}

describe("KaspaGateway R26 Windows-only Mainnet GUI lifecycle",function(){
 this.timeout(12*60*1000);
 it("starts, monitors, stops and restarts node+bridge using real UI controls",async()=>{
  let nodeStarted=false,bridgeStarted=false;
  try{
   await browser.setTimeout({script:360000,pageLoad:120000});
   nodeStarted=true;
   const n1=await startNodeFromUi();
   await saveDomState(artifactRoot,"windows-node-running");
   bridgeStarted=true;
   const b1=await startBridgeFromUi();
   await saveDomState(artifactRoot,"windows-bridge-running");
   await pause(12000);
   const nstatus=String(await invoke("kgw_runtime_owner_status_v1",{network,runtimeRole:"node"}));
   const bstatus=String(await invoke("kgw_runtime_owner_status_v1",{network,runtimeRole:"bridge"}));
   assert.equal(parseKeyValueLine(nstatus).running,"true");
   assert.equal(parseKeyValueLine(bstatus).running,"true");
   proof.events.push({event:"BOTH_RUNTIME_STABLE_12S",nodePid:n1.pid,bridgePid:b1.pid});
   await stopFromUi("bridge");bridgeStarted=false;
   // Node still stays running when bridge stops.
   const standing=String(await invoke("kgw_runtime_owner_status_v1",{network,runtimeRole:"node"}));
   assert.equal(parseKeyValueLine(standing).running,"true");
   await stopFromUi("node");nodeStarted=false;
   await pause(3200);
   nodeStarted=true;
   const n2=await startNodeFromUi();
   assert.notEqual(n1.pid,n2.pid,"node restart must create new native owner");
   bridgeStarted=true;
   const b2=await startBridgeFromUi();
   assert.notEqual(b1.pid,b2.pid,"bridge restart must create new owner");
   await stopFromUi("bridge");bridgeStarted=false;
   await stopFromUi("node");nodeStarted=false;
   proof.status="PASS_TWO_REAL_GUI_START_STOP_CYCLES_AND_STRATUM_REPLY";
  }catch(e){proof.error=String(e?.stack||e);throw e;}
  finally{
   // Only isolated app-role owners are in scope. Never touch Windows Mainnet SCM.
   if(bridgeStarted){
    try{proof.emergencyBridgeStop=String(await invoke("kgw_kgw_disable_network_v1",{network,runtimeRole:"bridge"},300000));}
    catch(e){proof.emergencyBridgeError=String(e);}
   }
   if(nodeStarted){
    try{proof.emergencyNodeStop=String(await invoke("kgw_kgw_disable_network_v1",{network,runtimeRole:"node"},360000));}
    catch(e){proof.emergencyNodeError=String(e);}
   }
   proof.finished=new Date().toISOString();await save();
   console.log("R26_WINDOWS_ONLY_GUI_NODE_BRIDGE_RESULT="+JSON.stringify({status:proof.status,
     events:proof.events,error:proof.error,emergencyBridgeError:proof.emergencyBridgeError,
     emergencyNodeError:proof.emergencyNodeError}));
  }
  assert.equal(proof.status,"PASS_TWO_REAL_GUI_START_STOP_CYCLES_AND_STRATUM_REPLY");
  assert.equal(proof.emergencyNodeError,undefined);
  assert.equal(proof.emergencyBridgeError,undefined);
 });
});
