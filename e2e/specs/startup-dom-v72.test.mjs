import test from "node:test";
import assert from "node:assert/strict";
import {readFile} from "node:fs/promises";
import init from "../../apps/kaspa-gateway-desktop/frontend/generated/kgw_frontend_wasm/kgw_frontend_wasm.js";

const frontend=new URL("../../apps/kaspa-gateway-desktop/frontend/",import.meta.url);
const bytes=await readFile(new URL("generated/kgw_frontend_wasm/kgw_frontend_wasm_bg.wasm",frontend));
await init({module_or_path:bytes});
const flush=()=>new Promise(resolve=>setImmediate(resolve));
const snapshot=()=>({
  production_activation_available:false,
  choices:["gui","node:mainnet","node:testnet10","node:testnet13","bridge:mainnet","bridge:testnet10","bridge:testnet13"].map(key=>
    key.endsWith("13")?{key,enabled:false,available:false,reason:"unavailable",held_reason:"held"}
      :{key,enabled:false,available:true,reason:"disabled",held_reason:null})
});
const serviceNames=["Mainnet","Testnet10","MainnetBridge","Testnet10Bridge"].map(s=>"KaspaGatewayRC21."+s);
const evidence=host=>({
  host,service_dispatch_available:false,activation_available:false,
  login:{name:"Windows sign-in",state:"DISABLED",detail:null,pid:null},
  services:serviceNames.map(name=>({name,state:"NOT_INSTALLED",pid:null,detail:null})),
  runtime:["mainnet","testnet10"].flatMap(network=>["node","bridge"].map(role=>({
    network,role,owned_worker:"running=false",observation_error:null
  })))
});
const text={nodeType:3};
const element=selector=>({nodeType:1,childElementCount:0,matches:s=>s.split(",").includes(selector)});
const wrap=child=>({...element("section"),childElementCount:1,querySelector:s=>child.matches(s)?child:null});
const record=(addedNodes=[],removedNodes=[],target=element("div"))=>({type:"childList",target,addedNodes,removedNodes});
let version=0;
async function fixture(kind){
  const map=new Map(), handlers={}, events={}, pending=[], calls=[];
  const counts={panels:0,renders:0,lookups:0};
  let observe,clock=1000,serial=0;
  const timers=new Map();
  globalThis.performance={now:()=>clock};
  function replace(){
    const panel={dataset:{},textContent:"",title:""};
    map.set("kgwStartupOsEvidence",panel);
    map.set("kgwStartupOsRefresh",{disabled:false});
    return panel;
  }
  const original=replace();
  const button=()=>map.get("kgwStartupOsRefresh");
  const doc={
    documentElement:{lang:"en"},visibilityState:"visible",
    getElementById(k){if(k==="kgwStartupOsEvidence")counts.lookups++;return map.get(k)??null;},
    querySelector(){counts.panels++;return null;},
    querySelectorAll(s){if(s==="[data-rc21-startup-choice]")counts.renders++;return [];},
    addEventListener(k,f){handlers[k]=f;}
  };
  globalThis.document=doc;
  globalThis.window={
    addEventListener(k,f){events[k]=f;},
    setTimeout(fn,ms){timers.set(++serial,{fn,ms});return serial;},
    clearTimeout(id){timers.delete(id);},
    __TAURI__:{core:{invoke(name){
      calls.push(name);
      if(name==="kgw_startup_actual_status_v1")return Promise.resolve(snapshot());
      if(name==="kgw_startup_os_evidence_v1")return new Promise((resolve,reject)=>pending.push({resolve,reject}));
      throw Error("unexpected write");
    }}}
  };
  globalThis.MutationObserver=class{
    constructor(fn){observe=fn;}
    observe(root,options){assert.equal(root,doc.documentElement);assert.equal(options.childList,true);}
  };
  const path=kind==="os-evidence"
    ?new URL("./startup-os-evidence-rc21.mjs",import.meta.url)
    :new URL("src/tabs/settings/startup-"+kind+"-rc21.js",frontend);
  await import(path.href+"#case="+(++version));
  await flush();
  Object.assign(counts,{panels:0,renders:0,lookups:0});
  return {timers,advance:ms=>{clock+=ms;},observe,map,counts,handlers,events,pending,calls,replace,original,button};
}
const osPanel=element("#kgwStartupOsEvidence");

