import assert from "node:assert/strict";
import { invoke } from "../helpers/tauri-app.mjs";

const address = String(process.env.KGW_R26_E2E_MINING_ADDRESS || "").trim();
const expectedTxid = String(process.env.KGW_R26_E2E_MINING_TXID || "").trim().toLowerCase();
const toSec = value => Math.floor(Date.parse(value) / 1000);
const start30 = toSec("2026-10-01T21:00:00Z"); // Oct 2 Riyadh
const end30 = toSec("2026-10-31T20:59:59Z");   // Oct 31 Riyadh
const narrowStart = toSec("2026-10-31T07:20:00Z");
const narrowEnd = toSec("2026-10-31T07:27:00Z");
const afterNarrow = toSec("2026-10-31T07:28:00Z");

function request(force, start_ts, end_ts, id, max_pages) {
  return {
    address, force, start_ts, end_ts,
    request_id: id, page_limit: 500, max_pages,
    tx_type: "coinbase", direction: "incoming", search_query: null
  };
}
async function grouped(start, end, search = null, limit = 20) {
  return await invoke("explorer_list_transactions_grouped_rust", {
    request: {
      address, start_ts: start, end_ts: end,
      tx_type: "coinbase", direction: "incoming", search_query: search,
      limit, offset: 0,
    }
  }, 30000);
}
function flatten(groups) {
  assert.ok(Array.isArray(groups), "grouped response is not an array");
  return groups.flatMap(group => Array.isArray(group.transactions) ? group.transactions : []);
}
async function refreshWithHeartbeat(req, budgetMs) {
  const launched = await browser.execute(payload => {
    const tauri = window.__TAURI__?.core?.invoke || window.__TAURI__?.invoke;
    if (typeof tauri !== "function") return false;
    const probe = { settled: false, ok: false, value: null, error: null, beats: 0 };
    window.__KGW_R26_SCOPE_PROBE = probe;
    let previous = performance.now();
    const beat = now => {
      if (probe.settled) return;
      if (now > previous) probe.beats++;
      previous = now;
      requestAnimationFrame(beat);
    };
    requestAnimationFrame(beat);
    Promise.resolve(tauri("explorer_transactions", {request: payload}))
      .then(value => { probe.value = value; probe.ok = true; probe.settled = true; },
            error => { probe.error = String(error?.message || error); probe.settled = true; });
    return true;
  }, req);
  assert.equal(launched, true, "Tauri API not accessible");
  let response = null;
  await browser.waitUntil(async () => {
    response = await browser.execute(() => {
      const probe = window.__KGW_R26_SCOPE_PROBE;
      return probe && {
        settled: probe.settled, ok: probe.ok,
        beats: probe.beats, value: probe.value, error: probe.error
      };
    });
    return response?.settled === true;
  }, {timeout: budgetMs, interval: 300, timeoutMsg: "bounded Explorer request did not settle"});
  assert.ok(response.beats >= 2, "frontend animation-frame heartbeat stalled");
  if (!response.ok) throw new Error("Explorer rejected bounded request: " + response.error);
  return response.value;
}

describe("R26 real mining Explorer date-scoped Fetch/Force, fail-closed", function () {
  this.timeout(8 * 60 * 1000);
  it("preserves remote 30-day scope and valid Coinbase while keeping UI responsive", async function () {
    assert.match(address, /^kaspa:[a-z0-9]+$/, "requires public mainnet address in E2E env");
    assert.match(expectedTxid, /^[0-9a-f]{64}$/, "requires known real accepted coinbase txid");
    const initial = await refreshWithHeartbeat(
      request(false, start30, end30, "r26-mining-30d-bounded", 2),
      130000
    );
    assert.equal(initial?.summary?.mode, "normal");
    assert.ok(initial?.summary?.pages <= 2, "bounded 30d Fetch exceeded 2 pages");
    assert.ok(initial?.db_rows_after > 0, "bounded real 30d Fetch stored no records");
    const laterBefore = flatten(await grouped(afterNarrow, end30));
    assert.ok(laterBefore.length > 0, "did not retain any recent out-of-narrow-range Coinbase record");
    const forced = await refreshWithHeartbeat(
      request(true, narrowStart, narrowEnd, "r26-mining-force-narrow-real", 4),
      130000
    );
    assert.equal(forced?.summary?.mode, "force");
    assert.ok(forced?.summary?.pages <= 4, "Force Fetch exceeded narrow page cap");
    const exact = flatten(await grouped(narrowStart, narrowEnd, expectedTxid, 20));
    assert.ok(exact.some(row =>
      String(row.txid || "").toLowerCase() === expectedTxid &&
      String(row.tx_type || "").toLowerCase() === "coinbase" &&
      String(row.direction || "").toLowerCase() === "incoming" &&
      Number(row.amount_sompi) === 206017223
    ), "known 2026-10-31 10:26+03 Coinbase payout was not listed");
    const laterAfter = flatten(await grouped(afterNarrow, end30));
    for (const record of laterBefore) {
      assert.ok(laterAfter.some(row => row.txid === record.txid),
        "scoped Force modified known-good record outside requested interval");
    }
    const ui = await browser.execute(() => ({
      title: document.title,
      hasExplorer: Boolean(document.getElementById("explorer")),
      hasMain: Boolean(document.body)
    }));
    assert.ok(ui.hasExplorer && ui.hasMain, "Explorer page unavailable after bounded Fetch+Force");
    console.log("R26_MINING_SCOPE_E2E=PASS real coinbase+scoped force+out-of-range persistence+RAF heartbeat");
  });
});
