import assert from "node:assert/strict";
import os from "node:os";
import path from "node:path";
import { artifactRoot, ensureDir, writeJson } from "../helpers/paths.mjs";
import { parseKeyValueLine } from "../helpers/assertions.mjs";
import {
  clickTestId, invoke, openNodeSettings, setControlValueByTestId,
  setControlCheckedByTestId, shutdownAllRuntimeWorkers,
  stopRuntime, waitForOwnerStatus, waitForStopped
} from "../helpers/tauri-app.mjs";
import { waitUntil } from "../helpers/windows.mjs";

// R26 isolated Testnet10 sync qualification, no mining and no ASIC listeners.
// Bounded live probe, clean termination even on failure, evidence in a unique directory.
const NETWORK = "testnet10";
const observed = {
  gate: "R26_TESTNET10_SYNC_LIVE_PROBE",
  started: new Date().toISOString(),
  samples: [],
  cpuMiningRequested: false,
  portProfile: { rpc: 16210, p2p: 16211 },
  noProductionChanges: true
};
describe("R26 bounded isolated Testnet10 synchronization", function () {
  this.timeout(8 * 60 * 1000);
  before(async () => {
    await ensureDir(artifactRoot);
    assert.ok(process.env.KASPA_GATEWAY_DATA_DIR?.includes("runtime-e2e-isolated-20261029"), "isolated data root required");
    await shutdownAllRuntimeWorkers();
  });
  it("requires fresh RPC and actual synced=true before authorizing live CPU hashing", async () => {
    let started = false;
    let lastFields = {};
    try {
      assert.ok(os.freemem() > 2 * 1024 ** 3, "insufficient free RAM for isolated sync");
      await openNodeSettings(NETWORK);
      await setControlValueByTestId("kgw-node-field-testnet10-rpcListenHost", "127.0.0.1");
      await setControlValueByTestId("kgw-node-field-testnet10-rpcListenPort", "16210");
      await setControlCheckedByTestId("kgw-node-field-testnet10-listenEnabled", true);
      await waitUntil("testnet P2P controls editable", 30000, 200, async () => browser.execute(() => {
        const host = document.querySelector('[data-testid="kgw-node-field-testnet10-listenHost"]');
        const port = document.querySelector('[data-testid="kgw-node-field-testnet10-listenPort"]');
        return Boolean(host && port && !host.disabled && !port.disabled && !host.readOnly && !port.readOnly);
      }));
      await setControlValueByTestId("kgw-node-field-testnet10-listenHost", "127.0.0.1");
      await setControlValueByTestId("kgw-node-field-testnet10-listenPort", "16211");
      await clickTestId("kgw-node-start-testnet10");
      started = true;
      observed.owner = await waitForOwnerStatus({ network: NETWORK, runtimeRole: "node", timeoutMs: 120000 });
      const deadline = Date.now() + 180000;
      while (Date.now() < deadline) {
        const line = String(await invoke("kgw_runtime_owner_status_v1", { network: NETWORK, runtimeRole: "node" }, 30000));
        const f = parseKeyValueLine(line);
        lastFields = f;
        const sample = { observedAt: new Date().toISOString(), rpcReady: f.rpc_ready, synced: f.synced,
          semanticReadiness: f.semantic_readiness, virtualDaaScore: f.virtual_daa_score,
          observationState: f.observation_state, pid: f.pid, cpuEnabled: f.cpu_enabled };
        observed.samples.push(sample);
        if (f.synced === "true" && f.rpc_ready === "true" && f.observation_state === "fresh") {
          observed.result = "SYNCED_VERIFIED";
          return;
        }
        await browser.pause(4500);
      }
      observed.result = "UNSYNCED_HOLD";
      throw new Error("TESTNET10_SYNC_NOT_ATTESTED: no fresh synced=true within bounded probe; CPU mining not authorized; last DAA=" + (lastFields.virtual_daa_score || "unknown"));
    } finally {
      observed.finished = new Date().toISOString();
      observed.lastFields = lastFields;
      if (started) {
        try { await stopRuntime(NETWORK, "node"); observed.stopRequested = true; }
        catch (e) { observed.stopError = String(e?.message || e); }
        try { await waitForStopped({ network: NETWORK, runtimeRole: "node", timeoutMs: 45000 }); observed.stopped = true; }
        catch (e) { observed.stopped = false; observed.stopVerifyError = String(e?.message || e); }
      }
      observed.shutdownResult = await shutdownAllRuntimeWorkers();
      await writeJson(path.join(artifactRoot, "testnet10-sync-canary.json"), observed);
    }
  });
});
