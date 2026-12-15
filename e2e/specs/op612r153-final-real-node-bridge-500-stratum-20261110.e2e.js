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

const network="mainnet", rpc=20610, p2p=20611, stratum=20666, metrics=22613;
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
 await waitForPort("127.0.0.1",actualPort,18000);
 const response=await liveSubscribe(actualPort);
 assert.match(response,/EthereumStratum\/1\.0\.0/);
 proof.events.push({event:"GUI_BRIDGE_STARTED_AND_SUBSCRIBE",pid:b.pid,
  requested_port:stratum,actual_port:actualPort,
  selected_port_matches_actual:actualPort===stratum+1,
  rpc_network:b.fields.rpc_network,response_protocol:"EthereumStratum/1.0.0"});
 return b;
}


async function oneSocket(kind,i) {
 return await new Promise(resolve=>{
  let closed=false;const started=Date.now();let response="";
  const sock=net.createConnection({host:"127.0.0.1",port:stratum+1});
  const timeout=setTimeout(()=>finish("timeout"),4500);
  function finish(outcome) {
   if(closed)return;closed=true;clearTimeout(timeout);
   try{sock.destroy();}catch{}
   resolve({kind,outcome,latencyMs:Date.now()-started,
    protocol:response.includes("EthereumStratum/1.0.0")});
  }
  sock.on("connect",()=>{
   const line=kind==="valid"?
    JSON.stringify({id:i+10,method:"mining.subscribe",params:["R153_Isolated_Test_Only"]})+"\n":
    kind==="malformed"?"{bad-json-REMOVED\n":
    JSON.stringify({id:i+10,method:"mining.subscribe",params:["X".repeat(128*1024)]})+"\n";
   sock.write(line);
  });
  sock.on("data",b=>{response+=b.toString("utf8");finish("reply");});
  sock.on("end",()=>finish("eof"));
  sock.on("error",e=>finish("error:"+e.code));
 });
}
async function boundedLoad(kind,count,parallel) {
 const start=Date.now(),out=Array(count),threads=[];
 let next=0;
 for(let t=0;t<parallel;t++)threads.push((async()=>{
  while(next<count){
   const id=next++;
   out[id]=await oneSocket(kind,id);
  }
 })());
 await Promise.all(threads);
 const success=out.filter(x=>x.protocol).length;
 const latency=out.map(x=>x.latencyMs).sort((a,b)=>a-b);
 return {kind,count,parallel,success,failures:count-success,
  p95Ms:latency[Math.floor((count-1)*0.95)],
  maxMs:latency.at(-1),
  elapsedMs:Date.now()-start,
  outcomes:Object.entries(out.reduce((a,x)=>(a[x.outcome]=(a[x.outcome]||0)+1,a),{}))};
}
describe("OP612R153 real isolated Node+Bridge bounded hostile Stratum load",function(){
 this.timeout(25*60*1000);
 it("native start; 500 bounded clients; malformed and 128KiB frames; remain responsive; stop",async()=>{
  let nodeStarted=false,bridgeStarted=false;
  try {
   await browser.setTimeout({script:360000,pageLoad:120000});
   nodeStarted=true;
   const node=await startNodeFromUi();
   bridgeStarted=true;
   const bridge=await startBridgeFromUi();
   const r1=await boundedLoad("valid",400,16);
   proof.events.push({event:"R153_VALID_STRATUM_LOAD",result:r1});
   await save();
   assert.ok(r1.success>=380,"valid subscribe success below 95%: "+JSON.stringify(r1));
   assert.ok(r1.p95Ms<4500,"valid subscribe p95 above 4.5sec: "+JSON.stringify(r1));
   const r2=await boundedLoad("malformed",92,12);
   const r3=await boundedLoad("large",8,4);
   proof.events.push({event:"R153_HOSTILE_INPUT_LOAD",malformed:r2,large:r3});
   await save();
   // Real WebView2 must remain responsive after the 500 connection attempts.
  const uiProbeStart=Date.now();
  const uiState=await browser.execute(()=>({
    ready:document.readyState,
    ipc:typeof window.__TAURI__?.core?.invoke==="function",
    bridge:!!document.querySelector('[data-testid="kgw-bridge-panel-mainnet"]')
  }));
  const uiElapsedMs=Date.now()-uiProbeStart;
  assert.equal(uiState.ready,"complete","WebView2 document unresponsive under load");
  assert.equal(uiState.ipc,true,"native IPC disappeared under Stratum load");
  assert.equal(uiState.bridge,true,"bridge GUI panel disappeared under Stratum load");
  assert.ok(uiElapsedMs<15000,"GUI stalled beyond 15 seconds: "+uiElapsedMs);
  proof.events.push({event:"R153_POST_500_CLIENTS_REAL_GUI_RESPONSIVENESS",elapsedMs:uiElapsedMs,uiState});
  await save();
  const healthy=await owner("bridge");
   assert.equal(healthy.pid,bridge.pid,"bridge process changed after hostile input");
   const nodeHealthy=await owner("node");
   assert.equal(nodeHealthy.pid,node.pid,"node process changed after hostile input");
   const last=await liveSubscribe(stratum+1);
   assert.match(last,/EthereumStratum\/1\.0\.0/);
   proof.events.push({event:"R153_POST_LOAD_BOTH_HEALTHY",nodePid:node.pid,bridgePid:bridge.pid});
   await stopFromUi("bridge");bridgeStarted=false;
   await stopFromUi("node");nodeStarted=false;
   proof.status="PASS_R153_NATIVE_500_STRATUM_CLIENTS_AND_HOSTILE_FRAMES";
  }catch(e){
   proof.error=String(e?.stack||e);
   throw e;
  }finally{
   if(bridgeStarted) {
    try{proof.emergencyBridgeStop=String(await invoke("kgw_kgw_disable_network_v1",{network,runtimeRole:"bridge"},300000));}
    catch(e){proof.emergencyBridgeError=String(e);}
   }
   if(nodeStarted) {
    try{proof.emergencyNodeStop=String(await invoke("kgw_kgw_disable_network_v1",{network,runtimeRole:"node"},360000));}
    catch(e){proof.emergencyNodeError=String(e);}
   }
   proof.finished=new Date().toISOString();
   await save();
  }
  assert.equal(proof.status,"PASS_R153_NATIVE_500_STRATUM_CLIENTS_AND_HOSTILE_FRAMES");
  assert.equal(proof.emergencyBridgeError,undefined);
  assert.equal(proof.emergencyNodeError,undefined);
 });
});
