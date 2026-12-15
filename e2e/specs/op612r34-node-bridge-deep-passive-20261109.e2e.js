// OP612R34: real native Tauri Node & Bridge network UI, without touching runtime start/stop.
import assert from "node:assert/strict";
import path from "node:path";
import { writeFile } from "node:fs/promises";
import { openNodeSettings,openBridgeSettings } from "../helpers/tauri-app.mjs";
const ROOT=process.env.KASPA_GATEWAY_DATA_DIR;
const PROOF={networkPanels:[],navigation:[],created:new Date().toISOString()};
async function state(kind,network) {
  return await browser.execute((kind,net)=>{
    const root=document.getElementById(kind==="node"?"kaspa-node":"kaspa-bridge");
    const prefix=kind==="node"?"kgw-node":"kgw-bridge";
    const nav=root?.querySelector('[data-testid="'+prefix+'-network-'+net+'"]');
    const active=root?.querySelector('[data-net][aria-selected="true"]');
    const settings=root?.querySelector('[data-testid="'+prefix+'-settings-'+net+'"]');
    const panel=root?.querySelector('[data-testid="'+prefix+'-panel-'+net+'"]');
    const controls=panel?Array.from(panel.querySelectorAll("input,select,textarea")).map(x=>({
      id:x.getAttribute("data-testid")||x.id||"",
      disabled:Boolean(x.disabled),readonly:Boolean(x.readOnly),
      value:String(x.value||"").slice(0,100)})):[];
    const hostControls=controls.filter(x=>/listenHost|rpcListenHost|kaspadAddress|stratumPort|promPort/i.test(x.id));
    return {kind,network:net,active:active?.getAttribute("data-net"),
      selected:nav?.getAttribute("aria-selected"),settings:!!settings,panel:!!panel,
      hidden:panel?.hidden,controls:controls.length,hostControls,
      rootVisible:!!(root?.getClientRects().length),
      scrollWidth:root?.scrollWidth||0,clientWidth:root?.clientWidth||0};
  },kind,network);
}
describe("OP612R34 independent Node and Bridge GUI passive deep matrix",function(){
 this.timeout(5*60*1000);
 before(async()=>{
   assert.equal(path.basename(ROOT),"OP612R13_ISOLATED_DATA_ROOT");
   assert.match(process.env.KGW_OP612R13_HTTP_URL,/^http:\/\/127\.0\.0\.1:\d{1,5}$/);
   await browser.waitUntil(()=>browser.execute(()=>typeof window.kgwOpenTab==="function"),
      {timeout:35000,interval:200});
 });
 after(async()=>{
   await writeFile(path.join(process.env.KGW_ZERO_TOUCH_ARTIFACT_DIR,"op612r34-node-bridge-passive-proof.json"),
     JSON.stringify(PROOF,null,2),"utf8");
 });
 for(const network of ["mainnet","testnet10","testnet13"]){
   it("node "+network+" network settings reachable without starting runtime",async()=>{
     await openNodeSettings(network);
     const x=await state("node",network);
     assert.equal(x.active,network,JSON.stringify(x));
     assert.equal(x.selected,"true",JSON.stringify(x));
     assert.equal(x.settings,true,JSON.stringify(x));
     assert.equal(x.panel,true,JSON.stringify(x));
     assert.equal(x.rootVisible,true,JSON.stringify(x));
     assert.ok(x.controls>=2,JSON.stringify(x));
     PROOF.networkPanels.push(x);
   });
 }
 for(const network of ["mainnet","testnet10","testnet13"]){
   it("bridge "+network+" settings reachable without starting owner or listeners",async()=>{
     await openBridgeSettings(network);
     const x=await state("bridge",network);
     assert.equal(x.active,network,JSON.stringify(x));
     assert.equal(x.selected,"true",JSON.stringify(x));
     assert.equal(x.settings,true,JSON.stringify(x));
     assert.equal(x.panel,true,JSON.stringify(x));
     assert.equal(x.rootVisible,true,JSON.stringify(x));
     assert.ok(x.controls>=2,JSON.stringify(x));
     PROOF.networkPanels.push(x);
   });
 }
 it("60 alternating Explorer/Node/Bridge navigations preserve active tab identity",async()=>{
   for(let i=0;i<60;i++){
     const id=["explorer","kaspa-node","kaspa-bridge"][i%3];
     const value=await browser.executeAsync((name,done)=>{
       Promise.resolve(window.kgwOpenTab(name)).then(()=>done({
         ok:true,active:document.querySelector("[data-tab].active")?.getAttribute("data-tab"),
         visible:!!document.getElementById(name)?.getClientRects().length
       }),error=>done({ok:false,error:String(error)}));
     },id);
     assert.equal(value.ok,true,JSON.stringify(value));
     assert.equal(value.active,id,JSON.stringify(value));
     assert.equal(value.visible,true,JSON.stringify(value));
     if(i%10===0)PROOF.navigation.push({i,id,active:value.active});
   }
   PROOF.navigation.push({total:60,status:"PASS"});
 });
 it("node and bridge settings survive repeated reopen and contain usable listener fields",async()=>{
   for(let i=0;i<12;i++){
     const which=i%2===0?"node":"bridge";
     if(which==="node")await openNodeSettings("mainnet");
     else await openBridgeSettings("mainnet");
     const v=await state(which,"mainnet");
     assert.equal(v.active,"mainnet");
     assert.equal(v.panel,true);
     assert.ok(v.controls>=2,JSON.stringify(v));
   }
 });
 it("snapshot 150 percent scaling for Node and Bridge while preserving true active tabs",async()=>{
   try{
     const results=[];
     for(const kind of ["node","bridge"]){
       if(kind==="node")await openNodeSettings("mainnet");
       else await openBridgeSettings("mainnet");
       const x=await browser.execute(which=>{
         const previous=document.body.style.zoom;
         document.body.style.zoom="150%";
         const panel=document.getElementById(which==="node"?"kaspa-node":"kaspa-bridge");
         const snapshot={active:document.querySelector("[data-tab].active")?.getAttribute("data-tab"),
           rootWidth:panel?.getBoundingClientRect().width,
           viewportWidth:window.innerWidth,
           documentScrollWidth:document.documentElement.scrollWidth,
           scrollWidth:panel?.scrollWidth,clientWidth:panel?.clientWidth};
         document.body.style.zoom=previous;
         return snapshot;
       },kind);
       assert.equal(x.active,kind==="node"?"kaspa-node":"kaspa-bridge");
       assert.ok(x.rootWidth>0&&x.viewportWidth>0);
       results.push({kind,...x});
     }
     PROOF.scale150=results;
   }finally{
     await browser.execute(()=>{document.body.style.zoom="";});
   }
 });
});
