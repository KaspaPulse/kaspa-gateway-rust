import {showEngineLogs, clearEngineLogs, invalidateManagedLogOwner} from "./local-miner-raw-v47.js";
import {word, localizeBridge, syncBridgeTabAccessibility} from "./bridge-locale.js";
import {canAttachControlled,validReward,readSavedTestnetReward,engineOperationBlocker,minerDiagnosticText,observationAgeMs,freshObservationAge,renderScopedMinerControls,clearScopedMinerControls,showMinerReceipt} from "../settings/scoped-miner-controls-v62.js";
import {renderLocalMinerView,clearLocalMinerView} from "../settings/scoped-local-miner-view-v60.js";
import init, {localRawLogInstall,localRawLogRead,localRawLogInvalidate,scopedMinerVerified,BridgeStatusGate,scopedOwnerStatusValid,scopedOwnerProfilesValid,ScopedFrameWatermark} from "../../../generated/kgw_frontend_wasm/kgw_frontend_wasm.js";
await init();
const node = id => document.getElementById(id);
const cpuKey = "kgw.bridge.testnet10.cpu.threads.v1";
const cpuInput = () => node("kgw-independent-tn10-cpu-count");
function cpuValue(raw,max) {
  if (!/^[1-9][0-9]{0,2}$/.test(raw) || !Number.isInteger(max) || max<1 || max>256 || Number(raw)>max) return null;
  return Number(raw);
}
function displayCpuOptions() {
  const input=cpuInput();
  if(!input)return;
  if(input.kgwAvailable && Number(input.max)>input.kgwAvailable)input.max=String(input.kgwAvailable);
  const max=Number(input.max);
  const invalid=cpuValue(input.value,max)===null;
  input.setAttribute("aria-invalid",String(invalid));
  node("tn10-cpu-save").disabled=invalid;
  const range=node("tn10-cpu-range");
  const info=word("cpuRange")+" 1–"+max;
  if(range.textContent!==info)range.textContent=info;
  const feedback=node("tn10-cpu-feedback");
  const message=invalid?word("cpuInvalid"):input.kgwMessage?word(input.kgwMessage):"";
  if(feedback.textContent!==message)feedback.textContent=message;
}
function bindCpuOptions(){
  const input=cpuInput();
  if(!input)return;
  if(!input.kgwBound){
    input.kgwBound=true;
    // Both connection modes run the independent engines on this computer.
    // A live owner may report a stricter limit. Never rewrite the user's draft.
    void invoke("kgw_settings_context_v1",{network:"testnet10"}).then(info=>{
      if(cpuInput()!==input || info?.network!=="testnet10")return;
      const cap=info.availableCpuThreads;
      if(Number.isSafeInteger(cap)&&cap>0){
        input.kgwAvailable=Math.min(256,cap);
        displayCpuOptions();
      }
    }).catch(()=>{});
    try{
      const saved=localStorage.getItem(cpuKey);
      if(cpuValue(saved,256)!==null)input.value=saved;
    }catch{/* Storage can be unavailable; retain the validated default. */}
    input.addEventListener("input",()=>{
      input.kgwMessage="cpuUnsaved";
      const receipt=node("kgw-independent-tn10-cpu-receipt");
      if(receipt)receipt.textContent="";
      displayCpuOptions();
    });
    node("tn10-cpu-save").addEventListener("click",()=>{
      if(cpuValue(input.value,Number(input.max))===null){displayCpuOptions();return;}
      try{
        localStorage.setItem(cpuKey,input.value);
        input.kgwMessage="cpuSaved";
      }catch{input.kgwMessage="cpuSaveFailed";}
      displayCpuOptions();
    });
    node("tn10-cpu-connection").addEventListener("click",()=>{
      const panel=input.closest("[data-bridge-network-panel]");
      const tab=panel?.querySelector('[data-settings-tab="connection"]') || panel?.querySelector('[data-settings-tab-group] [data-settings-tab]');
      if(tab){tab.click();tab.focus();}
    });
    new MutationObserver(displayCpuOptions).observe(input,{attributes:true,attributeFilter:["max"]});
  }
  displayCpuOptions();
}
function ownerCpu(view){
  const devices=view?.devices?.frame?.devices;
  return Array.isArray(devices)?devices.find(d=>d?.backend==="cpu"&&d.deviceId==="cpu"):null;
}