test("log text and unrelated elements do not rescan startup controls",async()=>{
  const f=await fixture("simple");
  for(let i=0;i<50;i++){
    f.observe([record([text],[text]),record([wrap(element("span"))],[element("div")])]);
    await flush();
  }
  assert.deepEqual(f.counts,{panels:0,renders:0,lookups:0});
  assert.deepEqual(f.calls,["kgw_startup_actual_status_v1"]);
});

test("lazy nested panels, removed rows and settings fields trigger coalesced work",async()=>{
  const f=await fixture("simple");
  const panel=wrap(element(".kgw-settings-scroll"));
  f.observe([record([panel]),record([panel])]);f.observe([record([panel])]);await flush();
  assert.equal(f.counts.renders,1);
  f.observe([record([],[element("[data-rc21-simple-row]")])]);await flush();
  assert.equal(f.counts.renders,2);
  f.observe([record([element('[id^="bridge-"][id$="-nodeMode"]')])]);await flush();
  assert.equal(f.counts.renders,3);
  f.handlers.input({target:element('[id^="bridge-"][id$="-kaspadAddress"]')});await flush();
  assert.equal(f.counts.renders,4);
  f.events["kgw:language-applied"]();await flush();
  assert.equal(f.counts.renders,5);
  assert.deepEqual(f.calls,["kgw_startup_actual_status_v1"]);
});

test("evidence ignores telemetry and never requests a worker action",async()=>{
  const f=await fixture("os-evidence");
  for(let i=0;i<100;i++)f.observe([record([text],[text]),record([element("span")])]);
  assert.equal(f.counts.lookups,0);
  assert.deepEqual(f.calls,["kgw_startup_os_evidence_v1"]);
  f.pending[0].resolve(evidence("current"));await flush();
  assert.match(f.original.textContent,/current/);
  assert.equal(f.button().disabled,false);
});

for(const failure of [false,true]){
  test("replaced panel discards late "+(failure?"failure":"success")+" and only the last panel refreshes",async()=>{
    const f=await fixture("os-evidence");
    const first=f.replace();f.observe([record([wrap(osPanel)],[osPanel])]);
    const last=f.replace();f.observe([record([osPanel],[wrap(osPanel)])]);
    assert.equal(f.pending.length,1);
    if(failure)f.pending[0].reject(Error("obsolete"));
    else f.pending[0].resolve(evidence("obsolete"));
    await flush();
    f.events["kgw:language-applied"]();
    assert.doesNotMatch(first.title+last.textContent+last.title,/obsolete/);
    assert.equal(f.pending.length,2);
    assert.equal(f.button().disabled,true);
    f.pending[1].resolve(evidence("fresh"));await flush();
    assert.match(last.textContent,/fresh/);
    assert.equal(f.button().disabled,false);
    assert.deepEqual(f.calls,Array(2).fill("kgw_startup_os_evidence_v1"));
  });
}

test("removing the evidence panel during a read leaves its button disabled and schedules no detached read",async()=>{
  const f=await fixture("os-evidence");
  f.map.delete("kgwStartupOsEvidence");f.observe([record([],[osPanel])]);
  f.pending[0].resolve(evidence("obsolete"));await flush();
  assert.equal(f.button().disabled,true);
  assert.equal(f.calls.length,1);
  const next=f.replace();f.observe([record([osPanel])]);
  assert.equal(f.pending.length,2);
  f.pending[1].resolve(evidence("latest"));await flush();
  assert.match(next.textContent,/latest/);
});

