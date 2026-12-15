// OP612R34 genuine Tauri GUI: node/bridge three-network read-only validation.
// Explicitly NO starts, stops, config saves, remote controls, or production ports.
import assert from "node:assert/strict";
import {writeFile} from "node:fs/promises";
import path from "node:path";
const networks=["mainnet","testnet10","testnet13"];
const out={started:new Date().toISOString(),checks:[],scope:"isolated GUI read-only"};
const ROOT=process.env.KASPA_GATEWAY_DATA_DIR;
async function goto(tab){
 const s=await browser.executeAsync(async(t,done)=>{
  try{await window.kgwOpenTab(t);done(true);}catch(e){done(String(e));}
 },tab);
 assert.equal(s,true,tab+" failed open");
 await browser.waitUntil(()=>browser.execute(t=>
    document.querySelector("[data-tab].active")?.getAttribute("data-tab")===t,tab),
    {timeout:16000,interval:150,timeoutMsg:"tab not active "+tab});
}
async function clickNetwork(prefix,net){
 const info=await browser.execute((kind,network)=>{
  const tabs=[...document.querySelectorAll('[data-testid^="kgw-'+kind+'-network-"]')];
  const button=document.querySelector('[data-testid="kgw-'+kind+'-network-'+network+'"]');
  if(!button)return {error:"network button missing",tabs:tabs.length};
  button.click();
  const selected=[...document.querySelectorAll('[data-testid^="kgw-'+kind+'-network-"]')]
    .filter(x=>x.getAttribute("aria-selected")==="true")
    .map(x=>x.getAttribute("data-net"));
  const panel=document.querySelector('[data-testid="kgw-'+kind+'-panel-'+network+'"]');
  const controls=[...document.querySelectorAll('[data-testid^="kgw-'+kind+'-"]')];
  return {tabs:tabs.length,selected,hasPanel:!!panel,fieldCount:controls.length,
    hasSettings:!!document.querySelector('[data-testid="kgw-'+kind+'-settings-'+network+'"]'),
    hasStart:!!document.querySelector('[data-testid="kgw-'+kind+'-start-'+network+'"]'),
    hasStop:!!document.querySelector('[data-testid="kgw-'+kind+'-stop-'+network+'"]')};
 },prefix,net);
 assert.ok(!info.error,JSON.stringify(info));
 assert.equal(info.tabs,3,JSON.stringify(info));
 assert.deepEqual(info.selected,[net],JSON.stringify(info));
 assert.equal(info.hasPanel,true,JSON.stringify(info));
 assert.equal(info.hasSettings,true,JSON.stringify(info));
 assert.ok(info.fieldCount>5,JSON.stringify(info));
 out.checks.push({type:"network_select",prefix,net,...info});
 return info;
}
describe("OP612R34 three-network Node+Bridge GUI passive matrix",function(){
 this.timeout(4*60*1000);
 before(async()=>{
  assert.equal(path.basename(ROOT),"OP612R13_ISOLATED_DATA_ROOT");
  assert.match(process.env.KGW_OP612R13_HTTP_URL,/^http:\/\/127\.0\.0\.1:\d{1,5}$/);
  await browser.waitUntil(()=>browser.execute(()=>typeof window.kgwOpenTab==="function"
    && typeof window.__TAURI__?.core?.invoke==="function"),{timeout:35000});
 });
 after(async()=>{
  out.finished=new Date().toISOString();
  await writeFile(path.join(process.env.KGW_ZERO_TOUCH_ARTIFACT_DIR,"op612r34-gui-proof.json"),
    JSON.stringify(out,null,2),"utf8");
 });
 for(const kind of ["node","bridge"]){
  it("has three distinct "+kind+" networks and consistent selected panes",async()=>{
   await goto(kind==="node"?"kaspa-node":"kaspa-bridge");
   for(const net of networks)await clickNetwork(kind,net);
  });
  it("opens "+kind+" settings for each network without saving or starting",async()=>{
   await goto(kind==="node"?"kaspa-node":"kaspa-bridge");
   for(const net of networks){
    await clickNetwork(kind,net);
    const result=await browser.execute((k,n)=>{
     const settings=document.querySelector('[data-testid="kgw-'+k+'-settings-'+n+'"]');
     if(!settings)return {ok:false,reason:"missing settings"};
     settings.click();
     const panel=document.querySelector('[data-testid="kgw-'+k+'-panel-'+n+'"]');
     return {ok:!!panel && !panel.hidden,
       fields:[...panel.querySelectorAll("input,select")].length,
       start:!!panel.querySelector('[data-testid="kgw-'+k+'-start-'+n+'"]'),
       stop:!!panel.querySelector('[data-testid="kgw-'+k+'-stop-'+n+'"]')};
    },kind,net);
    assert.equal(result.ok,true,JSON.stringify(result));
    assert.ok(result.fields>=1,JSON.stringify(result));
    out.checks.push({type:"settings_readonly",kind,net,...result});
   }
  });
 }
 it("60 alternating tabs with bounded DOM and no loss of responsiveness",async()=>{
  const t0=Date.now();
  const tabs=["explorer","kaspa-node","kaspa-bridge"];
  for(let i=0;i<60;i++){
   const target=tabs[i%3];
   await goto(target);
   if(i%15===0){
    const state=await browser.execute(()=>{
     const active=document.querySelector("[data-tab].active")?.getAttribute("data-tab");
     const node=document.querySelectorAll('[data-testid^="kgw-node-network-"]').length;
     const bridge=document.querySelectorAll('[data-testid^="kgw-bridge-network-"]').length;
     return {active,node,bridge,ready:document.readyState};
    });
    assert.equal(state.active,target);
    assert.ok(state.node<=3&&state.bridge<=3,"tabs leaked duplicate networks");
    out.checks.push({type:"tab_transition_probe",step:i,state});
   }
  }
  assert.ok(Date.now()-t0<160000,"excessive 60-tab latency");
  out.checks.push({type:"60_tab_switches",elapsedMs:Date.now()-t0});
 });
 it("read-only runtime owner status responds without lifecycle changes",async()=>{
  await goto("kaspa-node");
  const results=[];
  for(const role of ["node","bridge"]){
   const r=await browser.executeAsync(async(kind,done)=>{
    try{
     const value=await window.__TAURI__.core.invoke("kgw_runtime_owner_status_v1",
       {network:"mainnet",runtimeRole:kind});
     done({ok:true,type:typeof value,text:String(value).slice(0,350)});
    }catch(e){done({ok:false,error:String(e).slice(0,350)});}
   },role);
   assert.equal(r.ok,true,JSON.stringify(r));
   assert.equal(r.type,"string",JSON.stringify(r));
   results.push({role,...r});
  }
  out.checks.push({type:"read_only_runtime_owner_status",results});
 });
});
