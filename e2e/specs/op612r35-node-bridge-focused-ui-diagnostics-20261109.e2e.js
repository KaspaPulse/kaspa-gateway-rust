// R35 focus: isolate any Node/Bridge UI hang within bounded per-step deadlines.
import assert from "node:assert/strict";
import {writeFile} from "node:fs/promises";
import path from "node:path";
const ROOT=process.env.KASPA_GATEWAY_DATA_DIR;
const PROOF={steps:[],started:new Date().toISOString()};
async function snapshot(step,data) {
 PROOF.steps.push({step,time:new Date().toISOString(),...data});
 console.log("OP612R35_STEP",step,JSON.stringify(data));
}
async function openTab(name) {
 const result=await browser.executeAsync((wanted,done)=>{
  let finished=false;
  const timer=setTimeout(()=>{if(!finished){finished=true;done({ok:false,reason:"tab promise exceeded 8 seconds"});}},8000);
  try{
   Promise.resolve(window.kgwOpenTab(wanted)).then(()=>{
    if(!finished){finished=true;clearTimeout(timer);done({ok:true,active:document.querySelector("[data-tab].active")?.getAttribute("data-tab")});}
   },error=>{
    if(!finished){finished=true;clearTimeout(timer);done({ok:false,reason:String(error)});}
   });
  }catch(error){if(!finished){finished=true;clearTimeout(timer);done({ok:false,reason:String(error)});}}
 },name);
 assert.equal(result.ok,true,"Tab "+name+": "+JSON.stringify(result));
 assert.equal(result.active,name,"Tab "+name+" wrong active "+JSON.stringify(result));
 await snapshot("tab_open_"+name,{ok:true});
}
async function selectNetwork(kind,network) {
 const target="kgw-"+kind+"-network-"+network;
 const clicked=await browser.execute(testid=>{
  const el=document.querySelector('[data-testid="'+testid+'"]');
  if(!el) return {ok:false,why:"missing"};
  if(el.disabled)return {ok:false,why:"disabled"};
  el.click();return {ok:true};
 },target);
 assert.equal(clicked.ok,true,JSON.stringify({target,clicked}));
 await browser.waitUntil(()=>browser.execute((kind,network)=>{
  const root=document.getElementById(kind==="node"?"kaspa-node":"kaspa-bridge");
  const active=root?.querySelector('[data-net][aria-selected="true"]');
  return active?.getAttribute("data-net")===network;
 },kind,network),{timeout:12000,interval:250,timeoutMsg:"Network selector did not activate "+target});
 await snapshot("network_"+target,{ok:true});
}
async function inspectSettings(kind,network) {
 const testid="kgw-"+kind+"-settings-"+network;
 await browser.waitUntil(()=>browser.execute(id=>Boolean(document.querySelector('[data-testid="'+id+'"]')),testid),
   {timeout:12000,interval:300,timeoutMsg:"Settings button absent: "+testid});
 const click=await browser.execute(id=>{
  const e=document.querySelector('[data-testid="'+id+'"]');
  if(!e||e.disabled)return {ok:false,disabled:Boolean(e?.disabled)};
  e.click();return {ok:true};
 },testid);
 assert.equal(click.ok,true,"Settings button inactive: "+JSON.stringify({testid,click}));
 await browser.waitUntil(()=>browser.execute((kind,network)=>{
  const panel=document.querySelector('[data-testid="kgw-'+kind+'-panel-'+network+'"]');
  return Boolean(panel && panel.querySelectorAll("input,select,textarea").length>=2);
 },kind,network),{timeout:12000,interval:250,timeoutMsg:"Settings panel missing fields "+testid});
 const controls=await browser.execute((kind,network)=>{
  const p=document.querySelector('[data-testid="kgw-'+kind+'-panel-'+network+'"]');
  return [...p.querySelectorAll("input,select,textarea")].map(x=>x.getAttribute("data-testid")||x.id).slice(0,25);
 },kind,network);
 await snapshot("settings_"+testid,{ok:true,controls});
}
describe("OP612R35 focused Node/Bridge GUI hang localization",function(){
 this.timeout(90*1000);
 before(async()=>{
  assert.equal(path.basename(ROOT),"OP612R13_ISOLATED_DATA_ROOT");
  await browser.waitUntil(()=>browser.execute(()=>typeof window.kgwOpenTab==="function"),{timeout:15000,interval:100});
 });
 after(async()=>{
  await writeFile(path.join(process.env.KGW_ZERO_TOUCH_ARTIFACT_DIR,"op612r35-steps.json"),
    JSON.stringify(PROOF,null,2),"utf8");
 });
 for(const kind of ["node","bridge"]){
  for(const network of ["mainnet","testnet10","testnet13"]){
   it(kind+" "+network+" tab, selector and settings",async()=>{
    await openTab(kind==="node"?"kaspa-node":"kaspa-bridge");
    await selectNetwork(kind,network);
    await inspectSettings(kind,network);
   });
  }
 }
 it("12 alternating three-tab transitions stay bounded",async()=>{
  for(let i=0;i<12;i++){
   await openTab(["explorer","kaspa-node","kaspa-bridge"][i%3]);
  }
  await snapshot("tab_transitions_12",{ok:true});
 });
});