test("replacing only the refresh button keeps one in-flight read and releases the live button",async()=>{
  const f=await fixture("os-evidence");
  f.map.set("kgwStartupOsRefresh",{disabled:false});
  f.observe([record([element("#kgwStartupOsRefresh")])]);
  assert.equal(f.button().disabled,true);
  f.handlers.click({target:{closest:()=>({id:"kgwStartupOsRefresh"})},preventDefault(){}});
  assert.equal(f.calls.length,1);
  f.pending[0].resolve(evidence("ready"));await flush();
  assert.equal(f.button().disabled,false);
  assert.match(f.original.textContent,/ready/);
});

const manual=f=>f.handlers.click({target:{closest:()=>({id:"kgwStartupOsRefresh"})},preventDefault(){}});
const view=f=>f.original.textContent+" "+f.original.title;
test("expired observation holds the slot until native completion and needs an explicit retry",async()=>{
  const f=await fixture("os-evidence");
  const [timer]=f.timers.values();
  assert.equal(timer?.ms,8000);
  f.advance(8000);timer.fn();await flush();
  assert.match(view(f),/timed out/i);
  assert.equal(f.button().disabled,true);
  manual(f);assert.equal(f.pending.length,1);
  f.pending[0].resolve(evidence("late-marker"));await flush();
  assert.doesNotMatch(view(f),/late-marker/);
  assert.equal(f.pending.length,1);
  assert.equal(f.button().disabled,false);
  manual(f);timer.fn();await flush();
  assert.equal(f.pending.length,2);
  f.pending[1].resolve(evidence("recovered"));await flush();
  assert.match(view(f),/recovered/);
  assert.equal(f.timers.size,0);
});

test("clock alone rejects the exact deadline, a backwards clock and a late rejection",async()=>{
  for(const elapsed of [8000,8001,-1,NaN]){
    const f=await fixture("os-evidence");
    f.advance(elapsed);
    f.pending[0].resolve(evidence("stale-clock"));await flush();
    assert.doesNotMatch(view(f),/stale-clock/);
    assert.match(view(f),/timed out/i);
    assert.equal(f.timers.size,0);
    assert.equal(f.button().disabled,false);
  }
  const f=await fixture("os-evidence");
  f.advance(8100);f.pending[0].reject(Error("stale-clock"));await flush();
  assert.match(view(f),/timed out/i);
  assert.doesNotMatch(view(f),/stale-clock/);
});

test("a response before the deadline remains usable and duplicate manual reads coalesce",async()=>{
  const f=await fixture("os-evidence");
  manual(f);manual(f);
  f.advance(7999);f.pending[0].resolve(evidence("on-time"));await flush();
  assert.match(view(f),/on-time/);
  assert.equal(f.calls.length,1);
  assert.equal(f.timers.size,0);
  assert.equal(f.button().disabled,false);
});

test("remount after expiry waits for the old read and accepts only a fresh reply",async()=>{
  const f=await fixture("os-evidence");
  f.advance(8100);
  const [deadline]=f.timers.values();
  assert.ok(deadline);deadline.fn();
  const next=f.replace();f.observe([record([osPanel],[osPanel])]);await flush();
  assert.equal(f.pending.length,1);
  assert.equal(f.button().disabled,true);
  f.pending[0].reject(Error("expired-detail"));await flush();
  assert.equal(f.pending.length,2);
  assert.doesNotMatch(next.textContent+next.title,/expired-detail/);
  f.pending[1].resolve(evidence("new-panel"));await flush();
  assert.match(next.textContent,/new-panel/);
  assert.equal(f.button().disabled,false);
  assert.equal(f.timers.size,0);
});

