import assert from "node:assert/strict";
import os from "node:os";
import path from "node:path";
import { artifactRoot, ensureDir, writeJson } from "../helpers/paths.mjs";
import { parseKeyValueLine } from "../helpers/assertions.mjs";
import {
  invoke, openNodeSettings, clickTestId, setControlValueByTestId,
  setControlCheckedByTestId, waitForOwnerStatus, waitForStopped,
  shutdownAllRuntimeWorkers,stopOwnedOfficialNodeOnce
} from "../helpers/tauri-app.mjs";
import { waitUntil } from "../helpers/windows.mjs";

const network="testnet10";
const proof={gate:"R26_TN10_GENERATED_STRICT_HELPER_REAL_NATIVE_STOP",cpuMiningRequested:false,
  dataRoot:process.env.KASPA_GATEWAY_DATA_DIR,started:new Date().toISOString(),
  noProductionChanges:true,ownerStopAttemptCount:0};

describe("R26 Testnet10 generated helper real single owned stop",function(){
  this.timeout(11*60*1000);
  before(async()=>{
    assert.ok(process.env.KASPA_GATEWAY_DATA_DIR?.endsWith("runtime-e2e-tn10-strict-helper-port45455-20261104"));
    assert.ok(os.freemem()>3*1024**3);
    await ensureDir(artifactRoot);
    const previous=await shutdownAllRuntimeWorkers();
    assert.match(String(previous),/stopped=0/);
  });
  it("starts only fresh test node and proves a single explicit stop outcome",async()=>{
    let started=false;
    let stopRequested=false;
    try{
      await openNodeSettings(network);
      assert.equal(await setControlValueByTestId("kgw-node-field-testnet10-ramScale","0.1"),"0.1");
      await setControlValueByTestId("kgw-node-field-testnet10-rpcListenHost","127.0.0.1");
      await setControlValueByTestId("kgw-node-field-testnet10-rpcListenPort","16210");
      await setControlCheckedByTestId("kgw-node-field-testnet10-listenEnabled",true);
      await waitUntil("fresh P2P editable",30000,200,async()=>browser.execute(()=>{
        const x=document.querySelector('[data-testid="kgw-node-field-testnet10-listenHost"]');
        return !!x&&!x.disabled&&!x.readOnly;
      }));
      await setControlValueByTestId("kgw-node-field-testnet10-listenHost","127.0.0.1");
      await setControlValueByTestId("kgw-node-field-testnet10-listenPort","16211");
      await clickTestId("kgw-node-start-testnet10");
      started=true;
      proof.owner=await waitForOwnerStatus({network,runtimeRole:"node",timeoutMs:120000});
      assert.ok(proof.owner.pid>0);
      proof.initialStatus=parseKeyValueLine(proof.owner.status);
      assert.equal(proof.initialStatus.cpu_enabled,"false","CPU miner must remain disabled");
      stopRequested=true;
      proof.ownerStopAttemptCount++;
      proof.stopOutcome=String(await stopOwnedOfficialNodeOnce(network,{expectedPid:proof.owner.pid,timeoutMs:360000}));
      proof.stopResult=await waitForStopped({network,runtimeRole:"node",timeoutMs:120000});
      assert.match(proof.stopOutcome,/graceful=true/,"actual owned Stop must be graceful");
      assert.match(proof.stopOutcome,/forced=false/,"real DB Stop must not force-kill");
      assert.match(proof.stopOutcome,/stop_outcome=STOPPED/,"exact STOPPED outcome required");
      proof.result="VERIFIED_GRACEFUL_SINGLE_STOP_WITH_TERMINAL_STATUS";
    }finally{
      proof.finished=new Date().toISOString();
      if(started&&!stopRequested){
        stopRequested=true;proof.ownerStopAttemptCount++;
        try{proof.fallbackStop=String(await invoke("kgw_kgw_disable_network_v1",
          {network,runtimeRole:"node"},180000));}
        catch(error){proof.fallbackError=String(error?.message||error);}
      }
      proof.shutdownAllResult=stopRequested&&proof.result!=="VERIFIED_GRACEFUL_SINGLE_STOP_WITH_TERMINAL_STATUS" ? "SKIPPED_NO_SECOND_STOP_WHILE_UNKNOWN" : await shutdownAllRuntimeWorkers();
      await writeJson(path.join(artifactRoot,"single-owned-stop-result.json"),proof);
    }
    assert.equal(proof.ownerStopAttemptCount,1,"do not issue duplicate Stop");
    assert.equal(proof.result,"VERIFIED_GRACEFUL_SINGLE_STOP_WITH_TERMINAL_STATUS");
  });
});