const root = () => node("kgwRemoteSettings");
const selectedNetwork = () => document.querySelector("#kaspa-bridge [data-bridge-network-tab][aria-selected=true]")?.dataset.bridgeNetworkTab;
const rpcNetworks = new Set(["mainnet", "testnet10"]);
let rpcBusy = false;
let preferScoped = false;
let mounted = null;

async function invoke(command, args = {}) {
  const call = window.__TAURI__?.core?.invoke;
  if (typeof call !== "function") throw Error("Native RPC unavailable");
  return call(command, args);
}

function externalTarget(network) {
  const mode = node(`bridge-${network}-nodeMode`)?.value;
  if (mode !== "external") throw Error(word("external"));
  return validatedTarget(String(node(`bridge-${network}-kaspadAddress`)?.value || "").trim());
}

async function rpcAction(action) {
  const net = selectedNetwork(), owner = root();
  if (!owner || !rpcNetworks.has(net) || scopedMode() || rpcBusy || scopedBusy || scopedStatusGate.active() || owner.dataset.checking==="true") return;
  const output = node("kgwRpcStatus");
  const current = () => owner === root() && selectedNetwork() === net && !scopedMode();
  rpcBusy = true;
  node("kgwRpcConnect").disabled = node("kgwRpcDisconnect").disabled = true;
  try {
    let session;
    if (action === "start") {
      const endpoint = externalTarget(net);
      session = await invoke("kgw_remote_session_start_v1", {network:net, endpoint});
    } else if (action === "stop") {
      session = await invoke("kgw_remote_session_stop_v1", {network:net});
    } else {
      session = await invoke("kgw_remote_session_status_v1");
    }
    if (!current()) return;
    const active = Boolean(session && session.state !== "stopped");
    const same = active && session.network === net;
    const legacy = same && !String(session.endpoint).startsWith("https://");
    output.textContent = active
      ? `${session.network} · ${session.endpoint} · ${word(session.attached && session.network_verified ? "attached" : session.state)}`
      : word("rpcOff");
    node("kgwRpcConnect").disabled = active;
    node("kgwRpcDisconnect").disabled = !legacy;
  } catch (error) {
    if (current()) { output.textContent = rpcError(error); node("kgwRpcConnect").disabled = false; }
  } finally {
    rpcBusy = false;
    if (!current() && node("kgwOfficialRpc")?.open) void rpcAction("status");
  }
}
document.addEventListener("click", event => {
  const id = event.target.closest?.("button")?.id;
  if (id === "kgwRetryOwner") { if(!scopedBlocked()){mounted=null;synchronizeNetwork();} return; }
  if (id === "kgwRpcConnect") void rpcAction("start");
  if (id === "kgwRpcDisconnect") void rpcAction("stop");
  if (id === "kgwRpcRefresh") void rpcAction("status");
});
document.addEventListener("toggle", event => {
  if (event.target.id === "kgwOfficialRpc" && event.target.open) void rpcAction("status");
}, true);

function rpcError(error) {
  const message = String(error?.message ?? error);
  if (message.includes("KGW_RPC_REQUIRES_MTLS")) return word("mtls");
  return error instanceof Error ? message : word("failed");
}