test("incomplete, duplicate or contradictory OS observations fail closed, including after locale changes",async()=>{
  const changes=[
    s=>s.runtime.pop(),
    s=>s.runtime[3]={...s.runtime[0]},
    s=>s.runtime[1].role="miner",
    s=>s.runtime[2].network="testnet13",
    s=>s.runtime[0].owned_worker="running=true;running=false",
    s=>s.runtime[0].observation_error="conflict",
    s=>s.services[0].state="other",
    s=>s.services[0].pid=123,
    s=>s.services[0].pid=-1,
    s=>s.services.pop(),
    s=>s.services[0].name=s.services[1].name,
    s=>s.login.state="RUNNING",
    s=>s.host="",
    s=>s.activation_available=true,
    s=>s.service_dispatch_available=true
  ];
  for(const change of changes){
    const f=await fixture("os-evidence");
    const s=evidence("invalid-marker");change(s);
    f.pending[0].resolve(s);await flush();
    f.events["kgw:language-applied"]();
    assert.doesNotMatch(view(f),/invalid-marker|Observed running|No running worker/i);
    assert.match(view(f),/unknown/i);
    assert.equal(f.button().disabled,false);
  }
});

test("read failures and incidental diagnostic fields are not copied into the panel or tooltip",async()=>{
  const f=await fixture("os-evidence");
  f.pending[0].reject(Error("private-marker"));await flush();
  f.events["kgw:language-applied"]();
  assert.doesNotMatch(view(f),/private-marker/);
  manual(f);
  const s=evidence("limited");
  s.login.detail="private-marker";
  s.services[0]={name:serviceNames[0],state:"RUNNING",pid:91,detail:"Windows exit code 8"};
  s.runtime[0].owned_worker="running=true";
  s.runtime[1].owned_worker=null;
  s.runtime[1].observation_error="private-marker";
  s.extra="private-marker";
  f.pending[1].resolve(s);await flush();
  f.events["kgw:language-applied"]();
  assert.match(view(f),/limited/);
  assert.match(view(f),/Owned worker reported running/);
  assert.match(view(f),/Windows exit code 8/);
  assert.match(view(f),/Unknown/i);
  assert.doesNotMatch(view(f),/private-marker/);
  assert.deepEqual(f.calls,Array(2).fill("kgw_startup_os_evidence_v1"));
});

