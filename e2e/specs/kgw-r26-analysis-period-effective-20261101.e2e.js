import assert from "node:assert/strict";

async function openTab(tab) {
  await browser.waitUntil(
    async () => browser.execute(() => typeof window.kgwOpenTab === "function"),
    { timeout: 25000, interval: 300 },
  );
  const result = await browser.execute(() => {
    const api = window.kgwShellDisplayPreferencesR71;
    const apply = window.kgwShellApplyDisplayPreferencesDirectR73;
    if (api && apply && typeof api.read === "function") {
      const current = api.read();
      const tabs = Array.isArray(current.tabs) ? current.tabs : [];
      apply({ ...current, tabs: [...new Set([...tabs, "top-addresses", "analysis"])] }, "r26-rich-analysis-native-navigation");
    }
    return "ok";
  });
  assert.equal(result, "ok");
  const navigationButton = await browser.$('[data-tab="' + tab + '"]');
  await navigationButton.waitForDisplayed({ timeout: 15000 });
  await navigationButton.click();
  await browser.waitUntil(
    async () => browser.execute((id) => {
      const panel = document.getElementById(id);
      if (!panel) return false;
      const s = getComputedStyle(panel);
      return s.display !== "none" && s.visibility !== "hidden" && panel.getAttribute("data-kgw-shell-active") === "true";
    }, tab),
    { timeout: 25000, interval: 200 },
  );
}

