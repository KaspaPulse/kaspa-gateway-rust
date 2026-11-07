// R26 KCV functional tests: live read-only Kaspa API + genuine Mainnet KIP-20 fixture.
// One Session1 interactive E2E; NO sends, wallet keys, miner actions, or Explorer history imports.
import assert from "node:assert/strict";

const WALLET = process.env.KGW_R26_WALLET_ADDRESS || "";
const CID = "f817e29db006b747489493ac168f386afcae82a741cc133002996e41e89a5752";
const AUTH = "018219ebca34717b10203db57d71ba3b61c3b265a909ccb248bc01c0457b13c8";
const OUTPUTS = [
  { index: 0, value: 30000000, scriptPublicKeyVersion: 0, scriptHex: "aa2063bb08c6f101c5a01b4898342f1e36bbc2ed3674e77349b1513711dba55ba04f87" },
  { index: 1, value: 30000000, scriptPublicKeyVersion: 0, scriptHex: "aa206204c471522d0d57ed941a78096cf03b4826cb4f0f86f6660c68ac692d5f19c687" },
];

async function showExplorerForIsolatedE2E() {
  const prepared = await browser.executeAsync((done) => {
    const api = window.kgwShellDisplayPreferencesR71;
    const apply = window.kgwShellApplyDisplayPreferencesDirectR73;
    if (!api || typeof api.read !== "function" || typeof apply !== "function" || typeof window.kgwOpenTab !== "function") {
      done(false);
      return;
    }
    const current = api.read();
    const tabs = Array.isArray(current.tabs) ? current.tabs : [];
    apply({ ...current, tabs: [...new Set([...tabs, "explorer"])] }, "r26-kcv-real-network-e2e");
    Promise.resolve(window.kgwOpenTab("explorer"))
      .then(() => done(true), () => done(false));
  });
  assert.equal(prepared, true, "Explorer must mount in isolated E2E profile");
}
async function enterKcv() {
  if (await (await browser.$("#kcv")).isDisplayed()) return;
  await showExplorerForIsolatedE2E();
  const tab = await browser.$('#explorer .kgw-explorer-subtab[data-tab="kcv"]');
  await tab.waitForDisplayed({ timeout: 20000 });
  await tab.click();
  await (await browser.$("#kcv")).waitForDisplayed({ timeout: 20000 });
}

async function lookup(kind, value) {
  const form = await browser.$("#kcvSearchForm");
  if (!(await form.isDisplayed())) await (await browser.$("#kcvSearchExpand")).click();
  const explicitButton = await browser.$({
    address: "#kcvKindAddress",
    transaction: "#kcvKindTransaction",
    covenant: "#kcvKindCovenant",
  }[kind]);
  await explicitButton.click();
  assert.equal(await explicitButton.getAttribute("aria-pressed"), "true");
  assert.equal(await (await browser.$("#kcvLookupKind")).getValue(), kind,
    `KCV_EXPLICIT_KIND_NOT_SET: ${kind}`);
  await (await browser.$("#kcvLookupValue")).setValue(value);
  assert.equal(await (await browser.$("#kcvLookupKind")).getValue(), kind,
    `KCV_KIND_RESET_DURING_INPUT: ${kind}`);
  await (await browser.$("#kcvLookupRun")).click();
  assert.equal(await (await browser.$("#kcvLookupKind")).getValue(), kind,
    `KCV_KIND_RESET_AFTER_CLICK: ${kind}`);
  await browser.waitUntil(async () => {
    const label = await (await browser.$("#kcvLookupSummary")).getText();
    return /FOUND_SOURCE_DATA|PARTIAL_SOURCE_DATA|COVENANT_INDEX_NOT_CONFIGURED|FOUND_EXTERNAL_INDEX_DATA|EXTERNAL_INDEX_NO_RECORD|KCV_LOOKUP_ERROR/.test(label);
  }, { timeout: 45000, interval: 300, timeoutMsg: "KCV lookup did not resolve within 45s" });
  return await (await browser.$("#kcvLookupSummary")).getText();
}

async function verify(outputs = OUTPUTS, index = "1") {
  await (await browser.$("#kcvTabCovenants")).click();
  const advanced = await browser.$("#kcv .kgw-kcv-advanced");
  if ((await advanced.getAttribute("open")) === null) {
    await (await browser.$("#kcv .kgw-kcv-advanced summary")).click();
  }
  await (await browser.$("#kcvExpectedId")).setValue(CID);
  await (await browser.$("#kcvAuthorizingTx")).setValue(AUTH);
  await (await browser.$("#kcvAuthorizingIndex")).setValue(index);
  await (await browser.$("#kcvAuthorizedOutputs")).setValue(JSON.stringify(outputs));
  await (await browser.$("#kcvVerifyGenesis")).click();
  await browser.waitUntil(async () => {
    const result = await (await browser.$("#kcvVerificationResult")).getText();
    return /"claim"|Authorizing index|KCV_VERIFICATION_REJECTED|Both identifiers/.test(result);
  }, { timeout: 20000, interval: 200, timeoutMsg: "KCV native genesis verification did not finish" });
  return await (await browser.$("#kcvVerificationResult")).getText();
}

