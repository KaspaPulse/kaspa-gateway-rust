// Negative-only timing isolation: Rust/Tauri Promise vs WDIO executeAsync transport.
// No node/bridge/miner or nonlocal RPC endpoint.
import assert from "node:assert/strict";
import path from "node:path";
import {artifactRoot,ensureDir,writeJson} from "../helpers/paths.mjs";
const report={kind:"R26_REMOTE_REJECTION_WEBVIEW_VS_WDIO_TIMING",started:new Date().toISOString(),endpoint:"127.0.0.1:19699",noNode:true,noBridge:true,noMining:true};
describe("R26 negative Remote RPC timing layers",function(){
 this.timeout(150000);
 it("separately measures in-WebView promise settlement and transport time",async()=>{
  try{
   await browser.setTimeout({script:45000});
   const start=performance.now();
   const result=await browser.executeAsync((endpoint,done)=>{
    const t=performance.now();
    const call=window.__TAURI__?.core?.invoke||window.__TAURI__?.invoke;
    if(typeof call!=="function"){done({reason:"Tauri invoke missing"});return;}
    Promise.resolve(call("kgw_probe_remote_rpc_v1",{network:"mainnet",endpoint}))
     .then(value=>done({unexpectedSuccess:value,inWebViewMs:performance.now()-t}))
     .catch(e=>done({error:String(e?.message||e),inWebViewMs:performance.now()-t}));
   },report.endpoint);
   report.wdioExecuteAsyncMs=performance.now()-start;
   report.webView=result;
   assert.equal(typeof result?.error,"string","closed localhost port unexpectedly accepted");
   assert.match(result.error,/TCP|RPC|connect|unavailable|deadline|exceeded|readiness/i);
   report.rustDeadlineVerifiedSeparately=true;
   report.status="PASS_NEGATIVE_REJECTED_WITH_LAYER_TIMINGS_RECORDED";
  }catch(e){report.error=String(e?.stack||e);throw e;}
  finally{
   report.finished=new Date().toISOString();
   await ensureDir(artifactRoot);
   await writeJson(path.join(artifactRoot,"remote-rejection-timing-layers.json"),report);
   console.log("R26_REMOTE_NEGATIVE_TIMING="+JSON.stringify(report));
  }
 });
});
