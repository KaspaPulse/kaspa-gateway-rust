// Diagnostic: initiate Tauri IPC from synchronous WebDriver execute and poll DOM state.
// Never starts a node, bridge, miner or public listener.
import assert from "node:assert/strict";
import path from "node:path";
import {artifactRoot,ensureDir,writeJson} from "../helpers/paths.mjs";
const report={kind:"R26_REMOTE_DOM_POLL_IPC_REJECTION_TIMING",started:new Date().toISOString(),noNode:true,noMining:true};
describe("R26 Remote IPC timing without executeAsync",function(){
 this.timeout(120000);
 it("captures in-WebView elapsed and WDIO polling elapsed for closed loopback port",async()=>{
  try{
   const start=performance.now();
   await browser.execute(()=>{
    const t=performance.now();
    window.__R26_NEGATIVE_REMOTE_TIMING={phase:"pending",startedMs:t};
    try{
     const core=window.__TAURI__?.core?.invoke||window.__TAURI__?.invoke;
     if(typeof core!=="function"){window.__R26_NEGATIVE_REMOTE_TIMING={phase:"missing"};return;}
     Promise.resolve(core("kgw_probe_remote_rpc_v1",{network:"mainnet",endpoint:"127.0.0.1:19699"}))
      .then(v=>window.__R26_NEGATIVE_REMOTE_TIMING={phase:"unexpected-success",elapsedMs:performance.now()-t,value:String(v).slice(0,300)})
      .catch(e=>window.__R26_NEGATIVE_REMOTE_TIMING={phase:"rejected",elapsedMs:performance.now()-t,error:String(e?.message||e)});
    }catch(e){window.__R26_NEGATIVE_REMOTE_TIMING={phase:"caught-sync",elapsedMs:performance.now()-t,error:String(e)};}
   });
   await browser.waitUntil(async()=>{
     const x=await browser.execute(()=>window.__R26_NEGATIVE_REMOTE_TIMING);
     return x?.phase!=="pending";
   },{timeout:30000,interval:200,timeoutMsg:"negative RPC did not settle within 30s"});
   report.webView=await browser.execute(()=>window.__R26_NEGATIVE_REMOTE_TIMING);
   report.wdioTotalMs=performance.now()-start;
   assert.equal(report.webView.phase,"rejected",JSON.stringify(report.webView));
   assert.ok(report.webView.elapsedMs<9000,JSON.stringify(report));
   report.status="PASS_WEBVIEW_REJECTION_BOUNDED";
  }catch(e){report.error=String(e?.stack||e);throw e;}
  finally{
   report.finished=new Date().toISOString();
   await ensureDir(artifactRoot);
   await writeJson(path.join(artifactRoot,"remote-dom-poll-layered-timing.json"),report);
   console.log("R26_REMOTE_DOM_POLL_TIMING="+JSON.stringify(report));
  }
 });
});