describe("KGW R26 Explorer + KCV true function (read-only isolated Session1)", function () {
  it("shell renders real Explorer and KCV subtab, no history import", async function () {
    await showExplorerForIsolatedE2E();
    const explorer = await browser.$("#explorer");
    await explorer.waitForDisplayed({ timeout: 30000 });
    assert.equal(await (await browser.$("#explorerAddress")).isExisting(), true);
    await enterKcv();
    assert.equal(await (await browser.$("#kcvLookupValue")).isDisplayed(), true);
    assert.equal(await (await browser.$("#kcvKindCovenant")).isDisplayed(), true);
    assert.equal(await browser.execute(() => getComputedStyle(document.querySelector("#kcv")).fontSize), "14px", "KCV text must use compact 14px size");
    assert.equal(await browser.execute(() => getComputedStyle(document.querySelector("#kcv .kgw-kcv-heading h2")).fontSize), "20px", "KCV main heading should be 20px");
    assert.match(await (await browser.$("#kcv")).getText(), /Covenant|KCV/i);
    assert.equal(await (await browser.$("#kcvTabOutputs")).isExisting(), true);
    assert.equal(await (await browser.$("#kcvCopyAll")).isExisting(), true);
    await (await browser.$("#kcvTabRaw")).click();
    assert.equal(await (await browser.$("#kcvPanelRaw")).isDisplayed(), true);
    await (await browser.$("#kcvTabSummary")).click();
    assert.equal(await (await browser.$("#kcvPanelSummary")).isDisplayed(), true);
    await (await browser.$("#kcvCopyAll")).click();
    assert.match(await (await browser.$("#kcvCopyStatus")).getText(), /No loaded sections to copy/);
  });

  it("mining wallet is source-backed and explicitly NOT_VERIFIED", async function () {
    await enterKcv();
    const label = await lookup("address", WALLET);
    assert.match(label, /FOUND_SOURCE_DATA|PARTIAL_SOURCE_DATA/);
    assert.match(label, /NOT_VERIFIED/);
    const text = await browser.execute(() => document.querySelector("#kcvLookupRaw")?.textContent ?? "");
    const raw = JSON.parse(text);
    assert.ok(raw.balance, "live source balance must exist");
    if (/PARTIAL_SOURCE_DATA/.test(label)) {
      assert.match(label, /BALANCE_ONLY_TRANSACTION_PAGE_/);
      assert.equal(raw.transactions, null, "no transaction page may be invented");
      assert.match(raw.transaction_page_error, /KCV_TRANSACTION_/);
    } else {
      assert.match(label, /FIRST_PAGE_ONLY_NOT_HISTORICAL_COMPLETE/);
      assert.ok(raw.transactions, "first source page must exist if claimed loaded");
    }
    assert.equal(await (await browser.$("#kcvSearchCompact")).isDisplayed(), true);
    await (await browser.$("#kcvSearchExpand")).click();
    assert.equal(await (await browser.$("#kcvLookupValue")).isDisplayed(), true);
  });

  it("valid Mainnet genesis produces CLAIM_MATCH but no global-safe badge", async function () {
    await enterKcv();
    const result = JSON.parse(await verify());
    assert.equal(result.claim, "CLAIM_MATCH");
    assert.equal(result.actualCovenantId, CID);
    assert.equal(result.evidenceSource, "CALLER_SUPPLIED_UNVERIFIED");
    assert.equal(result.canonicalEvidenceStatus, "KSAFE_SCHEMA_UNVERIFIED");
    assert.equal(result.globalSafeBadge, false);
  });

  it("altered authorization amount is CLAIM_MISMATCH", async function () {
    await enterKcv();
    const changed = OUTPUTS.map(v => ({ ...v }));
    changed[0].value += 1;
    const result = JSON.parse(await verify(changed));
    assert.equal(result.claim, "CLAIM_MISMATCH");
    assert.equal(result.globalSafeBadge, false);
  });

  it("invalid negative authorizing output index is rejected locally", async function () {
    await enterKcv();
    const text = await verify(OUTPUTS, "-1");
    assert.match(text, /Authorizing index/);
    assert.doesNotMatch(text, /"claim"\s*:\s*"CLAIM_MATCH"/);
  });

  it("direct covenant ID search does not mislabel missing index as verified", async function () {
    await enterKcv();
    const result = await lookup("covenant", CID);
    assert.match(result, /COVENANT_INDEX_NOT_CONFIGURED|FOUND_EXTERNAL_INDEX_DATA|EXTERNAL_INDEX_NO_RECORD/);
    assert.match(result, /NOT_VERIFIED/);
    assert.doesNotMatch(result, /CONSENSUS_PASS|KSAFE_PASS|VERIFIED_GLOBAL/);
    if (/FOUND_EXTERNAL_INDEX_DATA/.test(result)) {
      assert.match(result, /THIRD_PARTY_INDEXER_CLAIM_ONLY_NOT_CONSENSUS_OR_LINEAGE_VERIFICATION/);
    }
    await (await browser.$("#kcvCopySummary")).click();
    await browser.waitUntil(async () => (await (await browser.$("#kcvCopyStatus")).getText()).length > 0, { timeout: 5000, interval: 200 });
    assert.equal(await (await browser.$("#kcvCopyStatus")).getText(), "Loaded section copied.");
  });
});
