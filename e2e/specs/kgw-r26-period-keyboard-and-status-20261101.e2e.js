import assert from "node:assert/strict";

describe("R26 actual keyboard period selection and empty-cache status", function() {
  it("uses real arrow navigation to select 90d and invokes cache-only analysis", async function() {
    await browser.waitUntil(async () => browser.execute(() => typeof window.kgwOpenTab === "function"),{timeout:25000});
    await browser.execute(() => {
      const a=window.kgwShellDisplayPreferencesR71;
      const b=window.kgwShellApplyDisplayPreferencesDirectR73;
      if(a&&b&&typeof a.read==="function"){
        const prefs=a.read();
        b({...prefs,tabs:[...new Set([...(prefs.tabs||[]),"analysis"])]},"r26-keyboard-period");
      }
    });
    const tab=await browser.$('[data-tab="analysis"]');
    await tab.waitForDisplayed({timeout:15000});
    await tab.click();
    await browser.waitUntil(async()=>browser.execute(()=>{
      const p=document.querySelector("#analysis");
      const s=document.querySelector("#analysisTimeRange");
      return p?.getAttribute("data-kgw-shell-active")==="true"&&!!s?.getClientRects().length;
    }),{timeout:25000});
    const select=await browser.$("#analysisTimeRange");
    await select.click();
    await browser.keys(["ArrowDown"]);
    await browser.keys(["ArrowDown"]);
    await browser.keys(["Enter"]);
    const afterKeys=await browser.execute(()=>({
      value:document.querySelector("#analysisTimeRange")?.value,
      active:document.activeElement?.id,
      selected:document.querySelector("#analysisTimeRange")?.selectedIndex
    }));
    console.log("R26_PERIOD_KEYBOARD_VALUE="+JSON.stringify(afterKeys));
    assert.equal(afterKeys.value,"90d","keyboard must select the actual 90-day period");
    const addr="kaspa:qpz2vgvlxhmyhmt22h538pjzmvvd52nuut80y5zulgpvyerlskvvwm7n4uk5a";
    await (await browser.$("#analysisAddressInput")).setValue(addr);
    const immediately=await browser.execute(()=>document.querySelector("#analysisTimeRange")?.value);
    assert.equal(immediately,"90d","filling address must not reset period");
    await (await browser.$("#analysisRun")).click();
    await browser.waitUntil(async()=>browser.execute(()=>document.querySelector("#analysisStatus")?.dataset.state==="empty"),{timeout:40000,interval:400});
    const done=await browser.execute(()=>({
      value:document.querySelector("#analysisTimeRange")?.value,
      text:document.querySelector("#analysisStatus")?.textContent,
      state:document.querySelector("#analysisStatus")?.dataset.state,
      dataI18n:document.querySelector("#analysisStatus")?.getAttribute("data-i18n"),
      runDisabled:document.querySelector("#analysisRun")?.disabled,
      exportsDisabled:[...document.querySelectorAll("#analysisExportCsv,#analysisExportHtml,#analysisExportPdf")].every(x=>x.disabled)
    }));
    console.log("R26_PERIOD_KEYBOARD_ANALYSIS="+JSON.stringify(done));
    assert.equal(done.value,"90d","90d must persist through the actual invocation");
    assert.match(done.text,/No cached transactions found/);
    assert.equal(done.dataI18n,null);
    assert.equal(done.runDisabled,false);
    assert.equal(done.exportsDisabled,true);
  });
});
