// OP612R20: actual Windows Tauri IPC and Explorer GUI click, isolated data root only.
// This spec MUST run only with e2e-local-transaction-api test binary + local mock.
// No live production API, data or binary may be selected.
import assert from "node:assert/strict";

const ADDRESS = "kaspa:qz0yqq8z3twwgg7lq2mjzg6w4edqys45w2wslz7tym2tc6s84580vvx9zr44g";
const FROM = 1_700_000_000;
const TO = FROM + 86_400;

async function setValue(id,value) {
  return browser.execute((selector, v) => {
    const el=document.getElementById(selector);
    if (!el || el.readOnly || el.disabled) return {ok:false,reason:"missing or disabled"};
    el.value=String(v);
    el.dispatchEvent(new Event("input",{bubbles:true}));
    el.dispatchEvent(new Event("change",{bubbles:true}));
    return {ok:true,value:el.value};
  },id,value);
}

describe("OP612R20 Test-Build-only malformed accepted-page fail-closed", function () {
  it("actual Tauri IPC propagates malformed cursor failure", async function () {
    await browser.waitUntil(async()=>await browser.execute(()=>
      typeof window.__TAURI__?.core?.invoke==="function"),{timeout:30000,interval:250});
    // The embedded Tauri WebDriver bridges rejected IPC promises into
    // WebDriverError rather than returning the callback payload. Both paths
    // MUST still prove the exact backend fail-closed cursor rejection.
    let result;
    try {
      result=await browser.executeAsync((address,from,to,done)=>{
        window.__TAURI__.core.invoke("explorer_transactions",{request:{
          address,force:true,start_ts:from,end_ts:to,page_limit:25,max_pages:5,
          requestId:"op612r20-negative-ipc"
        }}).then(x=>done({ok:true,result:x}),e=>done({ok:false,error:String(e)}));
      },ADDRESS,FROM,TO);
    } catch (error) {
      result={ok:false,error:String(error)};
    }
    assert.equal(result?.ok,false,"malformed full page must fail, never become a success");
    assert.match(result.error,/unverifiable accepted transaction history: full page without next cursor/i);
  });

  it("actual Explorer Force Fetch button invokes backend and remains responsive", async function () {
    await browser.waitUntil(async()=>await browser.execute(()=>
      typeof window.kgwOpenTab==="function"),{timeout:30000,interval:250});
    await browser.executeAsync((done)=>{
      Promise.resolve(window.kgwOpenTab("explorer")).then(()=>done(true),()=>done(false));
    }).then(x=>assert.equal(x,true));
    await browser.waitUntil(async()=>await browser.execute(()=>
      Boolean(document.querySelector("#explorerForceFetch") && document.querySelector("#explorerAddress"))),
      {timeout:30000,interval:250});
    assert.equal((await setValue("explorerAddress",ADDRESS)).ok,true);
    assert.equal((await setValue("explorerFromDate","2023-11-14")).ok,true);
    assert.equal((await setValue("explorerToDate","2023-11-15")).ok,true);
    const initial=await browser.execute(()=>{
      const b=document.getElementById("explorerForceFetch");
      return {exists:!!b,disabled:!!b?.disabled,visible:!!(b?.offsetWidth||b?.offsetHeight||b?.getClientRects().length)};
    });
    assert.equal(initial.exists,true);
    assert.equal(initial.disabled,false,"Force Fetch must be enabled with valid fields");
    const start=Date.now();
    const clicked=await browser.execute(()=>{
      const el=document.getElementById("explorerForceFetch");
      if (!el || el.disabled) return false;
      el.click();
      return true;
    });
    assert.equal(clicked,true);
    await browser.waitUntil(async()=>await browser.execute(()=>{
      const cancel=document.getElementById("explorerCancel");
      const force=document.getElementById("explorerForceFetch");
      return Boolean(force && cancel && !force.disabled && cancel.disabled);
    }),{timeout:45000,interval:250,timeoutMsg:"Explorer did not return to idle after malformed HTTP response"});
    assert.ok(Date.now()-start<45000,"UI must settle within 45 seconds");
    const dom=await browser.execute(()=>({
      address:document.getElementById("explorerAddress")?.value,
      from:document.getElementById("explorerFromDate")?.value,
      to:document.getElementById("explorerToDate")?.value,
      forceDisabled:document.getElementById("explorerForceFetch")?.disabled,
      cancelDisabled:document.getElementById("explorerCancel")?.disabled
    }));
    assert.equal(dom.address,ADDRESS);
    assert.equal(dom.forceDisabled,false);
    assert.equal(dom.cancelDisabled,true);
  });
});
