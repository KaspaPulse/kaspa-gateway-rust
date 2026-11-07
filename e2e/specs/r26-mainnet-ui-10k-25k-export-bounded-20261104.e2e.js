import assert from "node:assert/strict";
import path from "node:path";
import { artifactRoot, ensureDir, writeJson } from "../helpers/paths.mjs";

const p50 = x => x.slice().sort((a,b)=>a-b)[Math.floor((x.length-1)*.5)];
const p95 = x => x.slice().sort((a,b)=>a-b)[Math.floor((x.length-1)*.95)];
const metrics={kind:"R26_MAINNET_REBUILT_WINDOWS_SYNTHETIC_UI_BENCH",started:new Date().toISOString(),
  source:"synthetic isolated browser fixture; not public API benchmark",steps:[],noNodeOrMiner:true};
async function persist(){await ensureDir(artifactRoot);await writeJson(path.join(artifactRoot,"ui-performance-metrics.json"),metrics);}
async function openTab(id){
  const val=await browser.executeAsync(async (tab,done)=>{
    try{
      const api=window.kgwShellDisplayPreferencesR71,apply=window.kgwShellApplyDisplayPreferencesDirectR73;
      if(!api||typeof api.read!=="function"||typeof apply!=="function"||typeof window.kgwOpenTab!=="function")return done("shell unavailable");
      const pref=api.read();
      apply({...pref,tabs:[...new Set([...(Array.isArray(pref.tabs)?pref.tabs:[]),"explorer","top-addresses","analysis"])]},"r26-20261104-isolated-bench");
      await window.kgwOpenTab(tab);
      done("ok");
    }catch(error){done(String(error));}
  },id);
  assert.equal(val,"ok");
  await browser.waitUntil(()=>browser.execute(tab=>document.getElementById(tab)?.getAttribute("data-kgw-shell-active")==="true",id),
    {timeout:30000,interval:250});
}
describe("R26 Mainnet-first rebuilt Windows native WebView bounded UI",function(){
  this.timeout(12*60*1000);
  after(async()=>{metrics.finished=new Date().toISOString();await persist();});
  it("10k synthetic rich addresses, repeated search, 100-row pagination and sort",async()=>{
    await browser.waitUntil(()=>browser.execute(()=>typeof window.__TAURI__?.core?.invoke==="function"&&typeof window.kgwOpenTab==="function"),{timeout:35000});
    const setup=await browser.execute(()=>{
      const core=window.__TAURI__.core;
      const prior=core.invoke.bind(core);
      const rows=Array.from({length:10000},(_,i)=>({
        rank:i+1,known_name:"R26-Synthetic-"+String(i).padStart(5,"0"),
        address:"kaspa:q"+String(i).padStart(60,"0"),balance:10000-i,
        value_usd:(10000-i)*.03
      }));
      window.__r26_bench_original_invoke=prior;
      window.__r26_bench_calls=0;
      core.invoke=function(command,args){
        if(command==="fetch_top_addresses_rust"){
          window.__r26_bench_calls++;
          return Promise.resolve({rows,prices:{kaspa_usd:0.03}});
        }
        return prior(command,args);
      };
      return {patched:core.invoke!==prior,fixtureCount:rows.length};
    });
    assert.ok(setup.patched);assert.equal(setup.fixtureCount,10000);
    await openTab("top-addresses");
    await browser.waitUntil(()=>browser.execute(()=>{
      const status=document.querySelector("#topAddressesStatus")?.textContent||"";
      return status.includes("SUCCESS")&&document.querySelectorAll("#taTableBody tr").length===100;
    }),{timeout:35000,interval:300});
    const samples=await browser.execute(()=>{
      const run=(action)=>{const t=performance.now();action();return performance.now()-t;};
      const search=document.querySelector("#taSearchInput");
      const next=document.querySelector("#taNextPage"),prev=document.querySelector("#taPrevPage");
      const searchMs=[],pagesMs=[],sortMs=[];
      for(let i=0;i<20;i++){
        searchMs.push(run(()=>{search.value=i%2?"":"NONEXISTENT-R26-STRING";search.dispatchEvent(new Event("input",{bubbles:true}));}));
      }
      search.value="";search.dispatchEvent(new Event("input",{bubbles:true}));
      for(let i=0;i<20;i++){
        pagesMs.push(run(()=>next.click()));
        pagesMs.push(run(()=>prev.click()));
      }
      const sort=document.querySelector("#taTable thead th:nth-child(4) .ta-sort-button");
      for(let i=0;i<6;i++)sortMs.push(run(()=>sort.click()));
      return {searchMs,pagesMs,sortMs,
        domRows:document.querySelectorAll("#taTableBody tr").length,
        total:document.querySelector("#taPageStatus")?.textContent,
        providerCalls:window.__r26_bench_calls,
        status:document.querySelector("#topAddressesStatus")?.textContent};
    });
    assert.equal(samples.domRows,100);
    assert.match(samples.total,/10000/);
    assert.equal(samples.providerCalls,1,"no public API or repeated fetch");
    const aggregate={phase:"top_addresses",sourceRows:10000,domRows:samples.domRows,providerCalls:1,
      search:{n:samples.searchMs.length,p50_ms:p50(samples.searchMs),p95_ms:p95(samples.searchMs),max_ms:Math.max(...samples.searchMs)},
      pager:{n:samples.pagesMs.length,p50_ms:p50(samples.pagesMs),p95_ms:p95(samples.pagesMs),max_ms:Math.max(...samples.pagesMs)},
      sort:{n:samples.sortMs.length,p50_ms:p50(samples.sortMs),p95_ms:p95(samples.sortMs),max_ms:Math.max(...samples.sortMs)}};
    metrics.steps.push(aggregate);await persist();
    console.log("R26_MAINNET_TOP_ADDRESSES_UI_METRICS="+JSON.stringify(aggregate));
  });
  it("25k synthetic Analysis parent rows paged 100 with filter and keyboard-visible controls",async()=>{
    await openTab("analysis");
    const details=await browser.executeAsync(async done=>{
      try{
        const wasm=await import("./generated/kgw_frontend_wasm/kgw_frontend_wasm.js");
        if(typeof wasm.analysisViewSetData!=="function"||typeof wasm.analysisViewRenderRows!=="function")
          return done({error:"WASM API missing"});
        const rows=Array.from({length:25000},(_,i)=>({
          name:"R26-Analysis-"+String(i).padStart(5,"0"),
          address:"kaspa:q"+String(i).padStart(60,"0"),
          transactionId:String(i).padStart(64,"0"),txCount:1,
          direction:i%2?"outgoing":"incoming",netFlow:i%2?-1:1,
          type:"transfer",details:[]
        }));
        const t0=performance.now();
        wasm.analysisViewSetData({rows,summary:{}});
        const loadMs=performance.now()-t0;
        const next=document.querySelector("#analysisNextPage"),prev=document.querySelector("#analysisPrevPage");
        const pageMs=[];
        for(let i=0;i<15;i++){
          let t=performance.now();next.click();pageMs.push(performance.now()-t);
          t=performance.now();prev.click();pageMs.push(performance.now()-t);
        }
        const search=document.querySelector("#analysisSearch");
        search.value="R26-Analysis-24999";
        const t1=performance.now();wasm.analysisViewRenderRows();const filterMs=performance.now()-t1;
        const filteredRows=document.querySelectorAll("#analysisRows tr.kgw-analysis-result-row").length;
        search.value="";wasm.analysisViewRenderRows();
        done({sourceRows:rows.length,loadMs,pageMs,filterMs,filteredRows,
          domRows:document.querySelectorAll("#analysisRows tr.kgw-analysis-result-row").length,
          pageStatus:document.querySelector("#analysisPageStatus")?.textContent,
          prevDisabled:document.querySelector("#analysisPrevPage")?.disabled,
          nextDisabled:document.querySelector("#analysisNextPage")?.disabled});
      }catch(err){done({error:String(err?.stack||err)});}
    });
    assert.ok(!details.error,JSON.stringify(details));
    assert.equal(details.domRows,100);
    assert.equal(details.filteredRows,1);
    assert.match(details.pageStatus,/25000/);
    assert.equal(details.prevDisabled,true);
    assert.equal(details.nextDisabled,false);
    const result={phase:"analysis_25k_synthetic",sourceRows:25000,domRows:details.domRows,
      initial_render_ms:details.loadMs,filter_one_ms:details.filterMs,
      page:{n:details.pageMs.length,p50_ms:p50(details.pageMs),p95_ms:p95(details.pageMs),max_ms:Math.max(...details.pageMs)}};
    metrics.steps.push(result);await persist();
    console.log("R26_MAINNET_ANALYSIS_UI_METRICS="+JSON.stringify(result));
  });
  it("bounded real Rust Windows CSV/HTML/PDF export with synthetic data and files under isolated root",async()=>{
    const safeRoot=process.env.KASPA_GATEWAY_DATA_DIR;
    assert.ok(safeRoot?.endsWith("runtime-e2e-mainnet-ui-candidate-20261104"));
    const result=await browser.executeAsync(async (root,done)=>{
      const now=()=>performance.now();
      try{
        const invoke=window.__TAURI__?.core?.invoke;
        if(typeof invoke!=="function")return done({error:"Native invoke unavailable"});
        const out=[];
        for(const reportType of ["TopAddresses","Analysis"]){
          for(const format of ["csv","html","pdf"]){
            const total=format==="pdf"?200:reportType==="TopAddresses"?10000:500;
            const rows=Array.from({length:total},(_,i)=>[
              String(i+1),"kaspa:q"+String(i).padStart(60,"0"),(i+1).toFixed(8),
              i%2?"=1+1":"2.00"
            ]);
            const filename=root+"\\R26_Synthetic_"+reportType+"_"+format+"."+format;
            const request={reportType,format,outputPath:filename,addressFilter:null,
              timeRange:"all",limit:Math.max(total,500),locale:"en-US",
              clientTable:{title:"R26 synthetic isolated performance",subtitle:"No live wallet data",
                headers:["Rank","Address","Balance KAS","Value USD"],rows}};
            const start=now();
            const receipt=await invoke("export_report",{request});
            out.push({reportType,format,rows:total,elapsed_ms:now()-start,receipt});
          }
        }
        done({result:out});
      }catch(error){done({error:String(error?.stack||error)});}
    },safeRoot);
    assert.ok(!result.error,JSON.stringify(result));
    assert.equal(result.result?.length,6);
    for(const r of result.result){
      assert.equal(r.receipt.rows_exported,r.rows);
      assert.equal(r.receipt.format,r.format);
      assert.ok(r.receipt.bytes_written>50);
      assert.ok(String(r.receipt.output_path||"").includes("runtime-e2e-mainnet-ui-candidate-20261104"));
    }
    metrics.steps.push({phase:"exports",files:result.result.map(({reportType,format,rows,elapsed_ms,receipt})=>
      ({reportType,format,rows,elapsed_ms,bytes:receipt.bytes_written}))});
    await persist();
    console.log("R26_MAINNET_EXPORT_UI_METRICS="+JSON.stringify(metrics.steps.at(-1)));
  });
});
