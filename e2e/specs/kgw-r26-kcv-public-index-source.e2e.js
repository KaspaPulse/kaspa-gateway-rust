import assert from "node:assert/strict";

const KNOWN_ID = "f817e29db006b747489493ac168f386afcae82a741cc133002996e41e89a5752";

async function liveKcvActive() {
  // The shell may replace the entire KCV subtree on tab navigation.
  // Always inspect the live DOM; an earlier WebDriver element ID may be stale.
  return browser.execute(() => {
    const panel = document.querySelector("#kcv");
    if (!panel || panel.hidden || panel.getAttribute("aria-hidden") === "true") return false;
    if (panel.getAttribute("data-kgw-shell-active") !== "true") return false;
    const style = getComputedStyle(panel);
    return style.display !== "none" && style.visibility !== "hidden";
  });
}

async function openKcv() {
  if (!(await liveKcvActive())) {
    const shown = await browser.execute(() => {
      const api = window.kgwShellDisplayPreferencesR71;
      const apply = window.kgwShellApplyDisplayPreferencesDirectR73;
      if (!api || typeof api.read !== "function" || typeof apply !== "function") return false;
      const current = api.read();
      const tabs = Array.isArray(current.tabs) ? current.tabs : [];
      apply({ ...current, tabs: [...new Set([...tabs, "explorer"])] }, "r26-e2e-explorer-temporary");
      const explorer = document.querySelector("[data-testid=kgw-tab-explorer]");
      return Boolean(explorer && !explorer.hidden);
    });
    assert.equal(shown, true, "Explorer disabled in test profile");
    const ready = await browser.executeAsync((done) => {
      if (typeof window.kgwOpenTab !== "function") { done(false); return; }
      Promise.resolve(window.kgwOpenTab("explorer")).then(() => done(true), () => done(false));
    });
    assert.equal(ready, true, "Explorer tab did not mount");
    const tab = await browser.$('#explorer .kgw-explorer-subtab[data-tab="kcv"]');
    await tab.waitForDisplayed({ timeout: 20000 });
    await tab.click();
  }
  await browser.waitUntil(liveKcvActive, {
    timeout: 15000,
    interval: 200,
    timeoutMsg: "KCV live panel did not become shell-active after navigation",
  });
  const form = await browser.$("#kcvSearchForm");
  if (!(await form.isDisplayed())) await (await browser.$("#kcvSearchExpand")).click();
  await (await browser.$("#kcvKindCovenant")).click();
}
async function enterId(id) {
  await (await browser.$("#kcvLookupValue")).setValue(id);
  assert.equal(await (await browser.$("#kcvLookupKind")).getValue(), "covenant");
}
async function waitForStatus() {
  await browser.waitUntil(async () => {
    const text = await browser.execute(() => document.querySelector("#kcvLookupSummary")?.textContent ?? "");
    return /COVENANT_INDEX_NOT_CONFIGURED|FOUND_EXTERNAL_INDEX_DATA|EXTERNAL_INDEX_NO_RECORD|KCV_LOOKUP_ERROR/.test(text);
  }, { timeout: 18000, interval: 250 });
  return browser.execute(() => document.querySelector("#kcvLookupSummary")?.textContent ?? "");
}

describe("KCV API-first covenant discovery: on-demand public provider with opt-out and source-only trust", function () {
  it("searches public covenant API on demand by default, without a local node", async function () {
    await openKcv();
    const check = await browser.$("#kcvUsePublicIndexer");
    assert.equal(await check.isSelected(), true);
    await enterId(KNOWN_ID);
    await (await browser.$("#kcvLookupRun")).click();
    const status = await waitForStatus();
    assert.match(status, /FOUND_EXTERNAL_INDEX_DATA/);
    assert.match(status, /NOT_VERIFIED/);
    assert.doesNotMatch(status, /VERIFIED_GLOBAL|CONSENSUS_PASS|KSAFE_PASS/);
    const raw = JSON.parse(await browser.execute(() => document.querySelector("#kcvLookupRaw")?.textContent ?? ""));
    assert.equal(raw.covenant_id, KNOWN_ID);
    assert.match(await browser.execute(() => document.querySelector("#kcvLookupResults")?.textContent ?? ""), /kascov\.io/);
  });

  it("honors opt-out without claiming missing provider records are verified", async function () {
    await openKcv();
    const check = await browser.$("#kcvUsePublicIndexer");
    assert.equal(await check.isSelected(), true);
    await check.click();
    assert.equal(await check.isSelected(), false);
    await enterId(KNOWN_ID);
    await (await browser.$("#kcvLookupRun")).click();
    const status = await waitForStatus();
    assert.match(status, /COVENANT_INDEX_NOT_CONFIGURED/);
    assert.match(status, /NOT_VERIFIED/);
  });
});