function validatedTarget(endpoint) {
  // Match native loopback admission without URL or DNS normalization.
  const parsed = /^(?:grpc:\/\/)?(\[[0-9a-fA-F:]+\]|[0-9.]+):([0-9]{1,5})$/.exec(endpoint);
  if (!parsed) throw Error(word("address"));
  const [, host, rawPort] = parsed;
  const port = Number(rawPort);
  if (!port || port > 65535) throw Error(word("port"));
  if (host.startsWith("[")) {
    const groups = host.slice(1,-1).split("::");
    if (groups.length > 2) throw Error(word("address"));
    const parts = groups.flatMap(g => g ? g.split(":") : []);
    if (parts.some(p => !/^[0-9a-fA-F]{1,4}$/.test(p)) ||
        (groups.length === 1 ? parts.length !== 8 : parts.length >= 8)) throw Error(word("address"));
    if (!/(:|^)0{0,3}1\]$/.test(host) || parts.slice(0,-1).some(p => !/^0+$/.test(p))) throw Error(word("mtls"));
    return "[::1]:" + port;
  }
  const bytes = host.split(".");
  if (bytes.length !== 4 || bytes.some(b => !/^(0|[1-9][0-9]{0,2})$/.test(b) || Number(b)>255)) throw Error(word("address"));
  if (bytes[0] !== "127") throw Error(word("mtls"));
  return host + ":" + port;
}

let scopedState = null;
let scopedKnown = false;
let scopedBusy = false;
const scopedStatusGate = new BridgeStatusGate();
let discoveryPending = false;
let scopedGeneration = 0;
let profilesPending = false;
let scopedObservationGeneration = 0;
const documentVisible = () => document.visibilityState === 'visible';
const scopedFrameWatermark = new ScopedFrameWatermark();
let scopedMinerViewIdentity = null;
let scopedMinerCurrentView = null;
let scopedMinerViewAt = 0;
let scopedMinerViewRevision = 0;
const scopedMinerAge = ()=>scopedMinerCurrentView?observationAgeMs(scopedMinerViewAt,performance.now()):Infinity;
function clearMinerControlSource(){localRawLogInvalidate('scoped');clearEngineLogs();scopedMinerCurrentView=null;scopedMinerViewAt=0;scopedMinerViewRevision++;}
async function scopedAttachMiner(rewardAddress){
  if(!scopedMode()||scopedBlocked()||!canAttachControlled(scopedState,scopedKnown)||!validReward(rewardAddress))return;
  // Re-read immediately before the native action. A value displayed before a
  // settings save is never silently reused or replaced with another reward.
  const savedReward=readSavedTestnetReward();
  if(savedReward.state!=='ready'||savedReward.address!==rewardAddress){
    scopedButtons();
    showMinerReceipt(scopedRoot(),word("reviewReward"));
    return;
  }
  clearMinerControlSource();
  await scopedAction("kgw_scoped_desktop_miner_start_v1",{profileId:scopedState.selected_profile.id,rewardAddress});
}
async function scopedEngineRequest(operation){
  if(!scopedMode()||scopedBlocked())return;
  const blocker=engineOperationBlocker(scopedState,scopedMinerCurrentView,scopedKnown,scopedMinerAge(),operation);
  if(blocker){scopedButtons();showMinerReceipt(scopedRoot(),minerDiagnosticText(blocker));return;}
  if(operation==="enable cpu"){
    const input=cpuInput(), max=ownerCpu(scopedMinerCurrentView)?.maxThreads;
    const threads=cpuValue(input?.value,max);
    if(threads===null){displayCpuOptions();node("tn10-cpu-feedback").textContent=word("cpuInvalid");return;}
    operation="start-cpu "+threads;
  }
  const root=scopedRoot(),generation=scopedGeneration,observation=scopedObservationGeneration,workerPid=scopedMinerCurrentView.workerPid,bridgeEpoch=scopedMinerCurrentView.bridgeEpoch;
  const current=()=>documentVisible()&&root===scopedRoot()&&generation===scopedGeneration&&observation===scopedObservationGeneration&&scopedMode();
  scopedBusy=true;clearMinerControlSource();scopedButtons();
  try{
    const result=await invoke("kgw_scoped_desktop_miner_request_v1",{workerPid,bridgeEpoch,operation});
    if(current()){
      if(result?.admitted===true&&result.executionVerified===false)showMinerReceipt(root,word("admitted"));
      else showMinerReceipt(root,minerDiagnosticText(result?.errorCode));
    }
  }catch{if(current())showMinerReceipt(root,minerDiagnosticText("internal_error"));}
  finally{scopedBusy=false;scopedButtons();if(current())void scopedRefreshState(false);}
}

