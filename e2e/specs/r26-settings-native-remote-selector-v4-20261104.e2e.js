// R26 Settings -> Remote real WebDriver UI, not injected/eval-only test.
// Mainnet official node is local isolated E2E fixture with zero miners.
import assert from "node:assert/strict";
import path from "node:path";
import {artifactRoot,ensureDir,writeJson} from "../helpers/paths.mjs";
import {parseKeyValueLine} from "../helpers/assertions.mjs";
import {invoke,waitForOwnerStatus,waitForStopped,stopOwnedOfficialNodeOnce} from "../helpers/tauri-app.mjs";
const network="mainnet",rpc=19830,p2p=19831;
const receipt={name:"R26_SETTINGS_REMOTE_NATIVE_UI_BUTTON_CHOICES_V4",network,rpc,p2p,scope:"isolated-Windows-Mainnet",noMining:true,steps:[]};
async function save(){await ensureDir(artifactRoot);await writeJson(path.join(artifactRoot,"remote-settings-ui-proof.json"),receipt);}
async function click(id){const btn=await browser.$(id);await btn.waitForClickable({timeout:20000});await btn.click();}
async function readStatus(){return String(await (await browser.$("#kgwRemoteStatus")).getText());}
async function refreshUntil(text,timeout=20000){
 let value="";
 await browser.waitUntil(async()=>{
  await click("#kgwRemoteRefresh");
  value=await readStatus();
  return text.test(value);
 },{interval:550,timeout,timeoutMsg:`Remote UI not updated: ${value}`});
 return value;
}
describe("R26 existing Settings General native Remote selector",function(){
 this.timeout(8*60*1000);
 it("enforces mode/network/endpoint, attaches by official RPC, displays verified status, and stops",async()=>{
  let nodeStarted=false,remoteStarted=false,pid=0;
  try{
   await click('[data-tab="settings"]');
   const card=await browser.$('[data-testid="kgw-remote-settings"]');
   await card.waitForDisplayed({timeout:30000});
   const remoteBtn=await browser.$('[data-testid="kgw-remote-start"]');
   assert.equal(await (await browser.$("#kgwRemoteChooseManaged")).getAttribute("aria-pressed"),"true");
   assert.equal(await remoteBtn.isEnabled(),false);
   await click("#kgwRemoteChooseRemote");
   await browser.waitUntil(async()=>await remoteBtn.isEnabled(),{timeout:5000,interval:100});
   assert.equal(await (await browser.$("#kgwRemoteChooseRemote")).getAttribute("aria-pressed"),"true");
   await click("#kgwRemoteChooseTestnet10");
   assert.equal(await (await browser.$("#kgwRemoteEndpoint")).getValue(),"127.0.0.1:16210");
   await click("#kgwRemoteChooseMainnet");
   assert.equal(await (await browser.$("#kgwRemoteEndpoint")).getValue(),"127.0.0.1:16110");
   const endpoint=await browser.$('[data-testid="kgw-remote-endpoint"]');
   await endpoint.setValue("8.8.8.8:19830");
   await click("#kgwRemoteStart");
   let result=await readStatus();
   assert.match(result,/restricted to loopback|rejected/i);
   assert.equal(await invoke("kgw_remote_session_status_v1",{}),null);
   receipt.steps.push({case:"public-ip-ui-denied",result});
   await endpoint.setValue(`127.0.0.1:${rpc}`);
   receipt.nodeStart=String(await invoke("kgw_kgw_apply_node_settings_v1",{
     network,nodeKind:"integrated-inproc",bridgeKind:"disable",runtimeRole:"node",
     effectiveNodeSettings:{ramScale:0.1,rpcListen:`127.0.0.1:${rpc}`,p2pListen:`127.0.0.1:${p2p}`,
        disableUpnp:true,enableUnsyncedMining:false,unsafeRpc:false,utxoIndex:false,inboundLimit:0}
   },140000)).slice(0,600);
   nodeStarted=true;
   const node=await waitForOwnerStatus({network,runtimeRole:"node",timeoutMs:140000});
   pid=Number(node.pid);
   assert.equal(parseKeyValueLine(node.status).rpc_network,"mainnet");
   await click("#kgwRemoteStart");
   remoteStarted=true;
   result=await refreshUntil(/identity verified=true/,30000);
   const state=await invoke("kgw_remote_session_status_v1",{});
   assert.equal(state.attached,true);
   assert.equal(state.network,"mainnet");
   assert.equal(state.endpoint,`127.0.0.1:${rpc}`);
   assert.equal(state.local_core_started,false);
   assert.equal(state.mining_enabled,false);
   receipt.steps.push({case:"real-rpc-identity-attached-in-settings",result,heartbeats:state.successful_heartbeats});
   await click("#kgwRemoteStop");
   await browser.waitUntil(async()=>/Remote stopped \(verified\)/.test(await readStatus()),
     {timeout:16000,interval:200,timeoutMsg:"Native Remote Stop not confirmed by Settings UI"});
   remoteStarted=false;
   result=await readStatus();
   assert.match(result,/Remote stopped \(verified\)/);
   assert.equal(await invoke("kgw_remote_session_status_v1",{}),null);
   receipt.steps.push({case:"ui-explicit-stop",result});
   const stopped=String(await stopOwnedOfficialNodeOnce(network,{expectedPid:pid,timeoutMs:200000}));
   assert.match(stopped,/graceful=true/);assert.match(stopped,/forced=false/);
   await waitForStopped({network,runtimeRole:"node",timeoutMs:30000});
   nodeStarted=false;
   receipt.nativeNodeStop=stopped.slice(0,550);
   receipt.status="PASS_REAL_EXISTING_SETTINGS_NATIVE_REMOTE_SELECTOR";
  }catch(e){receipt.error=String(e?.stack||e);throw e;}
  finally{
   if(remoteStarted){
    try{receipt.postfailRemoteStop=await invoke("kgw_remote_session_stop_v1",{},20000);}
    catch(e){receipt.postfailRemoteError=String(e);}
   }
   if(nodeStarted){
    try{receipt.postfailNodeStop=String(await stopOwnedOfficialNodeOnce(network,{expectedPid:pid,timeoutMs:200000}));await waitForStopped({network,runtimeRole:"node",timeoutMs:30000});}
    catch(e){receipt.postfailNodeError=String(e);}
   }
   await save();
   console.log("R26_SETTINGS_REMOTE_REAL_UI="+JSON.stringify(receipt));
  }
  assert.equal(receipt.status,"PASS_REAL_EXISTING_SETTINGS_NATIVE_REMOTE_SELECTOR");
  assert.ok(!receipt.postfailNodeError&&!receipt.postfailRemoteError);
 });
});
