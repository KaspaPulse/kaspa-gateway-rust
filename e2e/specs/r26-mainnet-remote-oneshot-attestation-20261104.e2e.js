// R26 Mainnet Remote is a one-shot identity probe, NOT persistent Remote mode.
import assert from "node:assert/strict";
import path from "node:path";
import { artifactRoot, ensureDir, writeJson } from "../helpers/paths.mjs";
import { parseKeyValueLine } from "../helpers/assertions.mjs";
import { waitForPort } from "../helpers/windows.mjs";
import {
  clickTestId, invoke, openNodeSettings,
  setControlCheckedByTestId, setControlValueByTestId,
  waitForOwnerStatus, waitForStopped, stopOwnedOfficialNodeOnce
} from "../helpers/tauri-app.mjs";

const network="mainnet",rpc=19610,p2p=19611;
const result={kind:"R26_MAINNET_READONLY_REMOTE_GUARDED_IDENTITY",network,rpc,p2p,
  started:new Date().toISOString(),noCpuMining:true,nodeStopAttempts:0,
  probeCreatesLocalCore:false,persistentRemoteReadyClaim:false};
async function save() {
  await ensureDir(artifactRoot);
  await writeJson(path.join(artifactRoot,"remote-rpc-one-shot-attestation.json"),result);
}
describe("R26 Remote one-shot Mainnet identity, negative mismatch and absent RPC",function(){
  this.timeout(9*60*1000);
  it("attests only a genuine owned Mainnet RPC endpoint without claiming Remote session",async()=>{
    let nodePid=0,nodeRequested=false;
    try {
      await openNodeSettings(network);
      await setControlValueByTestId("kgw-node-field-mainnet-ramScale","0.1");
      await setControlValueByTestId("kgw-node-field-mainnet-rpcListenHost","127.0.0.1");
      await setControlValueByTestId("kgw-node-field-mainnet-rpcListenPort",String(rpc));
      await setControlCheckedByTestId("kgw-node-field-mainnet-listenEnabled",true);
      await browser.waitUntil(()=>browser.execute(()=>{
        const h=document.querySelector('[data-testid="kgw-node-field-mainnet-listenHost"]');
        const p=document.querySelector('[data-testid="kgw-node-field-mainnet-listenPort"]');
        return h&&p&&!h.disabled&&!p.disabled&&!h.readOnly&&!p.readOnly;
      }),{timeout:25000,interval:200});
      await setControlValueByTestId("kgw-node-field-mainnet-listenHost","127.0.0.1");
      await setControlValueByTestId("kgw-node-field-mainnet-listenPort",String(p2p));
      await clickTestId("kgw-node-start-mainnet");
      nodeRequested=true;
      const node=await waitForOwnerStatus({network,runtimeRole:"node",timeoutMs:130000});
      nodePid=node.pid;
      const fields=parseKeyValueLine(node.status);
      assert.equal(fields.rpc_network,"mainnet");
      assert.equal(fields.rpc_ready,"true");
      assert.equal(fields.cpu_enabled,"false");
      await waitForPort("127.0.0.1",rpc,15000);
      result.node={pid:nodePid,rpc:fields.rpc,network:fields.rpc_network,synced:fields.synced};

      const before=performance.now();
      const proof=await invoke("kgw_probe_remote_rpc_v1",{network,endpoint:`127.0.0.1:${rpc}`},30000);
      result.goodProbe={proof,elapsed_ms:performance.now()-before};
      assert.equal(proof.observed_network_id,"mainnet");
      assert.equal(proof.expected_network_id,"mainnet");
      assert.equal(proof.attestation_scope,"one-shot-read-only");
      assert.equal(proof.persistent_connection,false);
      assert.equal(proof.local_core_started,false);
      assert.equal(proof.network,"Mainnet"); // Rust KgwNetwork enum serialization

      const failProbe=async (targetNetwork,targetPort)=>{
        const started=performance.now();
        try {
          await invoke("kgw_probe_remote_rpc_v1",
            {network:targetNetwork,endpoint:`127.0.0.1:${targetPort}`},30000);
          throw new Error("FAIL_CLOSED_INVALID_RPC_WAS_ACCEPTED");
        }catch(error){
          const message=String(error?.message||error);
          if(message.includes("FAIL_CLOSED_INVALID_RPC_WAS_ACCEPTED"))throw error;
          return {error:message.slice(0,800),elapsed_ms:performance.now()-started};
        }
      };
      result.wrongNetwork=await failProbe("testnet10",rpc);
      assert.match(result.wrongNetwork.error,/network mismatch|expected_network|testnet-10/i);
      result.closedPort=await failProbe("mainnet",19699);
      assert.ok(result.closedPort.elapsed_ms<9000,JSON.stringify(result.closedPort));
      result.tn13=await failProbe("testnet13",rpc);
      assert.match(result.tn13.error,/Testnet13|experimental|feature/i);
      result.status="PASS_BOUNDED_ONESHOT_RPC_IDENTITY_NO_REMOTE_READY_CLAIM";
    }catch(e){
      result.error=String(e?.stack||e);
      throw e;
    }finally {
      if(nodeRequested){
        result.nodeStopAttempts++;
        try {
          if(nodePid){
            const stopped=String(await stopOwnedOfficialNodeOnce(network,{expectedPid:nodePid,timeoutMs:240000}));
            result.nodeStopReceipt=stopped;
          } else {
            result.nodeStopReceipt=String(await invoke("kgw_kgw_disable_network_v1",{network,runtimeRole:"node"},240000));
          }
          await waitForStopped({network,runtimeRole:"node",timeoutMs:30000});
        }catch(error){result.nodeStopError=String(error);}
      }
      result.finished=new Date().toISOString();
      await save();
      console.log("R26_REMOTE_PROBE_REAL_E2E="+JSON.stringify(result));
    }
    assert.equal(result.status,"PASS_BOUNDED_ONESHOT_RPC_IDENTITY_NO_REMOTE_READY_CLAIM");
    assert.ok(!result.nodeStopError);
    assert.match(result.nodeStopReceipt,/core_join=true/);
  });
});