const scopedRoot = () => node("kgwRemoteSettings");
const scopedMode = () => selectedNetwork() === "testnet10" && scopedRoot()?.dataset.mode === "scoped";
const logRoot = () => node("bridge-testnet10-scopedLive");
const scopedProfile = () => node("kgwScopedRemoteProfile");
const scopedActive = () => Boolean(scopedState?.selected_profile);
const scopedBlocked = () => scopedBusy || scopedStatusGate.active() || rpcBusy;

function scopedPublicState(status) {
  const r = status?.remote, p = status?.selected_profile;
  const verified = scopedMinerVerified(status);
  return {verified, active:Boolean(p), r, p};
}
function scopedButtons() {
  const input=cpuInput();
  if(input && scopedMode()){
    const max=ownerCpu(scopedMinerCurrentView)?.maxThreads;
    if(Number.isInteger(max)&&max>0&&max<=256&&input.max!==String(max))input.max=String(max);
  }
  if (!scopedMode()) return;

  const profile=scopedProfile();
  const {verified,active}=scopedPublicState(scopedState);
  const blocked=scopedBlocked();
  const disconnect=node("kgwRemoteStop");
  const endsBridge=active && ["running","stopping"].includes(scopedState.bridge_state);
  const label=endsBridge?word("disconnectStop"):word("disconnect");
  if(disconnect.textContent!==label)disconnect.textContent=label;
  const disable=(id, value)=>{const el=node(id);if(el)el.disabled=value;};
  if(profile)profile.disabled=scopedBusy||active||profile.options.length<=1;
  disable("kgwRemoteStart",blocked||!scopedKnown||active||!profile?.value);
  disable("kgwRemoteStop",blocked||(scopedKnown&&!active));
  disable("kgwRemoteRefresh",blocked);
  const purpose=node("kgwScopedPurpose");
  const liveBridge=active && scopedState.bridge_state!=="stopped" && scopedState.bridge_state!=="faulted";
  if (liveBridge) purpose.value=scopedState.controlled_miner_attached?"mining":"observe";
  purpose.disabled=scopedBusy || liveBridge;
  const canStart=purpose.value==="mining"
    ? canAttachControlled(scopedState,scopedKnown) && readSavedTestnetReward().state==="ready"
    : scopedKnown && verified && scopedState?.can_start_bridge===true;
  disable("kgwScopedBridgeStart",blocked || !canStart);
  disable("kgwScopedBridgeStop",blocked || !active || scopedState?.bridge_state==="stopped");
  disable("kgwRemoteChooseManaged",scopedBusy || active);
  disable("kgwRemoteChooseScoped",true);
  renderScopedMinerControls(scopedRoot(),scopedState,scopedMinerCurrentView,{
    known:scopedKnown,busy:blocked,ageMs:scopedMinerAge(),
    onAttach:reward=>void scopedAttachMiner(reward),onRequest:op=>void scopedEngineRequest(op)
  });
}
function scopedReadMinerView(status){
  const root=scopedRoot(),generation=scopedGeneration;
  if(!documentVisible()||!root||!scopedMode()||!scopedPublicState(status).verified||status?.controlled_miner_attached!==true){
    scopedMinerViewIdentity=null;clearMinerControlSource();clearLocalMinerView(logRoot());return;
  }
  const identity=status.controlled_miner_pid+":"+status.controlled_miner_epoch;
  if(scopedMinerViewIdentity!==identity){scopedMinerViewIdentity=identity;clearMinerControlSource();clearLocalMinerView(logRoot(),true);}
  const revision=scopedMinerViewRevision;
  const current=()=>documentVisible()&&root===scopedRoot()&&generation===scopedGeneration&&scopedMode()&&scopedKnown&&scopedState?.controlled_miner_attached===true&&
    revision===scopedMinerViewRevision&&identity===scopedState.controlled_miner_pid+":"+scopedState.controlled_miner_epoch;
  const startedAt=performance.now();
  const failed=()=>{
    if(current()){clearMinerControlSource();clearLocalMinerView(logRoot(),true);scopedButtons();}
  };
  // A deadline invalidates presentation, not the native in-flight slot.
  localRawLogRead('scoped','testnet10','',current,view=>{
    if(!current())return;
    const age=observationAgeMs(startedAt,performance.now());
    if(!freshObservationAge(age)||view.workerPid!==status.controlled_miner_pid||view.bridgeEpoch!==status.controlled_miner_epoch||
      (view.devices!==null&&!scopedFrameWatermark.accept(status,view,age))||
      !renderLocalMinerView(logRoot(),view,startedAt)){
      failed();return;
    }
    scopedMinerCurrentView=view;
    scopedMinerViewAt=startedAt;
    showEngineLogs(view,"scoped");
    scopedButtons();
  },failed);
}
function scopedRender(status,refreshMiner=true) {
  if(!documentVisible()||!scopedMode())return;
  if(!scopedOwnerStatusValid(status)) throw Error("Native bridge status unavailable");
  scopedState=status;
  scopedKnown=true;
  const {verified,active,r,p}=scopedPublicState(status);
  if(p && scopedProfile() && Array.from(scopedProfile().options).some(o=>o.value===p.id)) scopedProfile().value=p.id;
  const nativeState=String(r?.state||"stopped");
  const bridgeState=status.bridge_state;
  const connection = verified ? "attached" : nativeState === "attached" ? "unverified" : nativeState;
  const actualBridge = bridgeState === "running" && !verified ? "unverified" : bridgeState;
  const output = node("kgwRemoteStatus");
  const errors = [status.bridge_error, r?.last_error].filter(Boolean);
  const message = !active ? word(scopedProfile()?.options.length > 1 ? "chooseHint" : "noEnroll")
    : [word("node") + " · " + word(connection), word("bridge") + " · " + word(actualBridge),
       errors.some(e => String(e).includes("KGW_RPC_REQUIRES_MTLS")) ? word("mtls") :
       errors.some(e => String(e).includes("explicit restart required")) ? word("restart") : ""].filter(Boolean).join("   |   ");
  if (output.textContent !== message) output.textContent = message;
  output.dataset.state = active && (!verified || bridgeState === "faulted") ? "error" : verified ? "verified" : "idle";
  output.dataset.verified = String(verified);
  const telemetry = node("kgwBridgeTelemetry");
  telemetry.hidden = !active;
  if (active) telemetry.textContent = word("heartbeats") + "  " + (r?.successful_heartbeats ?? 0)
    + "   ·   " + word("reconnects") + "  " + (r?.reconnections ?? 0);
  technicalError(errors.join("\n"));
  scopedButtons();
  if(refreshMiner)void scopedReadMinerView(status);
}
function technicalError(detail) {
  const el = node("kgwBridgeError");
  el.hidden = !detail;
  const pre = el.querySelector("pre");
  if (pre.textContent !== detail) pre.textContent = detail;
}

