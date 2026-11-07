import assert from "node:assert/strict";
import path from "node:path";
import { artifactRoot, ensureDir, writeJson } from "../helpers/paths.mjs";

const record={gate:"R26_ANALYSIS_ALTERNATIVE_NATIVE_90D_SELECTION",began:new Date().toISOString(),
  testOnlyDataRoot:process.env.KASPA_GATEWAY_DATA_DIR,steps:[],noNodeRequested:true};

describe("R26 Analysis genuine user-like period selection alternatives",function(){
  this.timeout(120000);
  it("qualifies a new WebDriver option-click or End/ArrowUp selection without DOM value assignment",async()=>{
    assert.ok(process.env.KASPA_GATEWAY_DATA_DIR?.endsWith("runtime-e2e-analysis-native-select-port45455-20261104"));
    await ensureDir(artifactRoot);
    try{
      await browser.waitUntil(async()=>browser.execute(()=>typeof window.kgwOpenTab==="function"),{timeout:25000});
      await browser.execute(()=>{
        const a=window.kgwShellDisplayPreferencesR71;
        const b=window.kgwShellApplyDisplayPreferencesDirectR73;
        if(a&&b&&typeof a.read==="function"){
          const prefs=a.read();
          b({...prefs,tabs:[...new Set([...(prefs.tabs||[]),"analysis"])]},"r26-native-alternative-period");
        }
      });
      const tab=await browser.$('[data-tab="analysis"]');
      await tab.waitForDisplayed({timeout:16000});
      await tab.click();
      await browser.waitUntil(async()=>browser.execute(()=>{
        const panel=document.querySelector("#analysis");
        const control=document.querySelector("#analysisTimeRange");
        return panel?.getAttribute("data-kgw-shell-active")==="true"&&!!control?.getClientRects().length;
      }),{timeout:25000});
      const sel=await browser.$("#analysisTimeRange");
      record.initial=await browser.execute(()=>({
        value:document.querySelector("#analysisTimeRange")?.value,
        exists:!!document.querySelector('#analysisTimeRange option[value="90d"]'),
        focus:document.activeElement?.id
      }));
      assert.equal(record.initial.exists,true);
      try{
        await (await browser.$('#analysisTimeRange option[value="90d"]')).click();
        record.steps.push({technique:"webdriver-option-click",value:await sel.getValue()});
      }catch(error){record.steps.push({technique:"webdriver-option-click",error:String(error?.message||error).slice(0,400)});}
      if(await sel.getValue()!=="90d"){
        try{
          await sel.click();
          await browser.keys(["End"]);
          await browser.keys(["ArrowUp"]);
          await browser.keys(["Enter"]);
          record.steps.push({technique:"webdriver-end-arrowup-enter",value:await sel.getValue()});
        }catch(error){record.steps.push({technique:"webdriver-end-arrowup-enter",error:String(error?.message||error).slice(0,400)});}
      }
      record.nativeFinal=await browser.execute(()=>({
        value:document.querySelector("#analysisTimeRange")?.value,
        selected:document.querySelector("#analysisTimeRange")?.selectedIndex,
        active:document.activeElement?.id
      }));
      assert.equal(record.nativeFinal.value,"90d","native selection did not reach 90d; no DOM fallback or false PASS");
      await (await browser.$("#analysisAddressInput")).setValue("kaspa:qpz2vgvlxhmyhmt22h538pjzmvvd52nuut80y5zulgpvyerlskvvwm7n4uk5a");
      assert.equal(await sel.getValue(),"90d");
      await (await browser.$("#analysisRun")).click();
      await browser.waitUntil(async()=>browser.execute(()=>document.querySelector("#analysisStatus")?.dataset.state==="empty"),{timeout:45000});
      record.result=await browser.execute(()=>({
        value:document.querySelector("#analysisTimeRange")?.value,
        status:document.querySelector("#analysisStatus")?.textContent,
        exportsDisabled:[...document.querySelectorAll("#analysisExportCsv,#analysisExportHtml,#analysisExportPdf")].every(x=>x.disabled)
      }));
      assert.equal(record.result.value,"90d");
      assert.match(record.result.status,/No cached transactions found/);
      assert.equal(record.result.exportsDisabled,true);
      record.outcome="VERIFIED_WEBDRIVER_USERLIKE_90D_AND_EMPTY_CACHE";
    }finally{
      record.finished=new Date().toISOString();
      await writeJson(path.join(artifactRoot,"native-select-diagnostic.json"),record);
      console.log("R26_ALTERNATE_NATIVE_PERIOD="+JSON.stringify(record));
    }
  });
});
