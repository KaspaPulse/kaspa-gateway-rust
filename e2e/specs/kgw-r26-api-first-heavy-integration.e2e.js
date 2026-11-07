import assert from "node:assert/strict";

// Heavy UI cycling is local-only after ONE bounded real provider lookup.
// Do not generate load against any public Kaspa endpoint.
const ID = "f817e29db006b747489493ac168f386afcae82a741cc133002996e41e89a5752";
async function active(panelId) {
  return browser.execute((id) => {
    const el = document.getElementById(id);
    if (!el || el.hidden || el.getAttribute("aria-hidden")==="true") return false;
    if (el.getAttribute("data-kgw-shell-active") !== "true") return false;
    const s=getComputedStyle(el);
    return s.display !== "none" && s.visibility !== "hidden";
  },panelId);
}
async function openKcv() {
  if (!(await active("kcv"))) {
    const prepared = await browser.executeAsync((done) => {
      const api = window.kgwShellDisplayPreferencesR71;
      const apply = window.kgwShellApplyDisplayPreferencesDirectR73;
      if (!api || typeof api.read !== "function" || typeof apply !== "function" || typeof window.kgwOpenTab !== "function") {
        done(false);
        return;
      }
      const current = api.read();
      const tabs = Array.isArray(current.tabs) ? current.tabs : [];
      apply({ ...current, tabs: [...new Set([...tabs, "explorer"])] }, "r26-heavy-e2e-temporary");
      Promise.resolve(window.kgwOpenTab("explorer"))
        .then(() => done(true), () => done(false));
    });
    assert.equal(prepared, true, "Explorer not mounted in isolated E2E profile");
    const btn=await browser.$('#explorer .kgw-explorer-subtab[data-tab="kcv"]');
    await btn.waitForDisplayed({timeout:20000});
    await btn.click();
  }
  await browser.waitUntil(()=>active("kcv"),{timeout:15000,interval:150});
}
describe("KGW R26 API-first heavy UI integration, no local node", function () {
  it("one API fetch, 100 local result tab transitions, 10 Explorer/KCV remounts", async function () {
    await openKcv();
    const form=await browser.$("#kcvSearchForm");
    if (!(await form.isDisplayed())) await (await browser.$("#kcvSearchExpand")).click();
    await (await browser.$("#kcvKindCovenant")).click();
    assert.equal(await (await browser.$("#kcvUsePublicIndexer")).isSelected(), true);
    await (await browser.$("#kcvLookupValue")).setValue(ID);
    await (await browser.$("#kcvLookupRun")).click();
    await browser.waitUntil(async()=>{
      const s=await browser.execute(()=>document.querySelector("#kcvLookupSummary")?.textContent??"");
      return /FOUND_EXTERNAL_INDEX_DATA|KCV_LOOKUP_ERROR/.test(s);
    },{timeout:18000,interval:250});
    const summary=await browser.execute(()=>document.querySelector("#kcvLookupSummary")?.textContent??"");
    assert.match(summary,/FOUND_EXTERNAL_INDEX_DATA/);
    assert.match(summary,/NOT_VERIFIED/);
    assert.doesNotMatch(summary,/CONSENSUS_PASS|KSAFE_PASS|VERIFIED_GLOBAL/);
    const raw=await browser.execute(()=>document.querySelector("#kcvLookupRaw")?.textContent??"");
    const doc=JSON.parse(raw);
    assert.equal(doc.covenant_id,ID);
    assert.equal(doc.event_count,1);
    const names=["Summary","Transactions","Outputs","Covenants","Raw"];
    for (let cycle=0; cycle<20; cycle++) {
      for (const name of names) {
        const tab=await browser.$("#kcvTab"+name);
        await tab.click();
        const panel=await browser.$("#kcvPanel"+name);
        assert.equal(await panel.isDisplayed(),true,"panel "+name+" cycle "+cycle);
        assert.equal(await tab.getAttribute("aria-selected"),"true");
      }
    }
    // Navigation remounts can reset local UI state; do not assert stale elements persist.
    for(let cycle=0;cycle<10;cycle++){
      await (await browser.$('#kcv .kgw-explorer-subtab[data-tab="explorer"]')).click();
      await browser.waitUntil(()=>active("explorer"),{timeout:15000,interval:200});
      await openKcv();
      if (!(await (await browser.$("#kcvSearchForm")).isDisplayed())) {
        await (await browser.$("#kcvSearchExpand")).click();
      }
      const search=await browser.$("#kcvKindCovenant");
      assert.equal(await search.isDisplayed(),true);
    }
    console.log("R26_HEAVY_GUI_INTEGRATION=PASS one_public_lookup=1 local_tab_transitions=100 explorer_kcv_cycles=10");
  });
});
