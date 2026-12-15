import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { pathToFileURL } from "node:url";
import { join } from "node:path";

const dir = process.argv[2];
const wasm = await import(pathToFileURL(join(dir, "kgw_frontend_wasm.js")).href);
wasm.initSync({module: await readFile(join(dir,"kgw_frontend_wasm_bg.wasm"))});
globalThis.window=globalThis;
globalThis.fetch=()=>{throw new Error("Network forbidden in restore fixture")};
const ids=["settingsDbRefresh","settingsDbCompact","settingsDbClearCaches","settingsDbBackup","settingsDbRestore","settingsDbDelete"];
const deferred=()=>{let resolve; const promise=new Promise(r=>resolve=r);return {promise,resolve}};
const settle=async()=>{for(let i=0;i<4;i++) await new Promise(r=>setImmediate(r));};
const good={ok:true,backup_path:"fixture/OLD",rows:[],message:"Restored verified OLD"};
const restored=[{name:"RESTORED OLD",address:"kaspatest:fixture-old"}];
const trace="kgw_frontend_button_trace_v1";
const restoreCommand="kgw_settings_database_restore_latest";
let count=0;
const test=async(name,run)=>{await run();console.log("PASS "+name);count++};
function fixture(mode="happy"){
  const events=[], calls=[], listeners=new Map(), nodes=new Map();
  let connectedDialog=null, focused="", restorePending=deferred(), readPending=deferred();
  class Element{
    constructor(tag="div",id=""){
      this.tagName=tag;this.id=id;this.children=[];this.parent=null;this.dataset={};this.style={};this.attributes={};this.disabled=false;this.open=false;this.returnValue="";this.value="";this.handlers=new Map();this._text="";
      const classes=new Set();
      this.classList={contains:n=>classes.has(n),add:(...a)=>a.forEach(n=>classes.add(n)),remove:(...a)=>a.forEach(n=>classes.delete(n)),toggle:(n,v)=>{const on=v??!classes.has(n);on?classes.add(n):classes.delete(n);return on}};
    }
    set textContent(v){this._text=String(v);if(this.id==="settingsRestoreStatus")events.push("status:"+this._text)}
    get textContent(){return this._text+this.children.map(c=>c.textContent).join("")}
    set innerHTML(v){this._text=String(v);this.children=[]}
    get innerHTML(){return this.textContent}
    get isConnected(){return !!this.parent}
    appendChild(n){n.parent=this;this.children.push(n);if(n.tagName==="dialog")connectedDialog=n;if(this.id==="settingsAddressRows")events.push("address rows");return n}
    remove(){if(this.parent)this.parent.children=this.parent.children.filter(n=>n!==this);this.parent=null;if(connectedDialog===this)connectedDialog=null}
    setAttribute(k,v){this.attributes[k]=String(v)}
    removeAttribute(k){delete this.attributes[k]}
    addEventListener(k,fn){this.handlers.set(k,fn)}
    removeEventListener(k,fn){if(this.handlers.get(k)===fn)this.handlers.delete(k)}
    focus(){focused=this.id}
    showModal(){if(mode==="modal-fail")throw new Error("fixture modal failure");this.open=true}
    close(value){this.returnValue=value;this.open=false;this.handlers.get("close")?.({target:this})}
    closest(selector){return selector.split(",").includes("#"+this.id)?this:null}
    querySelectorAll(){return this.children}
  }
  for(const id of [...ids,"settingsDatabaseRows","settingsRestoreStatus","settingsAddressRows","settingsAddressName","settingsAddressValue","settingsAddressLastUpdated","settingsAddressExplorer"])nodes.set(id,new Element("div",id));
  nodes.get("settingsDbDelete").disabled=true;
  nodes.get("settingsAddressName").value="before";
  nodes.get("settingsAddressValue").value="before";
  const body=new Element("body");
  const find=(el,id)=>el.id===id?el:el.children.map(c=>find(c,id)).find(Boolean);
  const doc={body,documentElement:{dir:"rtl",lang:"ar"},
    getElementById:id=>(mode==="render-error"&&id==="settingsAddressRows")?null:(nodes.get(id)??find(body,id)??null),
    querySelector:s=>s.startsWith("#")?nodes.get(s.slice(1))??null:null,
    querySelectorAll:s=>s===ids.map(id=>"#"+id).join(",")?ids.map(id=>nodes.get(id)):[],
    createElement:tag=>new Element(tag),
    addEventListener:(k,fn)=>{if(!listeners.has(k))listeners.set(k,[]);listeners.get(k).push(fn)}
  };
  globalThis.document=doc;
  delete globalThis.__kgwSettingsDbMaintenanceActionsInstalled;
  delete globalThis.__kgwSettingsDbRowSelectionInstalled;
  delete globalThis.__TAURI_INVOKE__;
  if(mode==="missing-invoke")delete globalThis.__TAURI__;
  else globalThis.__TAURI__={core:{invoke:async(command)=>{
    if(command===trace)return {};
    calls.push(command);
    if(command===restoreCommand){
      if(mode==="happy")return restorePending.promise;
      if(mode==="native-error")throw new Error("target changed; current data preserved");
      if(mode==="ok-false")return {...good,ok:false};
      if(mode==="missing-target")return {...good,backup_path:null};
      if(mode==="bad-rows")return {...good,rows:{}};
      return good;
    }
    if(command==="get_all_addresses"){
      if(mode==="happy")return readPending.promise;
      if(mode==="read-error")throw new Error("fresh read failed");
      if(mode==="invalid-address-result")return {};
      return restored;
    }
    throw new Error("Unexpected fixture invoke "+command);
  }}};
  wasm.settingsDatabaseInstallMaintenance();
  wasm.settingsDatabaseInstallMaintenance(); // installer must be idempotent
  assert.equal(listeners.get("click").length,2);
  const click=()=>{
    const target=nodes.get("settingsDbRestore");
    const ev={target,isTrusted:false,preventDefault(){},stopImmediatePropagation(){}};
    for(const fn of listeners.get("click"))fn(ev);
  };
  const status=()=>nodes.get("settingsRestoreStatus").dataset.state;
  const controls=()=>ids.map(id=>nodes.get(id).disabled);
  const before=[false,false,false,false,false,true];
  const open=async()=>{click();await settle();};
  const consent=async(value)=>{assert.ok(connectedDialog,"confirmation not rendered");connectedDialog.close(value);await settle()};
  return {nodes,doc,events,calls,click,status,controls,before,open,consent,restorePending,readPending,
    dialog:()=>connectedDialog,focus:()=>focused};
}
await test("actual installed Restore handler: consent, single flight, ordered success",async()=>{
  const x=fixture();
  const oldEpoch=wasm.settingsAddressesRestoreEpoch();
  await x.open();
  assert.equal(x.calls.length,0);assert.ok(x.controls().every(Boolean));
  assert.equal(x.dialog()?.id,"kgwDbRestoreConfirm");assert.equal(x.dialog()?.returnValue,"cancel");
  assert.equal(x.dialog()?.dir,"rtl");assert.equal(x.focus(),"kgwDbRestoreCancel");
  x.click();await settle();assert.equal(x.calls.length,0);
  await x.consent("restore");
  assert.deepEqual(x.calls,[restoreCommand]);assert.equal(x.status(),"running");
  x.click();await settle();assert.deepEqual(x.calls,[restoreCommand]);
  x.restorePending.resolve(good);await settle();
  assert.deepEqual(x.calls,[restoreCommand,"get_all_addresses"]);assert.equal(x.status(),"running");
  assert.ok(x.controls().every(Boolean));
  x.readPending.resolve(restored);await settle();
  assert.equal(x.status(),"success");assert.deepEqual(x.controls(),x.before);
  assert.equal(x.dialog(),null);assert.ok(x.nodes.get("settingsAddressRows").textContent.includes("RESTORED OLD"));
  assert.equal(x.nodes.get("settingsAddressName").value,"");
  assert.ok(x.events.indexOf("address rows")<x.events.indexOf("status:Restored verified OLD"));
  assert.ok(x.events.indexOf("address rows")>=0);
  const stale=await wasm.settingsAddressesRenderRows([{name:"STALE",address:"kaspatest:fixture-stale"}],{localOnly:true,restoreEpoch:Number(oldEpoch)});
  assert.equal(stale,false);assert.ok(x.nodes.get("settingsAddressRows").textContent.includes("RESTORED OLD"));
  assert.ok(!x.nodes.get("settingsAddressRows").textContent.includes("STALE"));
  await x.open();assert.ok(x.dialog(),"restore lock not released");await x.consent("cancel");
});
for(const mode of ["native-error","ok-false","missing-target","bad-rows","read-error","render-error","missing-invoke","invalid-address-result"]){
  await test("fail closed "+mode,async()=>{
    const x=fixture(mode);await x.open();assert.deepEqual(x.calls,[]);
    await x.consent("restore");assert.equal(x.status(),"error");
    assert.equal(x.nodes.get("settingsRestoreStatus").attributes.role,"alert");
    assert.deepEqual(x.controls(),x.before);assert.equal(x.dialog(),null);
    assert.ok(!x.events.includes("status:Restored verified OLD"));
    const count=x.calls.length;await x.open();assert.ok(x.dialog(),"restore lock not released");await x.consent("cancel");assert.equal(x.calls.length,count);
  });
}
for(const value of ["cancel","","clear","RESTORE"]){
  await test("no restore on confirmation "+JSON.stringify(value),async()=>{
    const x=fixture();await x.open();await x.consent(value);
    assert.equal(x.status(),"cancelled");assert.deepEqual(x.calls,[]);assert.deepEqual(x.controls(),x.before);assert.equal(x.dialog(),null);
  });
}
await test("modal unavailable fails closed without database invocation",async()=>{
  const x=fixture("modal-fail");await x.open();assert.equal(x.status(),"cancelled");assert.deepEqual(x.calls,[]);assert.deepEqual(x.controls(),x.before);assert.equal(x.dialog(),null);
});
console.log("RESTORE_WASM_REGRESSION_TOTAL="+count);