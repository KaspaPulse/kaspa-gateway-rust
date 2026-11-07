import assert from "node:assert/strict";

describe("R26 Analysis dynamic empty status and effective 90d request (isolated)", function () {
  it("preserves a valid selected range through Rust invocation and shows final empty message", async function () {
    await browser.waitUntil(async()=>browser.execute(()=>typeof window.kgwOpenTab==="function"),{timeout:25000});
    await browser.execute(()=>{
      const a=window.kgwShellDisplayPreferencesR71, b=window.kgwShellApplyDisplayPreferencesDirectR73;
      if(a&&b&&typeof a.read==="function"){
        const p=a.read(); b({...p,tabs:[...new Set([...(p.tabs||[]),"analysis"])]},"r26-analysis-status-isolated");
      }
    });
    const tab=await browser.$('[data-tab="analysis"]');
    await tab.waitForDisplayed({timeout:15000});
    await tab.click();
    await browser.waitUntil(async()=>browser.execute(()=>{
      const p=document.querySelector("#analysis");
      return p?.getAttribute("data-kgw-shell-active")==="true"
        && document.querySelector("#analysisTimeRange")?.getClientRects().length>0;
    }),{timeout:25000,interval:200});
    const set=await browser.execute(()=>{
      const s=document.querySelector("#analysisTimeRange");
      s.value="90d";
      s.dispatchEvent(new Event("change",{bubbles:true}));
      return s.value;
    });
    assert.equal(set,"90d","verified direct DOM selection for separately scoped status test");
    await (await browser.$("#analysisAddressInput")).setValue("kaspa:qpz2vgvlxhmyhmt22h538pjzmvvd52nuut80y5zulgpvyerlskvvwm7n4uk5a");
    const before=await browser.execute(()=>({
      period:document.querySelector("#analysisTimeRange")?.value,
      status:document.querySelector("#analysisStatus")?.textContent
    }));
    assert.equal(before.period,"90d");
    await (await browser.$("#analysisRun")).click();
    await browser.waitUntil(async()=>browser.execute(()=>{
      return ["empty","ok","error"].includes(document.querySelector("#analysisStatus")?.dataset.state);
    }),{timeout:40000,interval:350});
    const done=await browser.execute(()=>({
      period:document.querySelector("#analysisTimeRange")?.value,
      text:document.querySelector("#analysisStatus")?.textContent,
      state:document.querySelector("#analysisStatus")?.dataset.state,
      attr:document.querySelector("#analysisStatus")?.getAttribute("data-i18n"),
      noI18n:document.querySelector("#analysisStatus")?.getAttribute("data-kgw-no-i18n"),
      runDisabled:document.querySelector("#analysisRun")?.disabled,
      exportDisabled:[...document.querySelectorAll("#analysisExportCsv,#analysisExportHtml,#analysisExportPdf")].every(x=>x.disabled)
    }));
    console.log("R26_ANALYSIS_STATUS_ISOLATED="+JSON.stringify({before,done}));
    assert.equal(done.period,"90d");
    assert.equal(done.state,"empty",JSON.stringify(done));
    assert.match(done.text,/No cached transactions found/);
    assert.equal(done.attr,null);
    assert.equal(done.noI18n,"true");
    assert.equal(done.runDisabled,false);
    assert.equal(done.exportDisabled,true);
  });
});
