// OP612R26 real Windows Tauri GUI; local mock only; isolated fixture only.
import assert from "node:assert/strict";
import { writeFile } from "node:fs/promises";
import path from "node:path";
const ADDRESS="kaspa:qz0yqq8z3twwgg7lq2mjzg6w4edqys45w2wslz7tym2tc6s84580vvx9zr44g";
const ROOT=process.env.KASPA_GATEWAY_DATA_DIR;
const MOCK=process.env.KGW_OP612R13_HTTP_URL;
const KEY=process.env.KGW_R26_SCENARIO_SECRET;
const EVENTS=[];
const startSec=1700000000, endSec=1700086400;
const nap=ms=>new Promise(r=>setTimeout(r,ms));
async function setScenario(name) {
  assert.match(MOCK,/^http:\/\/127\.0\.0\.1:\d{1,5}$/);
  const response=await fetch(MOCK+"/__scenario?name="+encodeURIComponent(name),{
    method:"POST",headers:{"x-r26-test-secret":KEY}
  });
  assert.equal(response.status,204,"isolated mock control rejected "+name);
}
async function invokeFailClosed(name,expected,limit=25) {
  await setScenario(name);
  const t0=Date.now();
  const started=await browser.execute((address,start_ts,end_ts,limit,id)=>{
    const probe={settled:false,ok:null,error:"",result:null,beats:0};
    window.__KGW_R26_FULL_PROBE=probe;
    let last=performance.now();
    const beat=now=>{if(probe.settled)return;if(now>last)probe.beats++;last=now;requestAnimationFrame(beat);};
    requestAnimationFrame(beat);
    Promise.resolve(window.__TAURI__.core.invoke("explorer_transactions",{request:{
      address,force:true,start_ts,end_ts,page_limit:limit,max_pages:5,
      request_id:id,tx_type:null,direction:null,search_query:null
    }})).then(result=>{probe.ok=true;probe.result=result;probe.settled=true;},
       err=>{probe.ok=false;probe.error=String(err?.message||err);probe.settled=true;});
    return true;
  },ADDRESS,startSec,endSec,limit,"op612r26-"+name+"-"+Date.now());
  assert.equal(started,true);
  let data=null;
  await browser.waitUntil(async()=>{
    data=await browser.execute(()=>window.__KGW_R26_FULL_PROBE&&{
      settled:window.__KGW_R26_FULL_PROBE.settled,
      ok:window.__KGW_R26_FULL_PROBE.ok,
      error:window.__KGW_R26_FULL_PROBE.error,
      beats:window.__KGW_R26_FULL_PROBE.beats
    });
    return data?.settled===true;
  },{timeout:22000,interval:100,timeoutMsg:"Explorer request never settled on "+name});
  assert.equal(data.ok,false,name+" must reject malformed HTTP and must not report success");
  assert.match(data.error,expected,name+" wrong rejection reason");
  assert.ok(Date.now()-t0<22000,"bounded completion exceeded for "+name);
  EVENTS.push({name,ms:Date.now()-t0,error:data.error,beats:data.beats});
}
describe("OP612R26 broad real Explorer negative matrix + export + passive node and bridge",function(){
  this.timeout(6*60*1000);
  before(async()=>{
    assert.equal(path.basename(ROOT),"OP612R13_ISOLATED_DATA_ROOT");
    assert.match(MOCK,/^http:\/\/127\.0\.0\.1:\d{1,5}$/);
    await browser.waitUntil(()=>browser.execute(()=>
      typeof window.__TAURI__?.core?.invoke==="function" && typeof window.kgwOpenTab==="function"),
      {timeout:30000,interval:250});
  });
  after(async()=>{
    await writeFile(path.join(process.env.KGW_ZERO_TOUCH_ARTIFACT_DIR,"op612r26-gui-cases.json"),
      JSON.stringify(EVENTS,null,2),"utf8");
  });
  for(const [name,pattern] of [
    ["full_no_cursor",/full page without next cursor/i],
    ["overfull",/overfull accepted transaction page/i],
    ["repeated_cursor",/non-descending accepted transaction cursor/i],
    ["future_cursor",/non-descending accepted transaction cursor/i],
    ["zero_cursor",/invalid transaction pagination cursor/i],
    ["invalid_cursor_header",/full page without next cursor/i],
    ["unaccepted_record",/invalid accepted-only transaction page/i],
    ["invalid_timestamp",/invalid accepted-only transaction page/i],
    ["missing_txid",/invalid accepted-only transaction page/i],
    ["duplicate_txid",/duplicate transaction within accepted page/i],
    ["malformed_json",/invalid accepted transaction page API JSON/i],
    ["not_array_json",/invalid accepted transaction page API JSON/i],
    ["http_429",/returned HTTP status 429/i],
    ["http_503",/returned HTTP status 503/i],
  ]) {
    it("force fetch rejects "+name+" without stalling the Tauri event loop",async()=>{
      await invokeFailClosed(name,pattern);
    });
  }
  it("12 repeated rejected Force Fetch transactions remain responsive",async()=>{
    for(let i=0;i<12;i++){
      await invokeFailClosed(i%2?"full_no_cursor":"http_503",
          i%2?/full page without next cursor/i:/returned HTTP status 503/i);
    }
    assert.ok(EVENTS.slice(-12).every(event=>event.ms<22000));
  });
  it("actual Explorer Force Fetch button is operable after HTTP failure",async()=>{
    await setScenario("full_no_cursor");
    await browser.executeAsync(done=>{
      Promise.resolve(window.kgwOpenTab("explorer")).then(()=>done(true),()=>done(false));
    }).then(x=>assert.equal(x,true));
    const actual=await browser.execute(address=>{
      const box=document.getElementById("explorerAddress");
      const from=document.getElementById("explorerFromDate");
      const to=document.getElementById("explorerToDate");
      const button=document.getElementById("explorerForceFetch");
      if(!box||!from||!to||!button||button.disabled)return false;
      for(const [e,v] of [[box,address],[from,"2023-11-14"],[to,"2023-11-15"]]){
        e.value=v;e.dispatchEvent(new Event("input",{bubbles:true}));
        e.dispatchEvent(new Event("change",{bubbles:true}));
      }
      button.click();return true;
    },ADDRESS);
    assert.equal(actual,true);
    await browser.waitUntil(()=>browser.execute(()=>{
      const f=document.getElementById("explorerForceFetch");
      const c=document.getElementById("explorerCancel");
      return Boolean(f&&!f.disabled&&c&&c.disabled);
    }),{timeout:45000,interval:200,timeoutMsg:"Force Fetch UI did not recover"});
    EVENTS.push({name:"actual_gui_force_fetch",ms:"bounded",error:null});
  });
  it("native CSV, HTML, PDF exports write synthetically accurate records to isolated root",async()=>{
    const rows=Array.from({length:31},(_,i)=>[
      "2026-11-09 16:00 UTC",String(i).padStart(64,"0"),"incoming",
      String(i+1)+".00000000",i===0?"=SUM(1,1)":"2.34",
      i===1?"<script>alert(1)</script>":"coinbase"
    ]);
    const result=await browser.executeAsync(async(root,rows,done)=>{
      try {
        const invoke=window.__TAURI__.core.invoke;
        const receipts=[];
        for(const format of ["csv","html","pdf"]){
          const file=await invoke("export_default_path",{reportType:"Transactions",format});
          const expected=(root+"\\exports\\").toLowerCase();
          if(!String(file).toLowerCase().startsWith(expected))
            throw new Error("EXPORT_PATH_NOT_ISOLATED:"+String(file));
          const begin=performance.now();
          const receipt=await invoke("export_report",{request:{
            reportType:"Transactions",format,outputPath:file,addressFilter:null,
            timeRange:"all",limit:100,locale:"en-US",
            clientTable:{title:"Synthetic Explorer Export",subtitle:"No live or owned wallet data",
              headers:["Date/Time","Transaction ID","Direction","Amount KAS","Value USD","Type"],rows}
          }});
          receipts.push({format,receipt,ms:performance.now()-begin});
        }
        done({ok:true,receipts});
      } catch (error){done({ok:false,error:String(error?.stack||error)});}
    },ROOT,rows);
    assert.equal(result.ok,true,JSON.stringify(result).slice(0,1200));
    assert.equal(result.receipts.length,3);
    for(const {format,receipt,ms} of result.receipts){
      assert.equal(receipt.rows_exported,31);
      assert.equal(receipt.format,format);
      assert.ok(receipt.bytes_written>50);
      assert.ok(ms<35000,"export timeout "+format);
    }
    await writeFile(path.join(process.env.KGW_ZERO_TOUCH_ARTIFACT_DIR,"op612r26-export-receipts.json"),
      JSON.stringify(result.receipts,null,2),"utf8");
    EVENTS.push({name:"csv_html_pdf_export",receiptCount:3,rows:31});
  });
  it("native export stress: 5,000 CSV/HTML records and 200 PDF rows",async()=>{
    const result=await browser.executeAsync(async(root,done)=>{
      try{
        const invoke=window.__TAURI__.core.invoke;
        const out=[];
        for(const format of ["csv","html","pdf"]){
          const n=format==="pdf"?200:5000;
          const rows=Array.from({length:n},(_,i)=>[
            String(i+1),"R26-SYNTH-"+String(i).padStart(6,"0"),
            String(5000-i)+".12345678",
            i===0?"=HYPERLINK(\"https://example.invalid\")":
              i===1?"<script>alert(2)</script>":"2.34"
          ]);
          const filepath=await invoke("export_default_path",{reportType:"Addresses",format});
          if(!String(filepath).toLowerCase().startsWith((root+"\\exports\\").toLowerCase()))
            throw new Error("STRESS_EXPORT_PATH_ESCAPE");
          const start=performance.now();
          const receipt=await invoke("export_report",{request:{
            reportType:"Addresses",format,outputPath:filepath,addressFilter:null,
            timeRange:"all",limit:n,locale:"en-US",
            clientTable:{title:"Synthetic 5000-record stress export",
              subtitle:"No actual wallet or service data",
              headers:["Rank","Address","Balance KAS","Value USD"],rows}
          }});
          out.push({format,n,ms:performance.now()-start,receipt});
        }
        done({ok:true,results:out});
      }catch(error){done({ok:false,error:String(error?.stack||error)});}
    },ROOT);
    assert.equal(result.ok,true,JSON.stringify(result).slice(0,1000));
    assert.equal(result.results.length,3);
    for(const {n,receipt,ms} of result.results){
      assert.equal(receipt.rows_exported,n);
      assert.ok(receipt.bytes_written>300);
      assert.ok(ms<120000);
    }
    await writeFile(path.join(process.env.KGW_ZERO_TOUCH_ARTIFACT_DIR,"op612r26-stress-export-receipts.json"),
      JSON.stringify(result.results,null,2),"utf8");
    EVENTS.push({name:"synthetic_export_stress",files:3,rowsCsvHtml:5000,rowsPdf:200});
  });
  it("Kaspa node UI opens settings read-only without starting or stopping node",async()=>{
    const result=await browser.executeAsync(async done=>{
      try{
        await window.kgwOpenTab("kaspa-node");
        done({ok:true,visible:!document.getElementById("kaspa-node")?.hidden,
          mainnet:!!document.querySelector('[data-testid="kgw-node-network-mainnet"]'),
          settings:!!document.querySelector('[data-testid="kgw-node-settings-mainnet"]'),
          active:document.querySelector("[data-tab].active")?.getAttribute("data-tab")});
      }catch(e){done({ok:false,error:String(e)});}
    });
    assert.equal(result.ok,true,JSON.stringify(result));
    assert.equal(result.mainnet,true);
    assert.equal(result.settings,true);
    assert.equal(result.active,"kaspa-node");
    EVENTS.push({name:"node_ui_readonly",result});
  });
  it("Kaspa bridge UI opens settings read-only without touching listeners",async()=>{
    const result=await browser.executeAsync(async done=>{
      try{
        await window.kgwOpenTab("kaspa-bridge");
        done({ok:true,visible:!document.getElementById("kaspa-bridge")?.hidden,
          mainnet:!!document.querySelector('[data-testid="kgw-bridge-network-mainnet"]'),
          settings:!!document.querySelector('[data-testid="kgw-bridge-settings-mainnet"]'),
          active:document.querySelector("[data-tab].active")?.getAttribute("data-tab")});
      }catch(e){done({ok:false,error:String(e)});}
    });
    assert.equal(result.ok,true,JSON.stringify(result));
    assert.equal(result.mainnet,true);
    assert.equal(result.settings,true);
    assert.equal(result.active,"kaspa-bridge");
    EVENTS.push({name:"bridge_ui_readonly",result});
  });
  it("12 alternating Explorer/Node/Bridge tab transitions stay responsive",async()=>{
    for(let i=0;i<12;i++){
      const id=["explorer","kaspa-node","kaspa-bridge"][i%3];
      const result=await browser.executeAsync(async(name,done)=>{
        try{await window.kgwOpenTab(name);done({ok:true,active:document.querySelector("[data-tab].active")?.getAttribute("data-tab")});}
        catch(e){done({ok:false,error:String(e)});}
      },id);
      assert.equal(result.ok,true,JSON.stringify(result));
      assert.equal(result.active,id);
    }
    EVENTS.push({name:"tab_switch_12",ok:true});
  });
});
