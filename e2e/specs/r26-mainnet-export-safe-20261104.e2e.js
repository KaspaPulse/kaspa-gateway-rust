import assert from "node:assert/strict";
import path from "node:path";
import {artifactRoot,ensureDir,writeJson} from "../helpers/paths.mjs";
const resultDoc={type:"R26_MAINNET_NATIVE_EXPORT_LOAD",synthetic:true,records:[],started:new Date().toISOString()};
describe("R26 Mainnet Windows real Rust export, fresh process with no intercepted invoke",function(){
  this.timeout(10*60*1000);
  after(async()=>{await ensureDir(artifactRoot);resultDoc.finished=new Date().toISOString();await writeJson(path.join(artifactRoot,"export-performance.json"),resultDoc);});
  it("exports 10k richest addresses CSV and HTML, 500 Analysis rows, and bounded 200-row PDFs",async()=>{
    await browser.waitUntil(()=>browser.execute(()=>typeof window.__TAURI__?.core?.invoke==="function"),{timeout:35000});
    const directory=process.env.KASPA_GATEWAY_DATA_DIR;
    assert.ok(directory?.endsWith("runtime-e2e-mainnet-export-safe-20261104"));
    const data=await browser.executeAsync(async (root,done)=>{
      try{
        const original=window.__TAURI__.core.invoke;
        const out=[];
        for(const reportType of ["TopAddresses","Analysis"]){
          for(const format of ["csv","html","pdf"]){
            const count=format==="pdf"?200:(reportType==="TopAddresses"?10000:500);
            const rows=Array.from({length:count},(_,i)=>[
              String(i+1),
              "kaspa:q"+String(i).padStart(60,"0"),
              String(i+1)+".00000000",
              i%2?"=SUM(1,1)":"2.00"
            ]);
            const file=await original("export_default_path",{reportType,format});
            const trustedPrefix=(root+"\\exports\\").toLowerCase();
            if(!String(file).toLowerCase().startsWith(trustedPrefix))
              throw new Error("FAIL_CLOSED_EXPORT_PATH_OUTSIDE_TEST_ROOT:"+String(file));
            const start=performance.now();
            const receipt=await original("export_report",{
              request:{reportType,format,outputPath:file,addressFilter:null,
                timeRange:"all",limit:Math.max(count,500),locale:"en-US",
                clientTable:{title:"R26 synthetic export load",subtitle:"no wallet contents",
                  headers:["Rank","Address","Balance KAS","Value USD"],rows}}
            });
            out.push({reportType,format,count,ms:performance.now()-start,receipt});
          }
        }
        done({ok:true,records:out});
      }catch(e){done({ok:false,error:String(e?.stack||e)});}
    },directory);
    assert.equal(data.ok,true,JSON.stringify(data).slice(0,3000));
    assert.equal(data.records.length,6);
    for(const value of data.records){
      assert.equal(value.receipt.rows_exported,value.count,JSON.stringify(value));
      assert.equal(value.receipt.format,value.format);
      assert.ok(value.receipt.bytes_written>50);
      assert.ok(String(value.receipt.output_path||"").startsWith(directory));
    }
    resultDoc.records=data.records.map(({reportType,format,count,ms,receipt})=>({
      reportType,format,rows:count,ms,bytes:receipt.bytes_written,
      path:receipt.output_path
    }));
    console.log("R26_MAINNET_NATIVE_EXPORT_PERFORMANCE="+JSON.stringify(resultDoc.records));
  });
});