function scopedUnavailable(error) {
  clearMinerControlSource();
  clearLocalMinerView(logRoot(),scopedState?.controlled_miner_attached===true);
  scopedKnown=false;
  const output=node("kgwRemoteStatus");
  if(output){
    output.textContent=String(error).includes("KGW_RPC_REQUIRES_MTLS") ? word("mtls") : word("unavailable");
    technicalError(String(error));
    node("kgwBridgeTelemetry").hidden=true;
    output.dataset.state="error";
    output.dataset.verified="false";
  }
}
async function scopedProfiles(current) {
  const profiles=await invoke("kgw_scoped_desktop_profiles_v1");
  if(!current())return;
  if(!scopedOwnerProfilesValid(profiles))throw new Error("Invalid profile response");
  const select=scopedProfile();
  if(!select)return;
  const old=select.value;
  select.replaceChildren(new Option(word("choose"),""));
  for(const p of profiles){
    select.add(new Option(p.id+" — "+p.endpoint,p.id));
  }
  if(Array.from(select.options).some(o=>o.value===old))select.value=old;
  if(select.options.length===1)select.options[0].textContent=word("noProfiles");
}
// Discovery, profile refresh and post-action recovery all use this single
// native read slot. Expiring a response never cancels the actual IPC.
function discoveryUnavailable(el) {
  el.dataset.checking="true";
  node("kgwOwnerUnavailable").hidden=false;
}
async function readScopedStatus(discover,loadProfiles=false) {
  if(!documentVisible()||scopedBlocked()||(discover?!discoveryPending||selectedNetwork()!=="testnet10"||scopedMode():!scopedMode()))return;
  const generation=scopedGeneration,observation=scopedObservationGeneration,el=root();
  if(!el)return;
  const current=()=>documentVisible()&&el===root()&&generation===scopedGeneration&&observation===scopedObservationGeneration&&
    (discover?selectedNetwork()==="testnet10"&&!scopedMode():scopedMode());
  const token=scopedStatusGate.begin(performance.now());
  if(!token)return;
  if(discover)discoveryPending=false;
  scopedButtons();
  const unavailable=e=>{
    if(!current())return;
    if(discover)discoveryUnavailable(el);
    else {scopedUnavailable(e);scopedButtons();}
  };
  const live=()=>current()&&scopedStatusGate.accepts(token,performance.now());
  let timer,reply,error,failed=false,expired=false;
  try{
    timer=setTimeout(()=>{
      if(scopedStatusGate.expire(token)){
        expired=true;unavailable("Native bridge status timed out");
      }
    },6000);
    if(loadProfiles){
      await scopedProfiles(live);
      if(!live())return;
      profilesPending=false;
    }
    reply=await invoke("kgw_scoped_desktop_status_v1");
  }catch(e){failed=true;error=e;}
  finally{
    if(timer!==undefined)clearTimeout(timer);
    const accepted=scopedStatusGate.finish(token,performance.now());
    if(current()){
      if(!accepted){if(!expired)unavailable("Native bridge status timed out");}
      else if(failed)unavailable(error);
      else if(!scopedOwnerStatusValid(reply))unavailable("Invalid native bridge status");
      else if(discover){
        if(reply.selected_profile){preferScoped=true;selectMode(true);}
        else{
          delete el.dataset.checking;
          node("kgwOwnerUnavailable").hidden=true;
          if(node("kgwOfficialRpc").open)void rpcAction("status");
        }
      }else scopedRender(reply);
    }
    scopedButtons();
    // A newer navigation may be waiting behind an expired or obsolete flight.
    if(discoveryPending&&documentVisible())void readScopedStatus(true);
  }
}
function scopedRefreshState(loadProfiles=false) {
  return readScopedStatus(false,loadProfiles);
}
async function scopedAction(command,args){
  if(!scopedMode()||scopedBlocked())return;
  const generation=scopedGeneration,observation=scopedObservationGeneration,root=scopedRoot();
  const current=()=>documentVisible()&&root===scopedRoot()&&generation===scopedGeneration&&observation===scopedObservationGeneration&&scopedMode();
  let recovery=false;
  scopedBusy=true;scopedButtons();
  try{
    const status=await invoke(command,args||{});
    if(current())scopedRender(status);
  }catch(e){
    if(current()){scopedUnavailable("Action refused: "+String(e));recovery=true;}
  }finally{
    scopedBusy=false;scopedButtons();
    if(recovery&&current())void scopedRefreshState(false);
    else if(discoveryPending)void readScopedStatus(true);
  }
}
function selectMode(useScoped) {
  const el=root();
  if (!el) return;
  const scoped=useScoped && selectedNetwork()==="testnet10";
  discoveryPending=false;
  delete el.dataset.checking;
  node("kgwOwnerUnavailable").hidden=true;
  invalidateManagedLogOwner();
  el.dataset.mode=scoped?"scoped":"managed";
  const count=cpuInput();
  if(count){count.kgwMode=el.dataset.mode;count.max=String(count.kgwAvailable||256);}
  node("kgwRemoteChooseScoped").setAttribute("aria-pressed",String(scoped));
  node("kgwRemoteChooseManaged").setAttribute("aria-pressed",String(!scoped));
  scopedGeneration++;
  scopedState=null;
  scopedKnown=false;
  node("kgwRemoteChooseManaged").disabled=false;
  node("kgwRemoteChooseScoped").disabled=false;
  clearMinerControlSource();
  clearScopedMinerControls(el);
  clearLocalMinerView(logRoot());
  node("kgwRemoteStatus").textContent="";
  node("kgwBridgeTelemetry").hidden=true;
  technicalError("");
  if (scoped) {
    node("kgwRemoteStatus").textContent=word("checking");
    profilesPending=true;
    scopedButtons();
    void scopedRefreshState(true);
  }
}
function synchronizeNetwork() {
  const el=root(), net=selectedNetwork();
  if (!el || !net) { if(mounted)scopedGeneration++;mounted=null;discoveryPending=false;return; }
  if (el===mounted && el.dataset.network===net && el.parentElement?.dataset.bridgeNetworkPanel===net) return;
  const panel = node("kaspa-bridge").querySelector('[data-bridge-network-panel="' + net + '"]');
  const tabs = panel?.querySelector(".bridge-v7-inner-tabs");
  if (!tabs) return;
  if (el.previousElementSibling !== tabs) tabs.after(el);
  mounted=el;
  localizeBridge(node("kaspa-bridge"));
  bindCpuOptions();
  el.dataset.network=net;
  node("kgwRpcStatus").textContent="";
  node("kgwRpcDisconnect").disabled=true;
  node("kgwRpcConnect").disabled=false;
  selectMode(preferScoped);
  if (net==="testnet10" && !preferScoped) {
    el.dataset.checking="true";
    discoveryPending=true;
    void readScopedStatus(true);
  }
  if (node("kgwOfficialRpc").open) void rpcAction("status");
}

