import assert from "node:assert/strict";
import {openBridgeSettings,openBridgeLiveMonitor,invoke} from "../helpers/tauri-app.mjs";

describe("Bridge tab ownership", () => {
  it("uses the selected network in Settings and Live Bridge Monitor", async () => {
    const native = await invoke("kgw_scoped_desktop_status_v1", {});
    for (const network of ["mainnet", "testnet10", "testnet13"]) {
      for (const open of [openBridgeSettings, openBridgeLiveMonitor]) {
        await open(network);
        const controls = await browser.$("#kgwRemoteSettings");
        await browser.waitUntil(async () => await controls.getAttribute("data-network") === network);
        const scoped = network === "testnet10" && Boolean(native.selected_profile);
        if (scoped) {
          await browser.waitUntil(async () => await controls.getAttribute("data-mode") === "scoped");
        }
        const toolbar = await browser.$(`[data-testid="kgw-bridge-start-${network}"]`);
        assert.equal(await toolbar.isDisplayed(), !scoped);
        assert.equal(await (await browser.$("#kgwScopedBridgeStart")).isDisplayed(), scoped);
        assert.equal(await (await browser.$("#kgwRemoteChooseScoped")).isDisplayed(), network === "testnet10");
      }
    }
    const after = await invoke("kgw_scoped_desktop_status_v1", {});
    assert.equal(after.selected_profile?.id, native.selected_profile?.id);
    assert.equal(after.controlled_miner_epoch, native.controlled_miner_epoch);
  });
});
