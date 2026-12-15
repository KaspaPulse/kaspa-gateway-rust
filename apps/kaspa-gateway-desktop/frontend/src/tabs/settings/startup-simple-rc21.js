// One preference owner for Settings, Node and Bridge. No implicit runtime actions.
import {startupSnapshotValid} from "../../../generated/kgw_frontend_wasm/kgw_frontend_wasm.js";
import {createStartupFlight} from "./startup-flight.js";
const get=id=>document.getElementById(id);
const fallback={actualReady:"",gui:"Start application at Windows sign-in",node:"Start node with computer",bridge:"Start bridge with computer",pending:"Preferences only. Automatic startup is not yet available.",saved:"Selection saved. Automatic startup is not yet available.",saving:"Saving…",conflict:"Conflicting choices. A bridge that owns its own node cannot share that network with another automatic node.",modeChanged:"Bridge mode changed. Clear and select the startup option again.",unavailable:"Automatic startup is not available for this configuration.",error:"Could not save startup preferences. Reopen the program to retry.",loading:"Loading startup preferences…",testnet13:"Testnet 13",bridges:"Bridges",mainnet:"Mainnet",testnet10:"Testnet 10"};
const tr=(key)=>typeof window.kgwT==="function"?window.kgwT("rc21SimpleStartup."+key,fallback[key]):fallback[key];
const nativeStatus=(key)=>typeof window.kgwT==="function"?window.kgwT("rc21Startup."+key,key==="enabled"?"Enabled":"Disabled"):key==="enabled"?"Enabled":"Disabled";

