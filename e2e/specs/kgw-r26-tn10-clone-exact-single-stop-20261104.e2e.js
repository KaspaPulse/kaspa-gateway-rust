import assert from "node:assert/strict";
import os from "node:os";
import path from "node:path";
import { artifactRoot, ensureDir, writeJson } from "../helpers/paths.mjs";
import { parseKeyValueLine } from "../helpers/assertions.mjs";
import {
  invoke, openNodeSettings, clickTestId, setControlValueByTestId,
  setControlCheckedByTestId, waitForOwnerStatus, waitForStopped
} from "../helpers/tauri-app.mjs";
import { waitUntil } from "../helpers/windows.mjs";

const network="testnet10";
const proof={
  gate:"R26_TESTNET10_EXISTING_RESEARCH_CLONE_SINGLE_IPC_STOP",
  started:new Date().toISOString(),
  dataRoot:process.env.KASPA_GATEWAY_DATA_DIR,
  stopAttemptCount:0,cpuMiningRequested:false,
  acceptedIfStopOutcomeContains:"graceful=true;forced=false;stop_outcome=STOPPED;core_shutdown=true;core_join=true",
  noProductionChanges:true,
  scope:"existing research clone only, not original Testnet10, not production",
  runtimeSnapshots:[]
};
describe("R26 actual research clone verified single owned IPC stop",function(){
  this.timeout(11*60*1000);
  before(async()=>{
    assert.ok(proof.dataRoot?.includes("runtime-e2e-tn10-ibd-clone-20261031"));
    assert.ok(os.freemem()>5*1024**3,"must have >5GiB host free RAM at setup");
    await ensureDir(artifactRoot);
  });
  it("starts owned official TN10 clone and requires Rust STOPPED attestation, never duplicate Stop",async()=>{
    let started=false;
    try{
      await openNodeSettings(network);
      assert.equal(await setControlValueByTestId("kgw-node-field-testnet10-ramScale","0.1"),"0.1");
      await setControlValueByTestId("kgw-node-field-testnet10-rpcListenHost","127.0.0.1");
      await setControlValueByTestId("kgw-node-field-testnet10-rpcListenPort","16210");
      await setControlCheckedByTestId("kgw-node-field-testnet10-listenEnabled",true);
      await waitUntil("verified localhost P2P editable",30000,200,async()=>browser.execute(()=>{
        const a=document.querySelector('[data-testid="kgw-node-field-testnet10-listenHost"]');
        const b=document.querySelector('[data-testid="kgw-node-field-testnet10-listenPort"]');
        return !!a&&!!b&&!a.disabled&&!b.disabled&&!a.readOnly&&!b.readOnly;
      }));
      await setControlValueByTestId("kgw-node-field-testnet10-listenHost","127.0.0.1");
      await setControlValueByTestId("kgw-node-field-testnet10-listenPort","16211");
      await clickTestId("kgw-node-start-testnet10");
      started=true;
      proof.owner=await waitForOwnerStatus({network,runtimeRole:"node",timeoutMs:120000});
      proof.ownerFields=parseKeyValueLine(proof.owner.status);
      assert.ok(proof.owner.pid>0);
      assert.equal(proof.ownerFields.cpu_enabled,"false","never mine before synced and DAA");
      assert.equal(proof.ownerFields.rpc_ready,"true");
      assert.equal(proof.ownerFields.rpc_network,"testnet-10");
      for(let i=0;i<4;i++){
        if(os.freemem()<3*1024**3){
          proof.memoryGuardTriggered=true;break;
        }
        proof.runtimeSnapshots.push({
          at:new Date().toISOString(),freeHostBytes:os.freemem(),
          fields:parseKeyValueLine(String(await invoke("kgw_runtime_owner_status_v1",
            {network,runtimeRole:"node"},30000)))
        });
        await browser.pause(8000);
      }
      proof.stopAttemptCount++;
      proof.stopRequestedAt=new Date().toISOString();
      proof.stopOutcome=String(await invoke("kgw_kgw_disable_network_v1",
        {network,runtimeRole:"node"},360000));
      proof.stopReceivedAt=new Date().toISOString();
      proof.stopped=await waitForStopped({network,runtimeRole:"node",timeoutMs:60000});
      assert.match(proof.stopOutcome,/graceful=true/);
      assert.match(proof.stopOutcome,/forced=false/);
      assert.match(proof.stopOutcome,/stop_outcome=STOPPED/);
      assert.match(proof.stopOutcome,/exit_status=exit code: 0/);
      assert.match(proof.stopOutcome,/core_shutdown=true/);
      assert.match(proof.stopOutcome,/core_join=true/);
      proof.result="PASS_EXACT_CLONE_RUST_GRACEFUL_OWNED_STOP";
    }catch(error){
      proof.error=String(error?.message||error);
      throw error;
    }finally{
      proof.finished=new Date().toISOString();
      proof.noDuplicateStop=proof.stopAttemptCount<=1;
      proof.shutdownAllNotInvokedToAvoidDuplicateStop=true;
      proof.nodeWasStarted=started;
      await writeJson(path.join(artifactRoot,"clone-single-stop-result.json"),proof);
      console.log("R26_CLONE_SINGLE_STOP_RESULT="+JSON.stringify(proof));
    }
    assert.equal(proof.stopAttemptCount,1);
    assert.equal(proof.result,"PASS_EXACT_CLONE_RUST_GRACEFUL_OWNED_STOP");
  });
});
