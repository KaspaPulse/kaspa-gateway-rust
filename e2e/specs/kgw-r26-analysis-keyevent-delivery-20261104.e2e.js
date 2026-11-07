import assert from "node:assert/strict";
import path from "node:path";
import { artifactRoot,ensureDir,writeJson } from "../helpers/paths.mjs";

describe("R26 Analysis keyboard event delivery diagnostic on real Tauri WebDriver",function(){
  this.timeout(120000);
  it("records real key event delivery without changing select values programmatically",async()=>{
    assert.ok(process.env.KASPA_GATEWAY_DATA_DIR?.endsWith("runtime-e2e-analysis-keyevent-port45455-20261104"));
    await ensureDir(artifactRoot);
    const proof={gate:"R26_ANALYSIS_KEYEVENT_DELIVERY_ONLY",cpu:false,node:false,initial:null,final:null,events:[]};
    try{
      await browser.waitUntil(async()=>browser.execute(()=>typeof window.kgwOpenTab==="function"),{timeout:25000});
      await browser.execute(()=>{
        const a=window.kgwShellDisplayPreferencesR71;
        const b=window.kgwShellApplyDisplayPreferencesDirectR73;
        if(a&&b&&typeof a.read==="function"){
          const prefs=a.read();
          b({...prefs,tabs:[...new Set([...(prefs.tabs||[]),"analysis"])]},"r26-keydelivery");
        }
      });
      await (await browser.$('[data-tab="analysis"]')).click();
      await browser.waitUntil(async()=>browser.execute(()=>document.querySelector("#analysisTimeRange")?.getClientRects().length>0),{timeout:20000});
      await browser.execute(()=>{
        const s=document.querySelector("#analysisTimeRange");
        window.__KGW_R26_KEY_DELIVERY=[];
        for(const name of ["keydown","keyup","change","input"]){
          s.addEventListener(name,e=>{
            window.__KGW_R26_KEY_DELIVERY.push({type:e.type,key:e.key||null,trusted:e.isTrusted,value:s.value,
              index:s.selectedIndex,defaultPrevented:e.defaultPrevented});
          },true);
        }
      });
      const sel=await browser.$("#analysisTimeRange");
      await sel.click();
      proof.initial=await browser.execute(()=>({value:document.querySelector("#analysisTimeRange").value,focus:document.activeElement?.id}));
      for(const key of ["End","ArrowUp","Enter"]){await browser.keys([key]);}
      proof.final=await browser.execute(()=>({value:document.querySelector("#analysisTimeRange").value,
        index:document.querySelector("#analysisTimeRange").selectedIndex,focus:document.activeElement?.id}));
      proof.events=await browser.execute(()=>window.__KGW_R26_KEY_DELIVERY.slice(0,80));
      proof.keyboardEventsObserved=proof.events.filter(e=>e.type==="keydown").length;
      proof.outcome="DIAGNOSTIC_ONLY_NOT_NATIVE_90D_ACCEPTANCE";
      assert.equal(proof.initial.focus,"analysisTimeRange");
      assert.ok(Array.isArray(proof.events));
    } finally{
      proof.finished=new Date().toISOString();
      console.log("R26_ANALYSIS_KEY_DELIVERY_DIAGNOSTIC="+JSON.stringify(proof));
      await writeJson(path.join(artifactRoot,"key-event-delivery-diagnostic.json"),proof);
    }
  });
});