document.addEventListener("click",event=>{
  const id=event.target.closest?.("button")?.id;
  if (!id || selectedNetwork()!=="testnet10" || !root()) return;
  if (id==="kgwRemoteChooseScoped" || id==="kgwRemoteChooseManaged") {
    if ((id==="kgwRemoteChooseManaged" && !scopedMode()) || (id==="kgwRemoteChooseScoped" && scopedMode())) return;
    if (scopedBlocked() || (scopedMode() && (!scopedKnown || scopedActive()))) return;
    preferScoped=id==="kgwRemoteChooseScoped";
    selectMode(preferScoped);
    return;
  }
  if (!scopedMode() || scopedBlocked()) return;
  if (id==="kgwRemoteRefresh") { void scopedRefreshState(true); return; }
  if (id==="kgwRemoteStart" && scopedKnown && !scopedActive() && scopedProfile()?.value) {
    void scopedAction("kgw_scoped_desktop_start_v1",{profileId:scopedProfile().value});
  }
  if (id==="kgwRemoteStop" && scopedActive()) void scopedAction("kgw_scoped_desktop_stop_v1");
  if (id==="kgwScopedBridgeStop" && scopedActive()) void scopedAction("kgw_scoped_desktop_bridge_stop_v1");
  if (id==="kgwScopedBridgeStart" && scopedKnown && scopedPublicState(scopedState).verified) {
    if (node("kgwScopedPurpose").value==="mining") {
      const reward=readSavedTestnetReward();
      if (reward.state==="ready" && reward.address===node("kgwScopedMinerReward")?.value) void scopedAttachMiner(reward.address);
      else { scopedButtons(); showMinerReceipt(root(),word("reviewReward")); }
    } else if (scopedState.can_start_bridge) {
      void scopedAction("kgw_scoped_desktop_bridge_start_v1");
    }
  }
});
document.addEventListener("change",event=>{
  if (["kgwScopedRemoteProfile","kgwScopedPurpose"].includes(event.target.id)) scopedButtons();
});
function applyLanguage() {
  localizeBridge(node("kaspa-bridge"));
  bindCpuOptions();
  if (!scopedMode()) return;
  if (scopedMinerCurrentView && freshObservationAge(scopedMinerAge())) showEngineLogs(scopedMinerCurrentView,"scoped");
  else if(scopedMinerCurrentView){clearMinerControlSource();clearLocalMinerView(logRoot(),true);}
  const placeholder=scopedProfile()?.options[0];
  if (placeholder && placeholder.value==="") placeholder.textContent=word(scopedProfile().options.length>1 ? "choose" : "noProfiles");
  if (scopedKnown && scopedState) scopedRender(scopedState,false);
}
window.addEventListener("kgw:language-applied", applyLanguage);
new MutationObserver(applyLanguage).observe(document.documentElement,{attributes:true,attributeFilter:["lang"]});
// Keep discovery for late mounting/removal, but do not re-query the selected
// bridge owner on unrelated shell, explorer, or node DOM updates.
const bridgeOwnerSelector = "#kaspa-bridge, #kgwRemoteSettings";
const bridgeTabSelector = "[data-bridge-network-tab], [data-bridge-section-tab]";
function bridgeTreeChanged(record) {
  if(record.type!=="childList")return false;
  if(record.target.closest?.(bridgeOwnerSelector))return true;
  for(const nodes of [record.addedNodes,record.removedNodes]){
    for(const changed of nodes){
      if(changed.nodeType===1 && (changed.matches(bridgeOwnerSelector) ||
        changed.querySelector(bridgeOwnerSelector)))return true;
    }
  }
  return false;
}
const ownerObserver=new MutationObserver(records=>{
  const selectionChanged=records.some(r=>r.type==="attributes" &&
    r.attributeName==="aria-selected" && r.target.matches?.(bridgeTabSelector) &&
    r.target.closest("#kaspa-bridge"));
  if(!selectionChanged && !records.some(bridgeTreeChanged))return;
  if(selectionChanged)syncBridgeTabAccessibility(node("kaspa-bridge"));
  synchronizeNetwork();
});
ownerObserver.observe(document.documentElement,{childList:true,subtree:true,attributes:true,attributeFilter:["aria-selected"]});
synchronizeNetwork();
document.addEventListener("visibilitychange",()=>{
  if(documentVisible())return;
  scopedObservationGeneration++;
  if(!scopedMode()){
    if(selectedNetwork()==="testnet10"&&root()){
      root().dataset.checking="true";discoveryPending=true;
    }
    return;
  }
  scopedKnown=false;
  clearMinerControlSource();
  clearLocalMinerView(logRoot(),true);
  const output=node("kgwRemoteStatus");
  if(output){output.textContent=word("unavailable");output.dataset.state="error";output.dataset.verified="false";}
  const telemetry=node("kgwBridgeTelemetry");if(telemetry)telemetry.hidden=true;
  scopedButtons();
});
localRawLogInstall('scoped',()=>{if(scopedMode())void scopedRefreshState(profilesPending);else if(discoveryPending)void readScopedStatus(true);});

function describe(status) {
  if (!status) return "Remote not started. No local core started.";
  const state = String(status.state || "unknown");
  const verified = status.network_verified === true && status.attached === true;
  const text = `Remote ${state} | ${status.network} | ${status.endpoint} | `
    + `identity verified=${verified} | heartbeat=${status.successful_heartbeats ?? 0} | `
    + `reconnections=${status.reconnections ?? 0} | local core started=false | mining=false`;
  return status.last_error ? text + ` | error=${String(status.last_error)}` : text;
}

export const remoteSettingsR26 = Object.freeze({validatedTarget, describe});
