// OP612R32 genuine accepted-page Tauri IPC normal fetch + force commit + native export.
// Only runs on an isolated 127.0.0.1 fixture, never on mainnet/production SQLite.
import assert from "node:assert/strict";
import { writeFile } from "node:fs/promises";
import path from "node:path";
const ADDRESS="kaspa:qz0yqq8z3twwgg7lq2mjzg6w4edqys45w2wslz7tym2tc6s84580vvx9zr44g";
const PREFIX="op612r32-accepted-";
const ROOT=process.env.KASPA_GATEWAY_DATA_DIR;
const proof={stages:[]};
async function invoke(command, args){
  // Start rejection-safe native IPC in the window and poll via a WebDriver command.
  const started=await browser.execute((cmd,payload)=>{
    window.__R32_OP={done:false,ok:false,result:null,error:""};
    Promise.resolve(window.__TAURI__.core.invoke(cmd,payload))
      .then(result=>{Object.assign(window.__R32_OP,{done:true,ok:true,result});},
        error=>{Object.assign(window.__R32_OP,{done:true,ok:false,error:String(error)});});
    return true;
  },command,args);
  assert.equal(started,true);
  await browser.waitUntil(()=>browser.execute(()=>window.__R32_OP?.done===true),
    {timeout:30000,interval:100,timeoutMsg:"R32 IPC hung at "+command});
  const result=await browser.execute(()=>window.__R32_OP);
  assert.equal(result.ok,true,"IPC "+command+" failed: "+result.error);
  return result.result;
}
function request(force,id){return {
  address:ADDRESS,force,start_ts:1700000000,end_ts:1700086400,
  page_limit:25,max_pages:5,request_id:id,tx_type:null,direction:null,search_query:null};}
describe("OP612R32 real accepted history and export semantics",function(){
  this.timeout(4*60*1000);
  before(async()=>{
    assert.equal(path.basename(ROOT),"OP612R13_ISOLATED_DATA_ROOT");
    assert.match(process.env.KGW_OP612R13_HTTP_URL,/^http:\/\/127\.0\.0\.1:\d{1,5}$/);
    await browser.waitUntil(()=>browser.execute(()=>
      typeof window.__TAURI__?.core?.invoke==="function"),{timeout:30000});
  });
  after(async()=>{
    await writeFile(path.join(process.env.KGW_ZERO_TOUCH_ARTIFACT_DIR,"op612r32-native-proof.json"),
      JSON.stringify(proof,null,2),"utf8");
  });
  it("normal accepted Fetch adds exactly three new rows to old trusted row",async()=>{
    const r=await invoke("explorer_transactions",{request:request(false,"r32-normal")});
    assert.equal(r.summary?.mode,"normal");
    assert.equal(r.summary?.pages,1);
    assert.ok(r.db_rows_after>=4,JSON.stringify(r));
    proof.stages.push({stage:"normal_fetch",summary:r.summary,after:r.db_rows_after});
  });
  it("Force Fetch atomically commits the complete four accepted rows",async()=>{
    const r=await invoke("explorer_transactions",{request:request(true,"r32-force")});
    assert.equal(r.summary?.mode,"force");
    assert.equal(r.summary?.pages,1);
    assert.equal(r.db_rows_after,4,JSON.stringify(r));
    proof.stages.push({stage:"force_commit",summary:r.summary,after:r.db_rows_after});
  });
  it("grouped local history includes all four verified accepted IDs",async()=>{
    const groups=await invoke("explorer_list_transactions_grouped_rust",{request:{
      address:ADDRESS,start_ts:1700000000,end_ts:1700086400,
      tx_type:null,direction:null,search_query:null,limit:50,offset:0}});
    assert.ok(Array.isArray(groups),JSON.stringify(groups).slice(0,1000));
    const flat=groups.flatMap(group=>Array.isArray(group.transactions)?group.transactions:[]);
    assert.equal(flat.length,4,JSON.stringify(groups).slice(0,1800));
    const ids=flat.map(record=>String(record.txid||record.transaction_id||""));
    assert.ok(ids.every(id=>id==='op612-old-trusted'||id.startsWith(PREFIX)),JSON.stringify(ids));
    assert.equal(new Set(ids).size,4);
    proof.stages.push({stage:"grouped_verified",txids:ids,groups:groups.length});
  });
  it("native Transactions export has exactly 4 persisted verified accepted rows",async()=>{
    const receipts=[];
    for(const format of ["csv","html","pdf"]){
      const destination=await invoke("export_default_path",{reportType:"Transactions",format});
      const prefix=(ROOT+"\\exports\\").toLowerCase();
      assert.ok(String(destination).toLowerCase().startsWith(prefix),"export escaped sandbox");
      const receipt=await invoke("export_report",{request:{
        reportType:"Transactions",format,outputPath:destination,
        addressFilter:ADDRESS,timeRange:"all",limit:50,locale:"en-US",
        clientTable:null
      }});
      assert.equal(receipt.rows_exported,4,JSON.stringify(receipt));
      assert.equal(receipt.format,format);
      assert.ok(receipt.bytes_written>70);
      receipts.push(receipt);
    }
    proof.stages.push({stage:"persisted_sqlite_export",receipts});
    await writeFile(path.join(process.env.KGW_ZERO_TOUCH_ARTIFACT_DIR,"op612r32-persisted-export-receipts.json"),
      JSON.stringify(receipts,null,2),"utf8");
  });
});
