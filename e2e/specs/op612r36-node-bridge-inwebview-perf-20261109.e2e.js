// OP612R36 genuine Tauri GUI: node/bridge three-network read-only validation.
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
describe("OP612R36 three-network Node+Bridge GUI passive matrix",function(){
 this.timeout(4*60*1000);
 before(async()=>{
  assert.equal(path.basename(ROOT),"OP612R13_ISOLATED_DATA_ROOT");
  assert.match(process.env.KGW_OP612R13_HTTP_URL,/^http:\/\/127\.0\.0\.1:\d{1,5}$/);
  await browser.waitUntil(()=>browser.execute(()=>typeof window.kgwOpenTab==="function"
    && typeof window.__TAURI__?.core?.invoke==="function"),{timeout:35000});
 });
 after(async()=>{
  out.finished=new Date().toISOString();
  await writeFile(path.join(process.env.KGW_ZERO_TOUCH_ARTIFACT_DIR,"op612r36-gui-proof.json"),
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
 it("60 in-WebView tab transitions prove actual app responsiveness without WebDriver roundtrips",async()=>{
  await browser.setTimeout({script:260000});
  const result=await browser.executeAsync(async(done)=>{
    try {
      const tabs=["explorer","kaspa-node","kaspa-bridge"];
      const timings=[];
      let maxNodeTabs=0,maxBridgeTabs=0;
      const started=performance.now();
      for(let i=0;i<60;i++){
        const tab=tabs[i%3];
        const begin=performance.now();
        await window.kgwOpenTab(tab);
        await new Promise(resolve=>requestAnimationFrame(()=>resolve()));
        const active=document.querySelector("[data-tab].active")?.getAttribute("data-tab");
        if(active!==tab)throw new Error("TAB_MISMATCH "+i+" expected="+tab+" actual="+active);
        const nodeCount=document.querySelectorAll('[data-testid^="kgw-node-network-"]').length;
        const bridgeCount=document.querySelectorAll('[data-testid^="kgw-bridge-network-"]').length;
        maxNodeTabs=Math.max(maxNodeTabs,nodeCount);
        maxBridgeTabs=Math.max(maxBridgeTabs,bridgeCount);
        if(nodeCount>3||bridgeCount>3)throw new Error("DUPLICATE_NETWORK_TABS "+i);
        timings.push(performance.now()-begin);
      }
      const sorted=[...timings].sort((a,b)=>a-b);
      const p95=sorted[Math.floor((sorted.length-1)*0.95)];
      done({ok:true,count:timings.length,totalMs:performance.now()-started,
        p95Ms:p95,maxMs:sorted.at(-1),minMs:sorted[0],
        timings,maxNodeTabs,maxBridgeTabs});
    }catch(err){done({ok:false,error:String(err?.stack||err)});}
  });
  assert.equal(result.ok,true,JSON.stringify(result).slice(0,1600));
  assert.equal(result.count,60);
  assert.ok(result.p95Ms<6000,"actual WebView p95 tab switch > 6s; inspect "+JSON.stringify(result));
  assert.ok(result.maxMs<15000,"actual WebView single tab switch >15s");
  out.checks.push({type:"60_tab_switches",...result});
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