const operatorRpc={mainnet:"127.0.0.1:16110",testnet10:"127.0.0.1:16210"};
const serviceRpc={mainnet:"127.0.0.1:36110",testnet10:"127.0.0.1:36210"};
const prefs=(rpc=operatorRpc)=>({...snapshot(),bridge_rpc:{...rpc}});
async function preferencePanel(key="bridge:mainnet",initial=prefs(),draft="127.0.0.1:16110",storage=null){
 const net=key.split(":")[1],handlers={},events={},requests=[],timers=new Map();
 let clock=100,seq=0;
 globalThis.performance={now:()=>clock};
 const note={textContent:""},status={textContent:""},row={querySelector:()=>note,title:""};
 const input={disabled:true,checked:false,dataset:{rc21StartupChoice:key},isConnected:true,
   matches:s=>s==="[data-rc21-startup-choice]",closest:s=>s==="[data-rc21-simple-row]"?row:null};
 const address={value:draft},mode={value:"external"};
 const refresh={disabled:true,textContent:"",closest:s=>s==="#kgwStartupRefreshStatus"?refresh:null,matches:()=>false};
 const nodes=new Map([["kgwStartupRefreshStatus",refresh],["bridge-"+net+"-nodeMode",mode],["bridge-"+net+"-kaspadAddress",address]]);
 globalThis.document={documentElement:{lang:"en"},visibilityState:"visible",getElementById:k=>nodes.get(k)??null,
   querySelector:()=>null,querySelectorAll:s=>s==="[data-rc21-startup-choice]"?[input]:s==="#kgwSimpleStartupStatus"?[status]:[],
   addEventListener(k,fn){handlers[k]=fn;}};
 globalThis.window={
   addEventListener(k,fn){events[k]=fn;},setTimeout(fn,ms){timers.set(++seq,{fn,ms});return seq;},clearTimeout(id){timers.delete(id);},
   localStorage:{getItem(){if(storage instanceof Error)throw storage;return storage;}},
   __TAURI__:{core:{invoke(name,args){return new Promise((resolve,reject)=>requests.push({name,args,resolve,reject}));}}}
 };
 globalThis.MutationObserver=class{constructor(fn){events.mutations=fn;}observe(){}};
 await import(new URL("src/tabs/settings/startup-simple-rc21.js#preferences="+(++version),frontend));
 const click=(target=input)=>handlers.click({target,preventDefault(){},stopImmediatePropagation(){}});
 const locale=async language=>{document.documentElement.lang=language;events["kgw:language-applied"]();await flush();};
 if(initial instanceof Error)requests[0].reject(initial);else requests[0].resolve(initial);
 await flush();
 return {input,status,note,row,mode,address,nodes,refresh,requests,timers,click,locale,events,handlers,
   joined:()=>[note.textContent,status.textContent,row.title].join(" "),advance:ms=>{clock+=ms;}};
}
const savedDraft=(mode="external",address="127.0.0.1:16110")=>JSON.stringify({
 "bridge-mainnet-nodeMode":{type:"value",value:mode},"bridge-mainnet-kaspadAddress":{type:"value",value:address}
});
test("bridge enable echoes only the exact network and installation RPC",async()=>{
 for(const profile of [operatorRpc,serviceRpc])for(const [net,rpc] of Object.entries(profile)){
   const f=await preferencePanel("bridge:"+net,prefs(profile),rpc);
   assert.equal(f.input.disabled,false);
   f.click();await flush();
   assert.equal(f.requests.length,2);
   assert.equal(f.requests[1].name,"kgw_startup_actual_set_v1");
   assert.deepEqual(f.requests[1].args,{key:"bridge:"+net,expected:false,enable:true,bridgeRpc:rpc});
 }
});
test("local aliases, wrong profiles, mismatched networks and bad ports never initiate a write",async()=>{
 for(const profile of [operatorRpc,serviceRpc])for(const [net,rpc] of Object.entries(profile)){
   for(const draft of [...Object.values(operatorRpc),...Object.values(serviceRpc),"localhost:16110","[::1]:16110","127.0.0.1:0","127.0.0.1:99999","127.999.1.1:16110","127.0.0.2:16110","127.0.0.1:16110/path","192.0.2.1:16110",""," "]){
     if(draft===rpc)continue;
     const f=await preferencePanel("bridge:"+net,prefs(profile),draft);
     f.click();await flush();
     assert.equal(f.requests.length,1,draft);
     assert.equal(f.input.disabled,true,draft);
   }
 }
});
test("missing native RPC cannot enable a bridge or disable unrelated controls",async()=>{
 const f=await preferencePanel("bridge:mainnet",snapshot());
 assert.equal(f.input.disabled,true);
 for(const key of ["gui","node:mainnet","node:testnet10"]){
    const other=await preferencePanel(key,snapshot());
    assert.equal(other.input.disabled,false);other.click();await flush();
    assert.deepEqual(other.requests[1].args,{key,expected:false,enable:true});
 }
});
test("only matching saved and live bridge settings may enable",async()=>{
 for(const stored of [savedDraft("external",operatorRpc.testnet10),savedDraft("external","192.0.2.3:16110"),savedDraft("inprocess"),"{",new Error("private marker"),JSON.stringify({"bridge-mainnet-nodeMode":{type:"value",value:"external"},"bridge-mainnet-kaspadAddress":{type:"flag",value:false}})]){
  const f=await preferencePanel("bridge:mainnet",prefs(),operatorRpc.mainnet,stored);
  assert.equal(f.input.disabled,true);f.click();await flush();assert.equal(f.requests.length,1);
 }
 const good=await preferencePanel("bridge:mainnet",prefs(),operatorRpc.mainnet,savedDraft());
 assert.equal(good.input.disabled,false);
});
test("a removed checkbox or changed draft invalidates a queued enable",async()=>{
 for(const change of [f=>f.input.isConnected=false,f=>f.address.value=operatorRpc.testnet10,f=>f.input.dataset.rc21StartupChoice="node:mainnet",f=>f.mode.value="inprocess"]){
  const f=await preferencePanel();f.click();change(f);await flush();
  assert.equal(f.requests.length,1);
 }
});
test("a held enabled choice can always request removal without an RPC",async()=>{
 const data=prefs({});Object.assign(data.choices[4],{enabled:true,available:true,reason:"unavailable",held_reason:"review"});
 const f=await preferencePanel("bridge:mainnet",data,"192.0.2.5:16110","broken");
 assert.equal(f.input.disabled,false);assert.equal(f.input.checked,true);
 f.click();await flush();assert.deepEqual(f.requests[1].args,{key:"bridge:mainnet",expected:true,enable:false});
});
test("unknown native details are not rendered or retained on a language change",async()=>{
 const data=prefs();
 Object.assign(data.choices[4],{available:false,reason:"unavailable",held_reason:"private-marker/path"});
 const f=await preferencePanel("bridge:mainnet",data);
 assert.doesNotMatch(f.joined(),/private-marker/);await f.locale("ar");assert.doesNotMatch(f.joined(),/private-marker/);
 assert.match(f.joined(),/[\u0600-\u06ff]/);
});
test("read errors and write failures never expose exception text in UI or console",async()=>{
 const warnings=[],old=console.warn;console.warn=(...args)=>warnings.push(args.join(" "));
 try{
  const f=await preferencePanel("gui",new Error("private-marker"));
  assert.doesNotMatch(f.joined(),/private-marker|could not save/i);
  assert.match(f.status.textContent,/read/i);assert.equal(f.input.disabled,true);
  f.click(f.refresh);await flush();f.requests[1].resolve(prefs());await flush();
  f.click();await flush();f.requests[2].reject(new Error("private-marker"));await flush();
  assert.equal(f.requests[3].name,"kgw_startup_actual_status_v1");f.requests[3].resolve(prefs());await flush();
  assert.doesNotMatch(warnings.join(" ")+f.joined(),/private-marker/);
  assert.match(f.status.textContent,/not confirmed/i);
  assert.equal(f.requests.filter(x=>x.name.endsWith("_set_v1")).length,1);
 }finally{console.warn=old;}
});
test("timeout re-translates both ways, preserves native ownership and clears the old checkmark",async()=>{
 const data=prefs();Object.assign(data.choices[0],{enabled:true,reason:"enabled"});
 const f=await preferencePanel("gui",data);
 f.click();await flush();const timer=[...f.timers.values()][0];assert.equal(timer.ms,30000);
 f.advance(30000);timer.fn();await flush();
 assert.equal(f.input.checked,false);assert.equal(f.input.indeterminate,true);assert.equal(f.refresh.disabled,true);
 assert.match(f.status.textContent,/timed out/i);
 await f.locale("ar-SA");assert.match(f.status.textContent,/[\u0600-\u06ff]/);assert.doesNotMatch(f.joined(),/timed out/i);
 await f.locale("en");assert.match(f.status.textContent,/timed out/i);
 f.requests[1].resolve(prefs());await flush();assert.equal(f.input.indeterminate,true);assert.equal(f.requests.length,2);
 assert.equal(f.refresh.disabled,false);assert.equal(f.timers.size,0);
});
test("ambiguous disabled readback after a removal is not proof of success",async()=>{
 const data=prefs();Object.assign(data.choices[0],{enabled:true,reason:"enabled"});
 const f=await preferencePanel("gui",data);f.click();await flush();
 const stale=prefs();Object.assign(stale.choices[0],{available:false,reason:"unavailable",held_reason:"review"});
 f.requests[1].resolve(stale);await flush();
 assert.equal(f.requests.length,3);assert.equal(f.requests[2].name,"kgw_startup_actual_status_v1");
 f.requests[2].resolve(stale);await flush();
 assert.match(f.status.textContent,/not confirmed/i);assert.equal(f.requests.length,3);
});