describe("R26 Top Addresses and Analysis end-to-end contract", function () {
  it("rich-list search stays above table; 10k rows use paged DOM; sorting and filter are accessible", async function () {
    await openTab("top-addresses");
    const geometry = await browser.execute(() => {
      const panel = document.querySelector("#top-addresses");
      const toolbar = panel?.querySelector(".ta-toolbar")?.getBoundingClientRect();
      const status = panel?.querySelector("#topAddressesStatus")?.getBoundingClientRect();
      const search = panel?.querySelector("#taSearchInput")?.getBoundingClientRect();
      const table = panel?.querySelector(".ta-table-wrap")?.getBoundingClientRect();
      const pagination = panel?.querySelector(".ta-pagination")?.getBoundingClientRect();
      return { toolbar: { top: toolbar?.top, bottom: toolbar?.bottom }, statusBottom: status?.bottom,
        search: { top: search?.top, bottom: search?.bottom }, tableTop: table?.top, paginationTop: pagination?.top,
        tableBottom: table?.bottom };
    });
    assert.ok(geometry.search.top >= geometry.toolbar.bottom, JSON.stringify(geometry));
    assert.ok(geometry.search.top >= geometry.statusBottom, JSON.stringify(geometry));
    assert.ok(geometry.search.top < geometry.tableTop, JSON.stringify(geometry));
    assert.ok(geometry.tableBottom <= geometry.paginationTop + 4, JSON.stringify(geometry));

    await browser.waitUntil(async () => {
      const text = await browser.execute(() => document.querySelector("#topAddressesStatus")?.textContent ?? "");
      return /SUCCESS|ERROR|EMPTY/.test(text);
    }, { timeout: 65000, interval: 400 });
    const state = await browser.execute(() => ({
      status: document.querySelector("#topAddressesStatus")?.textContent ?? "",
      count: document.querySelectorAll("#taTableBody tr").length,
      pager: document.querySelector("#taPageStatus")?.textContent ?? "",
      prev: document.querySelector("#taPrevPage")?.disabled,
      next: document.querySelector("#taNextPage")?.disabled,
      sort: document.querySelector("#taTable thead th[aria-sort]")?.getAttribute("aria-sort"),
    }));
    assert.match(state.status, /SUCCESS/, "live API rich-list fetch failed: " + JSON.stringify(state));
    assert.ok(state.count > 0 && state.count <= 100, "paged render count " + JSON.stringify(state));
    assert.match(state.pager, /of 10000 addresses/, JSON.stringify(state));
    assert.equal(state.prev, true);
    assert.equal(state.next, false);
    assert.equal(state.sort, "ascending");

    await (await browser.$("#taNextPage")).click();
    const second = await browser.execute(() => ({
      pager: document.querySelector("#taPageStatus")?.textContent ?? "",
      rows: document.querySelectorAll("#taTableBody tr").length,
      prev: document.querySelector("#taPrevPage")?.disabled,
    }));
    assert.match(second.pager, /101–200 of 10000 addresses/);
    assert.equal(second.rows, 100);
    assert.equal(second.prev, false);
    await (await browser.$("#taPrevPage")).click();

    await (await browser.$('#taTable thead th:nth-child(4) .ta-sort-button')).click();
    const sorted = await browser.execute(() => document.querySelector('#taTable thead th:nth-child(4)')?.getAttribute("aria-sort"));
    assert.equal(sorted, "descending");
    const searchInput = await browser.$("#taSearchInput");
    await searchInput.setValue("ZZZ-NON-EXISTENT-ADDRESS");
    const empty = await browser.execute(() => ({
      rows: document.querySelectorAll("#taTableBody tr").length,
      pager: document.querySelector("#taPageStatus")?.textContent ?? "",
    }));
    assert.equal(empty.rows, 1, "empty row placeholder");
    assert.equal(empty.pager, "0 results");
    await (await browser.$("#taResetFilter")).click();
    const restored = await browser.execute(() => document.querySelectorAll("#taTableBody tr").length);
    assert.equal(restored, 100);
    console.log("R26_RICHLIST_E2E=PASS viewport_correct=true loaded_10000=true dom_rows_100 sort_aria=true pagination=true search_reset=true");
  });

  it("Analysis exposes real manual address and period, warns on empty local cache, and disables unsupported USD inference", async function () {
    await openTab("analysis");
    const initial = await browser.execute(() => {
      const input = document.querySelector("#analysisAddressInput");
      const period = document.querySelector("#analysisTimeRange");
      const status = document.querySelector("#analysisStatus");
      const isVisible = (node) => !!node && !!node.getClientRects().length && getComputedStyle(node).visibility !== "hidden";
      return { manualVisible: isVisible(input), periodVisible: isVisible(period), statusVisible: isVisible(status),
        datesVisible: isVisible(document.querySelector("#analysisFromDate")), from: document.querySelector("#analysisFromDate")?.value };
    });
    assert.equal(initial.manualVisible, true, JSON.stringify(initial));
    assert.equal(initial.periodVisible, true, JSON.stringify(initial));
    assert.equal(initial.statusVisible, true, JSON.stringify(initial));
    assert.equal(initial.datesVisible, false, "unapplied arbitrary dates must not be actionable");
    const address = "kaspa:qpz2vgvlxhmyhmt22h538pjzmvvd52nuut80y5zulgpvyerlskvvwm7n4uk5a";
    await (await browser.$("#analysisAddressInput")).setValue(address);
    const periodBefore = await browser.execute(() => {
      const select = document.querySelector("#analysisTimeRange");
      select.value = "90d";
      select.dispatchEvent(new Event("change", { bubbles: true }));
      return select.value;
    });
    assert.equal(periodBefore, "90d", "selected period must be 90d before invoke");
    assert.equal(await (await browser.$("#analysisRun")).isEnabled(), true);
    await (await browser.$("#analysisRun")).click();
    await browser.waitUntil(async () => {
      const s = await browser.execute(() => document.querySelector("#analysisStatus")?.textContent ?? "");
      return /No cached transactions|Cached analysis complete|failed|error|Error/.test(s);
    }, { timeout: 40000, interval: 400 });
    const result = await browser.execute(() => ({
      text: document.querySelector("#analysisStatus")?.textContent ?? "",
      state: document.querySelector("#analysisStatus")?.dataset.state ?? "",
      period: document.querySelector("#analysisTimeRange")?.value ?? "",
      statusI18n: document.querySelector("#analysisStatus")?.getAttribute("data-i18n"),
      run: document.querySelector("#analysisRun")?.disabled,
      exportsDisabled: [...document.querySelectorAll("#analysisExportCsv,#analysisExportHtml,#analysisExportPdf")].every(x => x.disabled),
      searchVisible: !!document.querySelector("#analysisSearch")?.getClientRects().length,
    }));
    assert.match(result.text, /No cached transactions found/, "empty cache must show explicit actionable status: " + JSON.stringify(result));
    assert.equal(result.state, "empty", JSON.stringify(result));
    assert.equal(result.statusI18n, null, "dynamic completion status must not be translated over");
    assert.equal(result.period, "90d", "i18n must preserve the selected time range");
    assert.equal(result.exportsDisabled, true, "empty report must never export fictitious results");
    assert.equal(result.run, false);
    console.log("R26_ANALYSIS_E2E=PASS manual_address=true real_time_range=true cached_empty_honest=true exports_disabled=true");
  });
});
