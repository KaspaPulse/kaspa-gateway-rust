import assert from "node:assert/strict";
import os from "node:os";
import path from "node:path";
import { artifactRoot, ensureDir, writeJson } from "../helpers/paths.mjs";
import { parseKeyValueLine } from "../helpers/assertions.mjs";
import {
  clickTestId, invoke, openNodeSettings, setControlValueByTestId,
  setControlCheckedByTestId, shutdownAllRuntimeWorkers,
  stopRuntime, waitForOwnerStatus, waitForStopped, rawTextFromReport
} from "../helpers/tauri-app.mjs";
import { waitUntil } from "../helpers/windows.mjs";

const network = "testnet10";
const evidence = {
  gate: "R26_TESTNET10_PORT45455_CLONE_OWNED_MEMORY_3MIN",
  started: new Date().toISOString(),
  dataRoot: process.env.KASPA_GATEWAY_DATA_DIR,
  cpuMiningRequested: false,
  previousAcceptedIbdPercent: 59,
  previousAcceptedProcessedBlockHeaders: 694220,
  previousSafeRam025IbdPercent: 26,
  previousRam025ExtendedIbdPercentBeforeMemoryGuard: 75,
  previousRam025ExtendedProcessedHeaders: 835895,
  maximumRuntimeMinutes: 3,
  samples: [],
  noProductionChanges: true,
  note: "Diagnostic collection PASS does not imply synced or CPU hashing PASS"
};
describe("R26 Testnet10 3min clone owned process memory on qualified WebDriver port", function () {
  this.timeout(9 * 60 * 1000);
  before(async () => {
    assert.ok(process.env.KASPA_GATEWAY_DATA_DIR?.includes("runtime-e2e-tn10-ibd-clone-20261031"), "verified clone data only");
    assert.ok(os.freemem() > 2 * 1024 ** 3, "memory guard");
    await ensureDir(artifactRoot);
    await shutdownAllRuntimeWorkers();
  });
  it("captures live P2P/IBD logs plus fresh RPC, without unsynced mining", async () => {
    let started = false;
    try {
      await openNodeSettings(network);
      const selectedRamScale = await setControlValueByTestId("kgw-node-field-testnet10-ramScale", "0.1");
      assert.equal(selectedRamScale, "0.1", "Testnet10 RAM scale did not retain safe resource limit");
      evidence.requestedRamScale = 0.1;
      await setControlValueByTestId("kgw-node-field-testnet10-rpcListenHost", "127.0.0.1");
      await setControlValueByTestId("kgw-node-field-testnet10-rpcListenPort", "16210");
      await setControlCheckedByTestId("kgw-node-field-testnet10-listenEnabled", true);
      await waitUntil("P2P controls editable", 30000, 200, async () => browser.execute(() => {
        const host = document.querySelector('[data-testid="kgw-node-field-testnet10-listenHost"]');
        const port = document.querySelector('[data-testid="kgw-node-field-testnet10-listenPort"]');
        return Boolean(host && port && !host.disabled && !port.disabled && !host.readOnly && !port.readOnly);
      }));
      await setControlValueByTestId("kgw-node-field-testnet10-listenHost", "127.0.0.1");
      await setControlValueByTestId("kgw-node-field-testnet10-listenPort", "16211");
      await clickTestId("kgw-node-start-testnet10");
      started = true;
      evidence.owner = await waitForOwnerStatus({ network, runtimeRole: "node", timeoutMs: 120000 });
      const deadline = Date.now() + 3 * 60 * 1000;
      while (Date.now() < deadline) {
        assert.ok(os.freemem() > 2 * 1024 ** 3, "memory safety threshold breached; must stop own node");
        const fields = parseKeyValueLine(String(await invoke("kgw_runtime_owner_status_v1", { network, runtimeRole: "node" }, 30000)));
        const report = await invoke("kgw_kgw_runtime_logs_v1", { network, runtimeRole: "node", bridgeInstanceId: "" }, 30000);
        const raw = rawTextFromReport(report);
        const lines = raw.split(/\r?\n/).filter(Boolean);
        const noteworthy = lines.filter(line => /IBD|prun|proof|peer|connect|fail|error|warn|sync|block|DAA|timeout|bann/i.test(line));
        const validationMatches = [...raw.matchAll(/Validating level (\d+) from the pruning point proof/g)];
        const latestProofLevel = validationMatches.at(-1)?.[1] ?? null;
        const segmentMatches = [...raw.matchAll(/Downloaded (\d+) headers from the pruning point chain segment/g)];
        const latestSegmentHeaders = segmentMatches.length ? Number(segmentMatches.at(-1)[1]) : null;
        evidence.maximumSegmentHeaders = Math.max(evidence.maximumSegmentHeaders || 0, latestSegmentHeaders || 0);
        const ibdMatches = [...raw.matchAll(/IBD:\s*Processed\s+(\d+)\s+block headers\s*\((\d+)%\)/g)];
        const latestIbd = ibdMatches.at(-1);
        const latestProcessedBlockHeaders = latestIbd ? Number(latestIbd[1]) : null;
        const latestIbdPercent = latestIbd ? Number(latestIbd[2]) : null;
        evidence.maximumProcessedBlockHeaders = Math.max(evidence.maximumProcessedBlockHeaders || 0, latestProcessedBlockHeaders || 0);
        evidence.maximumIbdPercent = Math.max(evidence.maximumIbdPercent || 0, latestIbdPercent || 0);
        const sample = {
          time: new Date().toISOString(),
          latestProofLevel, latestSegmentHeaders, maximumSegmentHeaders: evidence.maximumSegmentHeaders,
          latestProcessedBlockHeaders, latestIbdPercent,
          maximumProcessedBlockHeaders: evidence.maximumProcessedBlockHeaders,
          maximumIbdPercent: evidence.maximumIbdPercent,
          physicalFreeMemoryBytes: os.freemem(),
          rpcReady: fields.rpc_ready, synced: fields.synced, daa: fields.virtual_daa_score,
          semantic: fields.semantic_readiness, observation: fields.observation_state,
          cpuEnabled: fields.cpu_enabled, cpuHashesTried: fields.cpu_hashes_tried,
          logEntryCount: Array.isArray(report?.entries) ? report.entries.length : 0,
          loggedLines: lines.length,
          ibdMentions: (raw.match(/IBD/gi) || []).length,
          pruningMentions: (raw.match(/prun/gi) || []).length,
          peerMentions: (raw.match(/peer/gi) || []).length,
          errors: noteworthy.filter(line => !line.includes("KGW_RUNTIME_OBSERVATION_V1") && /\[(?:ERROR|WARN)\]|\bfailed\b|\bpanic\b|\btimeout\b|\bbanned\b/i.test(line)).slice(-8),
          recent: noteworthy.slice(-18).map(line => line.slice(0, 600))
        };
        evidence.samples.push(sample);
        if (evidence.samples.length % 12 === 0) {
          await writeJson(path.join(artifactRoot, "ibd-diagnostic-progress.json"), evidence);
        }
        if (fields.synced === "true" && fields.rpc_ready === "true" && fields.observation_state === "fresh" && Number(fields.virtual_daa_score) > 0) {
          evidence.result = "SYNCED_VERIFIED";
          break;
        }
        await browser.pause(10000);
      }
      evidence.result ||= "IBD_DIAGNOSTIC_COLLECTED_UNSYNCED_HOLD";
      assert.ok(evidence.samples.length >= 2, "insufficient diagnostic samples");
    } finally {
      evidence.finished = new Date().toISOString();
      if (started) {
        try { await stopRuntime(network, "node"); evidence.stopRequested = true; }
        catch (error) { evidence.stopError = String(error?.message || error); }
        try { await waitForStopped({network, runtimeRole:"node", timeoutMs:45000}); evidence.stopped = true; }
        catch (error) { evidence.stopped = false; evidence.stopVerifyError = String(error?.message || error); }
      }
      evidence.shutdownResult = await shutdownAllRuntimeWorkers();
      await writeJson(path.join(artifactRoot, "ibd-diagnostic.json"), evidence);
      assert.equal(evidence.stopped, true, "isolated test-owned node did not stop");
    }
  });
});
