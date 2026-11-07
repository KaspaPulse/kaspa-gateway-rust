import assert from "node:assert/strict";

async function openAnalysisTab() {
  await browser.waitUntil(
    async () => browser.execute(() => typeof window.kgwOpenTab === "function"),
    { timeout: 25000, interval: 300 }
  );
  await browser.execute(() => {
    const api = window.kgwShellDisplayPreferencesR71;
    const apply = window.kgwShellApplyDisplayPreferencesDirectR73;
    if (api && apply && typeof api.read === "function") {
      const current = api.read();
      const tabs = Array.isArray(current.tabs) ? current.tabs : [];
      apply({ ...current, tabs: [...new Set([...tabs, "analysis"])] }, "r26-period-root-cause");
    }
  });
  const tab = await browser.$('[data-tab="analysis"]');
  await tab.waitForDisplayed({timeout:15000});
  await tab.click();
  await browser.waitUntil(async () => browser.execute(() => {
    const panel = document.querySelector("#analysis");
    return panel?.getAttribute("data-kgw-shell-active") === "true"
      && document.querySelector("#analysisTimeRange")?.getClientRects().length > 0;
  }), {timeout:25000,interval:200});
}

function snapshot() {
  const s = document.querySelector("#analysisTimeRange");
  return {
    nodes: document.querySelectorAll("#analysisTimeRange").length,
    value: s?.value ?? null, index: s?.selectedIndex ?? null,
    html: s?.outerHTML ?? null,
    options: [...(s?.options ?? [])].map(x => ({
      value:x.value, selected:x.selected, text:x.textContent, attr:x.getAttribute("selected")
    }))
  };
}

describe("R26 analysis time-range root cause diagnostic (isolated, no node/no mining)", function() {
  it("isolates WebDriver selection and application reversion without invoking analysis", async function() {
    await openAnalysisTab();
    const before = await browser.execute(snapshot);
    const select = await browser.$("#analysisTimeRange");
    await select.selectByAttribute("value","90d");
    const webdriver = await browser.execute(snapshot);
    await browser.pause(650);
    const afterPause = await browser.execute(snapshot);
    const direct = await browser.execute(() => {
      const s=document.querySelector("#analysisTimeRange");
      s.value="90d";
      s.dispatchEvent(new Event("change",{bubbles:true}));
      s.dispatchEvent(new Event("input",{bubbles:true}));
      return {
        value:s.value,index:s.selectedIndex,
        selected:[...s.options].filter(x=>x.selected).map(x=>x.value)
      };
    });
    await browser.pause(650);
    const afterDirect = await browser.execute(snapshot);
    console.log("R26_PERIOD_DIAGNOSTIC="+JSON.stringify({before,webdriver,afterPause,direct,afterDirect}));
    assert.equal(before.nodes,1,"Period input must have exactly one instance");
    assert.ok(before.options.some(x=>x.value==="90d"),"The option must exist");
  });
});
