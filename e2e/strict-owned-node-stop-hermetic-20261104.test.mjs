import { test } from "node:test";
import assert from "node:assert/strict";
import { stopOwnedOfficialNodeOnce } from "./helpers/tauri-app.mjs";

const before = "parallel-owned-self-worker status;role=node;network=testnet10;pid=5252;running=true;rpc_ready=true";
const success = "parallel-owned-self-worker stopped;role=node;network=testnet10;pid=5252;running=false;graceful=true;forced=false;stop_outcome=STOPPED;exit_status=exit code: 0;evidence=official runtime shutdown joined;core_shutdown=true;core_join=true";

function withFakeBrowser(status = before, stop = success) {
  const calls = [];
  globalThis.browser = {
    async setTimeout(_options) {},
    async executeAsync(_callback, command, args) {
      calls.push({ command, args });
      if (command === "kgw_runtime_owner_status_v1") return { ok: true, value: status };
      if (command === "kgw_kgw_disable_network_v1") return { ok: true, value: stop };
      throw new Error("FAIL_CLOSED_UNEXPECTED_NATIVE_COMMAND:" + command);
    }
  };
  return calls;
}
function stops(calls) { return calls.filter(x=>x.command==="kgw_kgw_disable_network_v1"); }
function checks(calls) { return calls.filter(x=>x.command==="kgw_runtime_owner_status_v1"); }
const options={expectedPid:5252,timeoutMs:360000};

test("exact native owned Stop: one status preflight, one graceful Stop, matching PID",async()=>{
  const calls=withFakeBrowser();
  assert.equal(await stopOwnedOfficialNodeOnce("testnet10",options),success);
  assert.equal(checks(calls).length,1);
  assert.equal(stops(calls).length,1);
  assert.deepEqual(stops(calls)[0].args,{network:"testnet10",runtimeRole:"node"});
});
test("wrong PID refuses before any Stop",async()=>{
  const calls=withFakeBrowser(before.replace("pid=5252","pid=5253"));
  await assert.rejects(stopOwnedOfficialNodeOnce("testnet10",options),/owner PID changed/);
  assert.equal(stops(calls).length,0);
});
test("wrong network in status refuses before Stop",async()=>{
  const calls=withFakeBrowser(before.replace("network=testnet10","network=mainnet"));
  await assert.rejects(stopOwnedOfficialNodeOnce("testnet10",options),/different network/);
  assert.equal(stops(calls).length,0);
});
test("stopped worker refuses before Stop",async()=>{
  const calls=withFakeBrowser(before.replace("running=true","running=false"));
  await assert.rejects(stopOwnedOfficialNodeOnce("testnet10",options),/not running/);
  assert.equal(stops(calls).length,0);
});
test("a forced STOP never passes the attestation even if status is terminal",async()=>{
  const calls=withFakeBrowser(before,success.replace("forced=false","forced=true"));
  await assert.rejects(stopOwnedOfficialNodeOnce("testnet10",options),/forced Stop is not allowed/);
  assert.equal(stops(calls).length,1);
});
test("missing official core join cannot be accepted",async()=>{
  const calls=withFakeBrowser(before,success.replace("core_join=true","core_join=false"));
  await assert.rejects(stopOwnedOfficialNodeOnce("testnet10",options),/core_join=true/);
  assert.equal(stops(calls).length,1);
});
test("terminal pid mismatch cannot be accepted",async()=>{
  const calls=withFakeBrowser(before,success.replace("pid=5252","pid=9999"));
  await assert.rejects(stopOwnedOfficialNodeOnce("testnet10",options),/terminal proof PID mismatch/);
  assert.equal(stops(calls).length,1);
});
test("test-only timeouts must be explicit valid bounds",async()=>{
  const calls=withFakeBrowser();
  await assert.rejects(stopOwnedOfficialNodeOnce("testnet10",{expectedPid:5252,timeoutMs:10}),/bounded test command timeout/);
  await assert.rejects(stopOwnedOfficialNodeOnce("testnet10",{expectedPid:5252,timeoutMs:999999}),/bounded test command timeout/);
  assert.equal(calls.length,0);
});
test("bad official-network name cannot trigger a Stop",async()=>{
  const calls=withFakeBrowser();
  await assert.rejects(stopOwnedOfficialNodeOnce("fakechain",options),/invalid official node network/);
  assert.equal(calls.length,0);
});
