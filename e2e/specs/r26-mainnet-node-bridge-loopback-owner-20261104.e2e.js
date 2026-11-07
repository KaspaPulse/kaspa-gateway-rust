import assert from "node:assert/strict";
import path from "node:path";
import { artifactRoot, ensureDir, writeJson } from "../helpers/paths.mjs";
import { parseKeyValueLine } from "../helpers/assertions.mjs";
import { waitForPort } from "../helpers/windows.mjs";
import {
  clickTestId, invoke, openNodeSettings, openBridgeSettings,
  readBridgeRuntimeSelection, setControlCheckedByTestId,
  setControlValueById, setControlValueByTestId,
  waitForOwnerStatus, waitForStopped, stopOwnedOfficialNodeOnce
} from "../helpers/tauri-app.mjs";

const network="mainnet", rpc=19110,p2p=19111,stratum=19566;
const proof={gate:"R26_MAINNET_NEW_WINDOWS_NODE_EXTERNAL_BRIDGE_LOOPBACK",noMining:true,
  isolated:true,rpc,p2p,stratum,started:new Date().toISOString(),nodeStopAttempts:0,bridgeStopAttempts:0};
const ports=[rpc,p2p,stratum];
async function save(){await ensureDir(artifactRoot);await writeJson(path.join(artifactRoot,"mainnet-loopback-node-bridge.json"),proof);}
describe("Mainnet official same-EXE node+bridge isolated real owner",function(){
  this.timeout(12*60*1000);
  it("starts authenticated Mainnet node and a bridge only if runtime evidence is truly live",async()=>{
    let nodePid=0,bridgePid=0,nodeStarted=false,bridgeStarted=false;
    try{
      await openNodeSettings(network);
      await setControlValueByTestId("kgw-node-field-mainnet-ramScale","0.1");
      await setControlValueByTestId("kgw-node-field-mainnet-rpcListenHost","127.0.0.1");
      await setControlValueByTestId("kgw-node-field-mainnet-rpcListenPort",String(rpc));
      await setControlCheckedByTestId("kgw-node-field-mainnet-listenEnabled",true);
      await browser.waitUntil(()=>browser.execute(()=>{
        const a=document.querySelector('[data-testid="kgw-node-field-mainnet-listenHost"]');
        const b=document.querySelector('[data-testid="kgw-node-field-mainnet-listenPort"]');
        return a&&b&&!a.disabled&&!b.disabled&&!a.readOnly&&!b.readOnly;
      }),{timeout:20000,interval:200});
      await setControlValueByTestId("kgw-node-field-mainnet-listenHost","127.0.0.1");
      await setControlValueByTestId("kgw-node-field-mainnet-listenPort",String(p2p));
      await clickTestId("kgw-node-start-mainnet");
      nodeStarted=true;
      const owner=await waitForOwnerStatus({network,runtimeRole:"node",timeoutMs:130000});
      nodePid=owner.pid;
      const fields=parseKeyValueLine(owner.status);
      proof.node={pid:nodePid,fields};
      assert.equal(String(fields.cpu_enabled),"false","Mainnet CPU mining forbidden");
      assert.equal(String(fields.rpc_network),"mainnet","exact network identity required");
      assert.equal(String(fields.rpc_ready),"true","actual native RPC readiness");
      await waitForPort("127.0.0.1",rpc,10000);
      await waitForPort("127.0.0.1",p2p,10000);
      await save();

      await openBridgeSettings(network);
      await setControlValueByTestId("kgw-bridge-field-mainnet-kaspadAddress",`127.0.0.1:${rpc}`);
      const selection=await readBridgeRuntimeSelection(network);
      assert.ok(selection.bridgeInstanceId,"Mainnet must have separately configurable Stratum instance");
      await setControlValueById(`bridge-mainnet-instancePort-${selection.bridgeInstanceId}`,String(stratum));
      await clickTestId("kgw-bridge-start-mainnet");
      bridgeStarted=true;
      const bridge=await waitForOwnerStatus({network,runtimeRole:"bridge",timeoutMs:120000});
      bridgePid=bridge.pid;
      const bfields=parseKeyValueLine(bridge.status);
      proof.bridge={pid:bridgePid,fields:bfields};
      assert.equal(String(bfields.rpc_network),"mainnet","Bridge must use Mainnet RPC");
      assert.match(String(bfields.node_mode),/external/i,"bridge must be external-node mode");
      await waitForPort("127.0.0.1",stratum,10000);
      proof.result="PASS_MAINNET_REAL_RPC_P2P_AND_LOCAL_STRATUM";
    }catch(e){
      proof.error=String(e?.stack||e);
      throw e;
    }finally{
      proof.stopReceipts=[];
      if(bridgeStarted){
        proof.bridgeStopAttempts++;
        try{
          const receipt=String(await invoke("kgw_kgw_disable_network_v1",{network,runtimeRole:"bridge"},360000));
          proof.stopReceipts.push({role:"bridge",receipt});
          await waitForStopped({network,runtimeRole:"bridge",timeoutMs:45000});
        }catch(e){proof.stopReceipts.push({role:"bridge",error:String(e)});}
      }
      if(nodeStarted){
        proof.nodeStopAttempts++;
        try{
          if(nodePid){
            const receipt=await stopOwnedOfficialNodeOnce(network,{expectedPid:nodePid,timeoutMs:360000});
            proof.stopReceipts.push({role:"node",receipt});
          }else{
            const receipt=String(await invoke("kgw_kgw_disable_network_v1",{network,runtimeRole:"node"},360000));
            proof.stopReceipts.push({role:"node",receipt});
          }
          await waitForStopped({network,runtimeRole:"node",timeoutMs:45000});
        }catch(e){proof.stopReceipts.push({role:"node",error:String(e)});}
      }
      proof.finished=new Date().toISOString();
      await save();
      console.log("R26_MAINNET_REAL_NODE_BRIDGE_RESULT="+JSON.stringify(proof));
    }
    assert.equal(proof.result,"PASS_MAINNET_REAL_RPC_P2P_AND_LOCAL_STRATUM");
    assert.ok(proof.stopReceipts.every(x=>!x.error),"all started owners stopped without error");
  });
});
