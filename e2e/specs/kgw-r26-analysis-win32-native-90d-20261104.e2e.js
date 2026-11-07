import assert from "node:assert/strict";
import path from "node:path";
import { execFileSync } from "node:child_process";
import { artifactRoot,ensureDir,writeJson } from "../helpers/paths.mjs";

describe("R26 isolated Windows input on native Analysis select",function(){
  this.timeout(120000);
  it("tests exact targeted Win32 keys and 90d source-to-Rust analysis",async()=>{
    const root=process.env.KASPA_GATEWAY_DATA_DIR||"";
    assert.ok(root.endsWith("runtime-e2e-analysis-win32-keys-port45455-20261104"));
    await ensureDir(artifactRoot);
    const proof={gate:"R26_ANALYSIS_WIN32_SCOPED_NATIVE_KEYS",root,
      started:new Date().toISOString(),noNodeOrMiner:true,steps:[]};
    try{
      await browser.waitUntil(async()=>browser.execute(()=>typeof window.kgwOpenTab==="function"),{timeout:25000});
      await browser.execute(()=>{
        const a=window.kgwShellDisplayPreferencesR71,b=window.kgwShellApplyDisplayPreferencesDirectR73;
        if(a&&b&&typeof a.read==="function"){
          const prefs=a.read();
          b({...prefs,tabs:[...new Set([...(prefs.tabs||[]),"analysis"])]},"r26-win32-keyinput");
        }
      });
      await (await browser.$('[data-tab="analysis"]')).click();
      await browser.waitUntil(async()=>browser.execute(()=>{
        const s=document.querySelector("#analysisTimeRange"),p=document.querySelector("#analysis");
        return !!s?.getClientRects().length && p?.getAttribute("data-kgw-shell-active")==="true";
      }),{timeout:30000});
      const select=await browser.$("#analysisTimeRange");
      await select.click();
      await browser.execute(()=>{
        const sel=document.querySelector("#analysisTimeRange");
        window.__KGW_R26_WIN32_KEY_EVENTS=[];
        for(const type of ["keydown","keyup","change","input"]){
          sel.addEventListener(type,e=>{
            window.__KGW_R26_WIN32_KEY_EVENTS.push({
              type:e.type,key:e.key||null,isTrusted:e.isTrusted,value:sel.value,
              selectedIndex:sel.selectedIndex
            });
          },true);
        }
      });
      proof.before=await browser.execute(()=>({
        value:document.querySelector("#analysisTimeRange")?.value,
        focus:document.activeElement?.id
      }));
      assert.equal(proof.before.focus,"analysisTimeRange");
      const script=path.resolve(process.env.KGW_REPOSITORY,"..","r26-win32-exact-e2e-analysis-keys-once-20261104.py");
      proof.win32=execFileSync("python",["-B",script],{
        windowsHide:true,encoding:"utf8",timeout:20000,env:process.env
      }).slice(0,1800);
      await browser.pause(700);
      proof.after=await browser.execute(()=>({
        value:document.querySelector("#analysisTimeRange")?.value,
        index:document.querySelector("#analysisTimeRange")?.selectedIndex,
        focus:document.activeElement?.id
      }));
      proof.events=await browser.execute(()=>window.__KGW_R26_WIN32_KEY_EVENTS.slice(0,48));
      proof.trustedKeys=proof.events.filter(e=>e.type==="keydown"&&e.isTrusted===true).length;
      assert.ok(proof.trustedKeys>0,"OS-level keys did not reach native select as trusted key events");
      assert.equal(proof.after.value,"90d","real OS-level key input did not set 90d");
      await (await browser.$("#analysisAddressInput")).setValue("kaspa:qpz2vgvlxhmyhmt22h538pjzmvvd52nuut80y5zulgpvyerlskvvwm7n4uk5a");
      assert.equal(await select.getValue(),"90d");
      await (await browser.$("#analysisRun")).click();
      await browser.waitUntil(async()=>browser.execute(()=>document.querySelector("#analysisStatus")?.dataset.state==="empty"),
        {timeout:45000,interval:500});
      proof.analysis=await browser.execute(()=>({
        value:document.querySelector("#analysisTimeRange")?.value,
        status:document.querySelector("#analysisStatus")?.textContent,
        dataI18n:document.querySelector("#analysisStatus")?.getAttribute("data-i18n"),
        exportsDisabled:[...document.querySelectorAll("#analysisExportCsv,#analysisExportHtml,#analysisExportPdf")].every(x=>x.disabled)
      }));
      assert.equal(proof.analysis.value,"90d");
      assert.match(proof.analysis.status,/No cached transactions found/);
      assert.equal(proof.analysis.exportsDisabled,true);
      proof.outcome="PASS_TRUSTED_OS_INPUT_NATIVE_SELECT_90D_EMPTY_CACHE";
    }finally{
      proof.finished=new Date().toISOString();
      await writeJson(path.join(artifactRoot,"win32-native-90d-result.json"),proof);
      console.log("R26_WIN32_NATIVE_ANALYSIS="+JSON.stringify(proof));
    }
  });
});