let choices=new Map(),loaded=false,message="loading";
let scanQueued=false;
const isArabic=()=>String(document.documentElement.lang||"").toLowerCase().startsWith("ar");
const labelFor=(key)=>key==="node"?(isArabic()?"تشغيل العقدة تلقائيًا بعد دخول Windows":"Start node after Windows sign-in"):key==="bridge"?(isArabic()?"تشغيل الجسر تلقائيًا بعد دخول Windows":"Start bridge after Windows sign-in"):tr(key);
const refreshText=()=>isArabic()?"تحديث حالة التشغيل التلقائي":"Refresh startup status";
const messages={
 "readFailure":["Could not read startup settings. Refresh to try again.","\u062a\u0639\u0630\u0651\u0631\u062a \u0642\u0631\u0627\u0621\u0629 \u0625\u0639\u062f\u0627\u062f\u0627\u062a \u0628\u062f\u0621 \u0627\u0644\u062a\u0634\u063a\u064a\u0644. \u062d\u062f\u0651\u062b \u0627\u0644\u062d\u0627\u0644\u0629 \u0644\u0644\u0645\u062d\u0627\u0648\u0644\u0629 \u0645\u062c\u062f\u062f\u064b\u0627."],
 "notConfirmed":["The change was not confirmed. Review the refreshed status before trying again.","\u0644\u0645 \u064a\u062a\u0623\u0643\u062f \u062d\u0641\u0638 \u0627\u0644\u062a\u063a\u064a\u064a\u0631. \u0631\u0627\u062c\u0639 \u0627\u0644\u062d\u0627\u0644\u0629 \u0627\u0644\u0645\u062d\u062f\u0651\u062b\u0629 \u0642\u0628\u0644 \u0627\u0644\u0645\u062d\u0627\u0648\u0644\u0629 \u0645\u062c\u062f\u062f\u064b\u0627."],
 "readTimeout":["The read timed out. Status is unknown. Refresh after the request finishes.","\u0627\u0646\u062a\u0647\u062a \u0645\u0647\u0644\u0629 \u0627\u0644\u0642\u0631\u0627\u0621\u0629. \u0627\u0644\u062d\u0627\u0644\u0629 \u0645\u062c\u0647\u0648\u0644\u0629. \u062d\u062f\u0651\u062b \u0627\u0644\u062d\u0627\u0644\u0629 \u0628\u0639\u062f \u0627\u0646\u062a\u0647\u0627\u0621 \u0627\u0644\u0637\u0644\u0628."],
 "writeTimeout":["Saving timed out. The result is unknown. Refresh after the request finishes.","\u0627\u0646\u062a\u0647\u062a \u0645\u0647\u0644\u0629 \u0627\u0644\u062d\u0641\u0638. \u0627\u0644\u0646\u062a\u064a\u062c\u0629 \u0645\u062c\u0647\u0648\u0644\u0629. \u062d\u062f\u0651\u062b \u0627\u0644\u062d\u0627\u0644\u0629 \u0628\u0639\u062f \u0627\u0646\u062a\u0647\u0627\u0621 \u0627\u0644\u0637\u0644\u0628."],
 "draft":["Check the external node mode and the local RPC address for this network in both the draft and saved settings.","\u0631\u0627\u062c\u0639 \u0648\u0636\u0639 \u0627\u0644\u0639\u0642\u062f\u0629 \u0627\u0644\u062e\u0627\u0631\u062c\u064a\u0629 \u0648\u0639\u0646\u0648\u0627\u0646 \u0627\u0644\u0627\u062a\u0635\u0627\u0644 \u0627\u0644\u0645\u062d\u0644\u064a \u0644\u0647\u0630\u0647 \u0627\u0644\u0634\u0628\u0643\u0629 \u0641\u064a \u0627\u0644\u0645\u0633\u0648\u062f\u0629 \u0648\u0627\u0644\u0625\u0639\u062f\u0627\u062f\u0627\u062a \u0627\u0644\u0645\u062d\u0641\u0648\u0638\u0629."],
 "revoke":["The saved selection can still be turned off.","\u064a\u0645\u0643\u0646\u0643 \u0625\u0644\u063a\u0627\u0621 \u0627\u0644\u062a\u0641\u0639\u064a\u0644 \u0627\u0644\u0645\u062d\u0641\u0648\u0638."],
 "install":["Windows sign-in requires a qualified installation.","\u064a\u062a\u0637\u0644\u0628 \u0628\u062f\u0621 \u0627\u0644\u062a\u0634\u063a\u064a\u0644 \u0639\u0646\u062f \u062a\u0633\u062c\u064a\u0644 \u0627\u0644\u062f\u062e\u0648\u0644 \u0646\u0633\u062e\u0629 \u0645\u0624\u0647\u0644\u0629."],
 "registration":["Review the existing Windows sign-in registration.","\u0631\u0627\u062c\u0639 \u062a\u0633\u062c\u064a\u0644 \u0628\u062f\u0621 \u0627\u0644\u062a\u0634\u063a\u064a\u0644 \u0627\u0644\u062d\u0627\u0644\u064a \u0641\u064a Windows."],
 "restoring":["Restoring the selected components after sign-in.","\u062a\u062c\u0631\u064a \u0627\u0633\u062a\u0639\u0627\u062f\u0629 \u0627\u0644\u0645\u0643\u0648\u0646\u0627\u062a \u0627\u0644\u0645\u062d\u062f\u062f\u0629 \u0628\u0639\u062f \u062a\u0633\u062c\u064a\u0644 \u0627\u0644\u062f\u062e\u0648\u0644."],
 "tn13":["Testnet 13 requires separate qualification.","\u062a\u062d\u062a\u0627\u062c \u0634\u0628\u0643\u0629 \u0627\u0644\u0627\u062e\u062a\u0628\u0627\u0631 13 \u0625\u0644\u0649 \u062a\u0623\u0647\u064a\u0644 \u0645\u0633\u062a\u0642\u0644."],
 "qualification":["This component has not been qualified for automatic startup.","\u0644\u0645 \u064a\u064f\u0624\u0647\u0651\u0644 \u0647\u0630\u0627 \u0627\u0644\u0645\u0643\u0648\u0646 \u0644\u0644\u062a\u0634\u063a\u064a\u0644 \u0627\u0644\u062a\u0644\u0642\u0627\u0626\u064a."],
 "login":["Enable application startup at Windows sign-in first.","\u0641\u0639\u0651\u0644 \u0628\u062f\u0621 \u0627\u0644\u062a\u0637\u0628\u064a\u0642 \u0639\u0646\u062f \u062a\u0633\u062c\u064a\u0644 \u0627\u0644\u062f\u062e\u0648\u0644 \u0625\u0644\u0649 Windows \u0623\u0648\u0644\u064b\u0627."],
 "node":["Enable startup for the matching local node first.","\u0641\u0639\u0651\u0644 \u0628\u062f\u0621 \u0627\u0644\u0639\u0642\u062f\u0629 \u0627\u0644\u0645\u062d\u0644\u064a\u0629 \u0627\u0644\u0645\u0637\u0627\u0628\u0642\u0629 \u0623\u0648\u0644\u064b\u0627."],
 "database":["Approve the existing local database first.","\u0627\u0639\u062a\u0645\u062f \u0642\u0627\u0639\u062f\u0629 \u0627\u0644\u0628\u064a\u0627\u0646\u0627\u062a \u0627\u0644\u0645\u062d\u0644\u064a\u0629 \u0627\u0644\u062d\u0627\u0644\u064a\u0629 \u0623\u0648\u0644\u064b\u0627."],
 "manual":["Manual verification of this component is required.","\u064a\u062a\u0637\u0644\u0628 \u0647\u0630\u0627 \u0627\u0644\u0645\u0643\u0648\u0646 \u062a\u062d\u0642\u0642\u064b\u0627 \u064a\u062f\u0648\u064a\u064b\u0627."],
 "sync":["The matching node has not finished syncing.","\u0644\u0645 \u062a\u0643\u062a\u0645\u0644 \u0645\u0632\u0627\u0645\u0646\u0629 \u0627\u0644\u0639\u0642\u062f\u0629 \u0627\u0644\u0645\u0637\u0627\u0628\u0642\u0629."],
 "dependent":["Review the dependent bridge startup setting first.","\u0631\u0627\u062c\u0639 \u0625\u0639\u062f\u0627\u062f \u0628\u062f\u0621 \u0627\u0644\u062c\u0633\u0631 \u0627\u0644\u0645\u0631\u062a\u0628\u0637 \u0623\u0648\u0644\u064b\u0627."],
 "active":["This component is active. Its startup setting cannot be changed now.","\u0627\u0644\u0645\u0643\u0648\u0646 \u0646\u0634\u0637. \u0644\u0627 \u064a\u0645\u0643\u0646 \u062a\u063a\u064a\u064a\u0631 \u0625\u0639\u062f\u0627\u062f \u0628\u062f\u0621 \u062a\u0634\u063a\u064a\u0644\u0647 \u0627\u0644\u0622\u0646."],
 "review":["The saved configuration needs review.","\u062a\u062d\u062a\u0627\u062c \u0627\u0644\u0625\u0639\u062f\u0627\u062f\u0627\u062a \u0627\u0644\u0645\u062d\u0641\u0648\u0638\u0629 \u0625\u0644\u0649 \u0645\u0631\u0627\u062c\u0639\u0629."],
 "notReady":["Automatic startup is unavailable.","\u0627\u0644\u062a\u0634\u063a\u064a\u0644 \u0627\u0644\u062a\u0644\u0642\u0627\u0626\u064a \u063a\u064a\u0631 \u0645\u062a\u0627\u062d."]
};
function explain(code){
 if(!Object.hasOwn(messages,code))return tr(code);
 return messages[code][isArabic()?1:0];
}
const knownHolds=new Set(["install","registration","restoring","tn13","qualification","login","node","database","manual","sync","dependent","active","review"]);
function nativeDetail(c){
 if(c?.reason!=="unavailable")return "";
 return explain(knownHolds.has(c.held_reason)?c.held_reason:"review");
}
const invoke=(name,args={})=>{
 const fn=window.__TAURI__?.core?.invoke;
 if(typeof fn!=="function")throw new Error("IPC unavailable");
 return fn(name,args);
};
function checkedSnapshot(reply){
 if(!startupSnapshotValid(reply))throw new Error("Invalid actual startup snapshot");
 return new Map(reply.choices.map(({key,enabled,available,reason,held_reason})=>{
  const net=key.startsWith("bridge:")?key.slice(7):"";
  const rpc=net?reply.bridge_rpc?.[net]:null;
  return [key,{key,enabled,available,reason,held_reason:knownHolds.has(held_reason)?held_reason:"review",
   rpc:typeof rpc==="string"&&/^127\.0\.0\.1:[1-9]\d{0,4}$/.test(rpc)&&Number(rpc.split(":")[1])<=65535?rpc:null}];
 }));
}
// Native code selects the operator or QA service address. A draft never
// selects a connection target. Recheck the saved and live fields on submit.
function bridgeDraftMatches(c){
 if(!c?.key.startsWith("bridge:"))return true;
 if(!c.rpc)return false;
 const net=c.key.slice(7),prefix="bridge-"+net+"-",mode=prefix+"nodeMode",addr=prefix+"kaspadAddress";
 const modeInput=get(mode),addressInput=get(addr);
 const matches=value=>typeof value==="string"&&value.trim().replace(/^grpc:\/\//i,"")===c.rpc;
 if(modeInput&&modeInput.value!=="external")return false;
 if(addressInput&&!matches(addressInput.value))return false;
 try{
  const raw=window.localStorage.getItem("kgw.bridge.direct.v51.saved:"+net);
  if(raw===null)return Boolean(addressInput);
  const saved=JSON.parse(raw);
  if(saved?.[mode]?.type!=="value"||saved[mode].value!=="external")return false;
  if(!Object.hasOwn(saved,addr))return Boolean(addressInput);
  return saved[addr]?.type==="value"&&matches(saved[addr].value);
 }catch{return false;}
}
function setText(e,t){if(e&&e.textContent!==t)e.textContent=t;}
function control(key,labelKey,local=false){
 const row=document.createElement("div");row.className="rc21-simple-startup-row";row.dataset.rc21SimpleRow=key;
 const label=document.createElement("label");label.className="rc21-simple-startup-label";
 const input=document.createElement("input");input.type="checkbox";input.id="rc21-startup-"+key.replace(":","-")+(local?"-local":"-general");input.disabled=true;input.dataset.rc21StartupChoice=key;input.dataset.settingsNavigation="true";
 const name=document.createElement("span");name.dataset.kgwNoI18n="true";name.dataset.rc21SimpleLabel=labelKey;name.textContent=labelFor(labelKey);
 label.append(input,name);row.append(label);
 {const small=document.createElement("small");small.dataset.rc21SimpleStatus="true";small.dataset.kgwNoI18n="true";small.setAttribute("role","status");row.append(small);}
 return row;
}
function mount(){
 const general=get("kgwSimpleStartupProgram");
 if(general){
  if(!general.querySelector('[data-rc21-simple-row="gui"]'))general.prepend(control("gui","gui"));
  if(!general.querySelector("#kgwStartupRefreshStatus")){
   const refresh=document.createElement("button");refresh.type="button";refresh.id="kgwStartupRefreshStatus";refresh.dataset.settingsNavigation="true";refresh.dataset.kgwNoI18n="true";refresh.textContent=refreshText();general.append(refresh);
  }
  general.dataset.rc21SimpleMounted="true";
 }

 for(const net of ["mainnet","testnet10","testnet13"]){
  for(const kind of ["node","bridge"]){
   const panel=document.querySelector('[data-'+kind+'-network-panel="'+net+'"] [data-'+kind+'-inner-panel="settings"] .kgw-settings-scroll');
   if(panel&&!panel.querySelector('[data-rc21-simple-row]'))panel.prepend(control(kind+":"+net,kind,true));
  }
 }
}
function render(){
 const busy=flight.active();
 for(const input of document.querySelectorAll("[data-rc21-startup-choice]")){
  const c=choices.get(input.dataset.rc21StartupChoice);
  input.checked=loaded&&Boolean(c?.enabled);
  input.indeterminate=!loaded;
  const mismatch=Boolean(loaded&&c?.available&&!bridgeDraftMatches(c));
  const held=mismatch&&!c.enabled;
  input.disabled=busy||intentQueued||!loaded||!c?.available||held;
  const row=input.closest("[data-rc21-simple-row]"),note=row?.querySelector("[data-rc21-simple-status]");
  const reason=(!loaded||busy)?message:held?"unavailable":c?.reason||"unavailable";
  const status=["enabled","disabled"].includes(reason)?nativeStatus(reason):explain(reason==="unavailable"?"notReady":reason);
  let detail=loaded&&!busy?(mismatch?explain("draft"):nativeDetail(c)):"";
  if(detail&&c?.available&&c.enabled)detail+=" "+explain("revoke");
  const display=detail?status+" | "+detail:status;
  setText(note,c?.available&&!busy&&loaded&&!detail?"":display);
  row.title=display;
 }
 for(const e of document.querySelectorAll("[data-rc21-simple-label]"))setText(e,labelFor(e.dataset.rc21SimpleLabel));
 for(const e of document.querySelectorAll("#kgwSimpleStartupStatus"))setText(e,message==="actualReady"?"":explain(message));
 const refresh=get("kgwStartupRefreshStatus");if(refresh){refresh.disabled=busy||intentQueued;setText(refresh,refreshText());}
}
function schedule(){
 if(scanQueued)return;scanQueued=true;
 queueMicrotask(()=>{scanQueued=false;mount();render();});
}
// On timeout the native blocking operation may still be running. Hold
// every control until actual settlement; never retry an uncertain write.
function invalidate(reason){
 loaded=false;
 choices.clear();
 message=reason;
 schedule();
}
function holdTimeout(){
 invalidate(message==="saving"?"writeTimeout":"readTimeout");
}
const flight=createStartupFlight({
 invoke:(write,args)=>invoke(write?"kgw_startup_actual_set_v1":"kgw_startup_actual_status_v1",write?args:{}),
 onTimeout:holdTimeout,
 onSettled:schedule
});
function load(recovery=false){
 if(flight.active()||intentQueued)return;
 message="loading";
 const started=flight.run(false,{},reply=>{
  choices=checkedSnapshot(reply);loaded=true;message=recovery?"notConfirmed":"actualReady";
 },()=>invalidate("readFailure"));
 if(!started)holdTimeout();
 render();
}
function save(key,value){
 const c=choices.get(key);
 if(flight.active()||!loaded||!c?.available||typeof value!=="boolean"||value===c.enabled||(value&&!bridgeDraftMatches(c))){render();return;}
 message="saving";
 const args={key,expected:c.enabled,enable:value};
 if(value&&key.startsWith("bridge:"))args.bridgeRpc=c.rpc;
 const started=flight.run(true,args,reply=>{
  const next=checkedSnapshot(reply),actual=next.get(key);
  if(actual?.enabled!==value||actual.reason==="unavailable"||(args.bridgeRpc&&actual.rpc!==args.bridgeRpc)){
   throw new Error("Unverified startup setting");
  }
  choices=next;loaded=true;message="actualReady";
 },()=>{
  // Only a fresh read may follow an unconfirmed write. Never replay it.
  invalidate("notConfirmed");
  load(true);
 });
 if(!started)holdTimeout();
 render();
}
// Handle explicit checkbox activation before any legacy settings listener.
// Cancelling the browser default click avoids a second, optimistic toggle.
// Input/change are also accepted for accessibility implementations that do
// not emit click. Each physical activation produces at most one native write.
let intentQueued=false;
function request(input,key,value){
 if(intentQueued||flight.active()||!loaded||!choices.get(key)?.available){render();return;}
 intentQueued=true;
 queueMicrotask(()=>{
  intentQueued=false;
  if(input.isConnected===false||input.dataset.rc21StartupChoice!==key){render();return;}
  save(key,value);
 });
}
document.addEventListener("click",e=>{
 const t=e.target;
 if(t?.closest?.("#kgwStartupRefreshStatus")){e.preventDefault();e.stopImmediatePropagation();if(!flight.active()&&!intentQueued)void load();return;}
 // Only explicit settings/network navigation requests another read. Arbitrary
 // clicks, log scrolling, form inputs and repeated telemetry do not.
 if((t?.closest?.('[data-settings-tab="automatic-startup"]')||t?.closest?.('[data-node-network-tab],[data-bridge-network-tab],[data-node-inner-tab="settings"],[data-bridge-inner-tab="settings"]'))&&!t?.matches?.("[data-rc21-startup-choice]")&&!flight.active()&&!intentQueued){queueMicrotask(()=>{if(!flight.active()&&!intentQueued)void load();});}
 if(!t?.matches?.("[data-rc21-startup-choice]"))return;
 e.preventDefault();e.stopImmediatePropagation();
 const c=choices.get(t.dataset.rc21StartupChoice);
 if(c?.available&&!t.disabled)request(t,c.key,!c.enabled);
},true);
const bridgeDraftFields='[id^="bridge-"][id$="-nodeMode"],[id^="bridge-"][id$="-kaspadAddress"]';
for(const event of ["input","change"])document.addEventListener(event,e=>{
 const t=e.target;if(!t?.matches?.("[data-rc21-startup-choice]")){if(event==="change"||t?.matches?.(bridgeDraftFields))schedule();return;}
 e.stopImmediatePropagation();
 if(!t.disabled)request(t,t.dataset.rc21StartupChoice,t.checked);else render();
},true);
window.addEventListener("kgw:language-applied",schedule);
window.addEventListener("storage",event=>{
 if(event.key===null||event.key==="kgw.bridge.direct.v51.saved:mainnet"||event.key==="kgw.bridge.direct.v51.saved:testnet10")schedule();
});
// A successful snapshot needs no re-read on window focus. After a genuine
// failed read, returning to the window may recover eligibility once.
document.addEventListener("visibilitychange",()=>{
 if(document.visibilityState==="visible"&&!loaded&&!flight.active()&&!intentQueued)void load();
},true);
// Log lines and counters change continuously. Inspect only changed subtrees,
// coalesce relevant batches, and restore controls if a lazy panel is rebuilt.
const startupContainers="#kgwSimpleStartupProgram,#kgwSimpleStartupStatus,.kgw-settings-scroll";
const startupTargets=startupContainers+","+bridgeDraftFields;
const removedTargets=startupTargets+",[data-rc21-simple-row],#kgwStartupRefreshStatus";
function containsStartupTarget(nodes,selector){
 for(const node of nodes){
  if(node.nodeType!==1)continue;
  if(node.matches(selector)||(node.childElementCount&&node.querySelector(selector)))return true;
 }
 return false;
}
new MutationObserver(records=>{
 for(const change of records){
  if(containsStartupTarget(change.addedNodes,startupTargets)||
     containsStartupTarget(change.removedNodes,removedTargets)||
     change.target.matches?.(bridgeDraftFields)){
   schedule();
   return;
  }
 }
}).observe(document.documentElement,{childList:true,subtree:true});
mount();render();void load();
// No periodic startup status polling. Native state is revalidated on explicit writes.
