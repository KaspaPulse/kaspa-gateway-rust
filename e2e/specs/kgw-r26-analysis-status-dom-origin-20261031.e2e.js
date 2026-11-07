import assert from "node:assert/strict";

describe("R26 Analysis native-click empty-cache completion diagnostic", function () {
  it("observes status and export controls after the real cached analysis completes", async function () {
    await browser.waitUntil(async () => browser.execute(() =>
      typeof window.kgwOpenTab === "function"), {timeout: 25000, interval: 250});
    const installed = await browser.execute(() => {
      const api = window.kgwShellDisplayPreferencesR71;
      const apply = window.kgwShellApplyDisplayPreferencesDirectR73;
      if (!api || !apply) return false;
      const current = api.read();
      apply({...current,tabs:[...new Set([...(current.tabs||[]),"analysis","top-addresses"])]},"r26-analysis-diagnostic-native-click");
      return true;
    });
    assert.equal(installed, true);
    const tab = await browser.$('[data-tab="analysis"]');
    await tab.waitForDisplayed({timeout: 15000});
    await tab.click();
    await browser.waitUntil(async () => browser.execute(() => {
      const el = document.querySelector("#analysisAddressInput");
      const panel = document.querySelector("#analysis");
      return !!el?.getClientRects().length && panel?.getAttribute("data-kgw-shell-active") === "true";
    }), {timeout:30000,interval:250});
    const address="kaspa:qpz2vgvlxhmyhmt22h538pjzmvvd52nuut80y5zulgpvyerlskvvwm7n4uk5a";
    await (await browser.$("#analysisAddressInput")).setValue(address);
    await (await browser.$("#analysisTimeRange")).selectByAttribute("value","90d");
    await (await browser.$("#analysisRun")).click();

    const snapshots=[];
    for (let i=0;i<14;i++) {
      const observation=await browser.execute(() => {
        const status=document.querySelector("#analysisStatus");
        const root=document.querySelector("#analysis");
        return {text:status?.textContent, state:status?.dataset.state,
          live:status?.getAttribute("aria-live"), count:document.querySelectorAll("#analysisStatus").length,
          active:root?.getAttribute("data-kgw-shell-active"),
          runDisabled:document.querySelector("#analysisRun")?.disabled,
          cancelDisabled:document.querySelector("#analysisCancel")?.disabled,
          csvDisabled:document.querySelector("#analysisExportCsv")?.disabled,
          address:document.querySelector("#analysisAddressInput")?.value,
          period:document.querySelector("#analysisTimeRange")?.value};
      });
      snapshots.push(observation);
      if (observation.state==="empty" || observation.text?.includes("No cached transactions found")) break;
      await browser.pause(450);
    }
    console.log("R26_ANALYSIS_STATUS_OBSERVATIONS="+JSON.stringify(snapshots));
    const dom = await browser.execute(() => {
      const status=document.querySelector("#analysisStatus");
      const panel=document.querySelector("#analysis");
      const input=document.querySelector("#analysisAddressInput");
      const period=document.querySelector("#analysisTimeRange");
      return {statusHtml:status?.outerHTML, panelMounted:panel?.getAttribute("data-kgw-shell-active"),
        manualHtml:input?.outerHTML, periodHtml:period?.outerHTML,
        periodValue:period?.value, ready:document.readyState, statusChildren:status?.childNodes.length};
    });
    console.log("R26_ANALYSIS_ACTUAL_DOM="+JSON.stringify(dom));
    assert.equal(snapshots.at(-1).state,"empty",JSON.stringify(snapshots.at(-1)));
    assert.equal(snapshots.at(-1).runDisabled,false);
    assert.equal(snapshots.at(-1).csvDisabled,true);
    console.log("R26_ANALYSIS_DOM_ORIGIN_DIAGNOSTIC=PASS_WITH_STATUS_TEXT_HOLD");
  });
});
