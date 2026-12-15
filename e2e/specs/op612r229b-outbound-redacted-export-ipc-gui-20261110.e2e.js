// OP612R229B: real Tauri IPC through patched, isolated Windows candidate.
// NO production application, no production DB, no remote RPC/admin calls.
import assert from "node:assert/strict";
import {mkdir,writeFile,readFile,stat} from "node:fs/promises";
import path from "node:path";
const ROOT=process.env.KASPA_GATEWAY_DATA_DIR;
const ART=process.env.KGW_ZERO_TOUCH_ARTIFACT_DIR;
const stages=[];
const prefix="op612r229b-patched-ipc-";
function req(format,outputPath,clientTable=null){
  return {reportType:"Transactions",format,outputPath,addressFilter:null,
          timeRange:"all",limit:50,locale:"en-US",clientTable};
}
async function invoke(cmd,args,{shouldReject=false,reason=""}={}){
  await browser.execute((c,a)=>{
    window.__R112_PENDING={done:false,ok:false,result:null,error:""};
    Promise.resolve(window.__TAURI__.core.invoke(c,a)).then(
       result=>{Object.assign(window.__R112_PENDING,{done:true,ok:true,result});},
       error=>{Object.assign(window.__R112_PENDING,{done:true,ok:false,error:String(error)});}
    );
  },cmd,args);
  await browser.waitUntil(()=>browser.execute(()=>window.__R112_PENDING?.done===true),
    {timeout:30000,interval:150,timeoutMsg:"R112 native IPC hung: "+cmd});
  const response=JSON.parse(await browser.execute(()=>JSON.stringify(window.__R112_PENDING)));
  if(shouldReject){
    assert.equal(response.ok,false,cmd+" was unexpectedly accepted");
    if(reason)assert.match(response.error,new RegExp(reason));
  }else{
    assert.equal(response.ok,true,cmd+" rejected valid request: "+response.error);
  }
  return response;
}
describe("OP612R229B patched Tauri native IPC and exclusive export GUI",function(){
  this.timeout(240000);
  before(async()=>{
    assert.equal(path.basename(ROOT),"OP612R13_ISOLATED_DATA_ROOT");
    assert.match(process.env.KGW_OP612R13_HTTP_URL,/^http:\/\/127\.0\.0\.1:\d{1,5}$/);
    await mkdir(path.join(ROOT,"exports"),{recursive:true});
    await mkdir(ART,{recursive:true});
    await browser.waitUntil(()=>browser.execute(()=>typeof window.__TAURI__?.core?.invoke==="function"),
      {timeout:45000,interval:200});
  });
  after(async()=>{await writeFile(path.join(ART,"op612r229b-patched-native-proof.json"),
    JSON.stringify({status:stages.length>=12?"PASS_R112_NATIVE_PATCHED_GUI_EXERCISE":"HOLD_R112_PARTIAL",stages},null,2),"utf8");});
  it("rejects oversize string BEFORE typed export command and without file write",async()=>{
    const out=path.join(ROOT,"exports",prefix+"oversize.csv");
    const response=await invoke("export_report",{request:req("csv",out,{
      title:"Bounded",headers:["Value"],rows:[["X".repeat(16400)]]})},
      {shouldReject:true,reason:"EXPORT_IPC_STRING_BUDGET_EXCEEDED"});
    await assert.rejects(stat(out),{code:"ENOENT"});
    stages.push({stage:"ipc_string_limit",error:response.error});
  });
  it("rejects deeply nested JSON without allocating an export",async()=>{
    let nested=null;
    for(let i=0;i<18;i++)nested=[nested];
    const out=path.join(ROOT,"exports",prefix+"deep.csv");
    const response=await invoke("export_preview",{request:{...req("csv",out),unexpected:nested}},
      {shouldReject:true,reason:"EXPORT_IPC_DEPTH_BUDGET_EXCEEDED"});
    await assert.rejects(stat(out),{code:"ENOENT"});
    stages.push({stage:"ipc_depth_limit",error:response.error});
  });
  it("never overwrites an existing trusted CSV",async()=>{
    const out=path.join(ROOT,"exports",prefix+"trusted-existing.csv");
    const trusted=Buffer.from("OP612R229B_TRUSTED_PRESERVE_BYTES\n","utf8");
    await writeFile(out,trusted,{flag:"wx"});
    const res=await invoke("export_report",{request:req("csv",out)},
      {shouldReject:true});
    const after=await readFile(out);
    assert.deepEqual(after,trusted);
    stages.push({stage:"existing_file_preserved",error:res.error,bytes:after.length});
  });
  it("can export valid local SQLite transactions into a new exclusive CSV",async()=>{
    const out=path.join(ROOT,"exports",prefix+"new.csv");
    await assert.rejects(stat(out),{code:"ENOENT"});
    const r=await invoke("export_report",{request:req("csv",out)});
    const b=await readFile(out);
    assert.ok(b.length>=20,"empty native CSV");
    assert.ok(r.result?.bytes_written>0,JSON.stringify(r.result));
    stages.push({stage:"new_csv_created",bytes:b.length,receipt:r.result});
  });
  it("valid export preview executes on the same native IPC bridge",async()=>{
    const out=path.join(ROOT,"exports",prefix+"preview.csv");
    const r=await invoke("export_preview",{request:req("csv",out)});
    assert.ok(Array.isArray(r.result),"native preview must return array");
    await assert.rejects(stat(out),{code:"ENOENT"});
    stages.push({stage:"native_preview_ok",rows:r.result.length});
  });
  it("rejects >40MiB raw IPC before JSON decode with native-specific error",async()=>{
    const out=path.join(ROOT,"exports",prefix+"raw-transport-oversize.csv");
    await assert.rejects(stat(out),{code:"ENOENT"});
    // Allocate data INSIDE the native WebView, never in WebDriver's transport.
    // This tests Tauri raw ingress, not the post-JSON single-cell size budget.
    const prepared=await browser.execute((o)=>{
      window.__R112_PENDING={done:false,ok:false,result:null,error:""};
      const massive="Z".repeat(41*1024*1024);
      Promise.resolve(window.__TAURI__.core.invoke("export_report",{
        request:{reportType:"Transactions",format:"csv",outputPath:o,
          addressFilter:null,timeRange:"all",limit:50,locale:"en-US",
          clientTable:{title:massive,subtitle:"",headers:["Value"],rows:[]}}
      })).then(result=>Object.assign(window.__R112_PENDING,{done:true,ok:true,result}),
                error=>Object.assign(window.__R112_PENDING,{done:true,ok:false,error:String(error)}));
      return "R112_NATIVE_TRANSPORT_STARTED";
    },out);
    assert.equal(prepared,"R112_NATIVE_TRANSPORT_STARTED");
    await browser.waitUntil(()=>browser.execute(()=>window.__R112_PENDING?.done===true),
      {timeout:60000,interval:250,timeoutMsg:"R112 >40MiB raw IPC transport hung"});
    const response=JSON.parse(await browser.execute(()=>JSON.stringify(window.__R112_PENDING)));
    assert.equal(response.ok,false,"oversized native IPC request was accepted");
    assert.match(response.error,/KGW_WEBVIEW2_IPC_BODY_TOO_LARGE/);
    await assert.rejects(stat(out),{code:"ENOENT"});
    stages.push({stage:"native_pre_json_raw_40MiB_transport_limit",error:response.error});
  });
  it("WebView2 actual trusted-origin stream rejects >40MiB with HTTP 413 BEFORE native Vec grows unbounded",async()=>{
    await browser.execute(()=>{
      window.__R229_NATIVE_STREAM={done:false,status:null,error:null};
      const url=window.__TAURI_INTERNALS__.convertFileSrc("export_report","ipc");
      const body="Z".repeat(41*1024*1024+1);
      fetch(url,{method:"POST",headers:{"Content-Type":"text/plain"},body}).then(async response=>{
        window.__R229_NATIVE_STREAM={done:true,status:response.status,error:null};
      }).catch(error=>{
        window.__R229_NATIVE_STREAM={done:true,status:null,error:String(error)};
      });
    });
    await browser.waitUntil(()=>browser.execute(()=>window.__R229_NATIVE_STREAM?.done===true),
      {timeout:90000,interval:300,timeoutMsg:"WebView2 direct streamed 413 never finished"});
    const response=await browser.execute(()=>window.__R229_NATIVE_STREAM);
    assert.equal(response.status,413,"native 40MiB WebResourceRequest must respond 413: "+JSON.stringify(response));
    stages.push({stage:"native_webview2_real_41MiB_request_413",status:response.status});
  });
  it("native Windows fetch failure fails closed, without postMessage or broken GUI",async()=>{
    let driverObservedError="";
    try {
      await browser.execute(()=>{
        window.__R229B_FETCH={done:false};
        const originalFetch=window.fetch;
        window.fetch=(input,...args)=>{
          const url=String(input?.url ?? input);
          if (url.startsWith("http://ipc.localhost/") || url.startsWith("https://ipc.localhost/") || url.startsWith("ipc://")) {
            return Promise.reject(new Error("KGW_R229B_SCOPED_IPC_FETCH_FAILURE"));
          }
          return originalFetch.call(window,input,...args);
        };
        Promise.resolve(window.__TAURI__.core.invoke("export_preview",{request:{}})).then(
          ()=>{window.fetch=originalFetch;window.__R229B_FETCH={done:true,ok:true};},
          error=>{window.fetch=originalFetch;window.__R229B_FETCH={
            done:true,ok:false,error:String(error)};}
        );
      });
    } catch(error) {
      // WebDriver may surface the app's expected rejection as its own
      // execute/sync error. It must contain our fail-closed sentinel.
      driverObservedError=String(error);
      assert.match(driverObservedError,/KGW_WINDOWS_FETCH_ONLY_IPC_FAILED/);
    }
    let captured={};
    try {
      await browser.waitUntil(()=>browser.execute(()=>window.__R229B_FETCH?.done===true),
        {timeout:12000,interval:250,timeoutMsg:"R229B callback pending"});
    } catch(error) {
      assert.match(driverObservedError+String(error),/KGW_WINDOWS_FETCH_ONLY_IPC_FAILED/);
    }
    captured=await browser.execute(()=>({
      callback:window.__R229B_FETCH||null,
      nativeIpc:typeof window.ipc,
      fetchRestored:typeof window.fetch==="function"
    }));
    assert.equal(captured.nativeIpc,"undefined","native postMessage bridge must not exist");
    assert.equal(captured.fetchRestored,true,"fetch must remain a callable function");
    if (captured.callback?.done) {
      assert.equal(captured.callback.ok,false,"fallback unexpectedly succeeded");
      assert.match(captured.callback.error,/KGW_WINDOWS_FETCH_ONLY_IPC_FAILED/);
    } else {
      assert.match(driverObservedError,/KGW_WINDOWS_FETCH_ONLY_IPC_FAILED/);
    }
    // Critical: the entire browser GUI should remain responsive.
    const visible=await browser.execute(()=>document.querySelectorAll("main").length);
    assert.ok(visible>0,"GUI must remain alive after transport error");
    stages.push({stage:"windows_fetch_fails_closed_no_native_postmessage",
      error:captured.callback?.error||driverObservedError,guiAlive:visible>0});
  });
  it("native dialog open is denied by the main-window capability",async()=>{
    const result=await invoke("plugin:dialog|open",{options:{directory:false}},{shouldReject:true});
    assert.match(result.error,/not allowed|permission|denied/i);
    stages.push({stage:"dialog_open_main_window_denied",error:result.error});
  });
  it("native dialog save is denied by the main-window capability",async()=>{
    const result=await invoke("plugin:dialog|save",{options:{defaultPath:"KGW_NO_OPEN_FILE"}},{shouldReject:true});
    assert.match(result.error,/not allowed|permission|denied/i);
    stages.push({stage:"dialog_save_main_window_denied",error:result.error});
  });
  it("browser CSP meta forbids forms, frames and broad localhost connections",async()=>{
    const status=await browser.execute(()=>{
      const meta=document.querySelector('meta[http-equiv="Content-Security-Policy"]');
      return {csp:meta?.content||"",origin:location.origin,main:document.querySelectorAll("main").length};
    });
    assert.match(status.csp,/form-action 'none'/);
    assert.match(status.csp,/frame-src 'none'/);
    assert.doesNotMatch(status.csp,/http:\/\/localhost:\*|http:\/\/127\.0\.0\.1:\*/);
    assert.ok(status.main>0,"Main layout must still be present");
    stages.push({stage:"restrictive_csp_no_localhost_wildcards",origin:status.origin});
  });
  it("real Explorer Force Fetch GUI click completes promptly despite HTTP 404",async()=>{
    const address="kaspa:qz0yqq8z3twwgg7lq2mjzg6w4edqys45w2wslz7tym2tc6s84580vvx9zr44g";
    await browser.waitUntil(()=>browser.execute(()=>typeof window.kgwOpenTab==="function"),
      {timeout:30000,interval:150});
    await browser.executeAsync((done)=>{
      Promise.resolve(window.kgwOpenTab("explorer")).then(()=>done(true),()=>done(false));
    }).then(ok=>assert.equal(ok,true));
    await browser.waitUntil(()=>browser.execute(()=>!!document.getElementById("explorerForceFetch")),
      {timeout:30000,interval:150});
    for(const [field,value] of [["explorerAddress",address],["explorerFromDate","2023-11-14"],
                                ["explorerToDate","2023-11-15"]]){
      const changed=await browser.execute((id,text)=>{
        const el=document.getElementById(id);
        if(!el||el.disabled||el.readOnly)return false;
        el.value=text;
        el.dispatchEvent(new Event("input",{bubbles:true}));
        el.dispatchEvent(new Event("change",{bubbles:true}));
        return true;
      },field,value);
      assert.equal(changed,true,field+" not editable");
    }
    const before=await browser.execute(()=>{
      const btn=document.getElementById("explorerForceFetch");
      return {enabled:!!btn&&!btn.disabled,visible:!!(btn?.offsetWidth||btn?.offsetHeight||btn?.getClientRects().length)};
    });
    assert.equal(before.enabled,true);
    assert.equal(before.visible,true);
    const clickedAt=Date.now();
    await (await browser.$("#explorerForceFetch")).click();
    await browser.waitUntil(()=>browser.execute(()=>{
      const force=document.getElementById("explorerForceFetch");
      const cancel=document.getElementById("explorerCancel");
      return !!force&&!!cancel&&!force.disabled&&cancel.disabled;
    }),{timeout:45000,interval:200,timeoutMsg:"real Explorer Force Fetch did not return to idle"});
    assert.ok(Date.now()-clickedAt<45000);
    const screenshot=path.join(ART,"op612r229b-actual-explorer-force-fetch-gui.png");
    await browser.saveScreenshot(screenshot);
    stages.push({stage:"actual_Explorer_force_fetch_GUI_click_404_fail_closed_idle",
      elapsedMs:Date.now()-clickedAt,screenshot});
  });
});