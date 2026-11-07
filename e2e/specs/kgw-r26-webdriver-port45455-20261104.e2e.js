import assert from "node:assert/strict";
describe("R26 embedded WebDriver startup on fresh isolated root",function(){
  this.timeout(90000);
  it("proves an actual Tauri WebDriver session without starting any node",async function(){
    assert.ok(process.env.KASPA_GATEWAY_DATA_DIR?.includes("runtime-e2e-webdriver-port45455-20261104"));
    const result=await browser.execute(()=>({
      ready:document.readyState,
      body:Boolean(document.body),
      shell:Boolean(document.querySelector(".app-shell, [data-tab], .sidebar")),
      url:location.protocol
    }));
    console.log("R26_EMBEDDED_WEBDRIVER_FRESHROOT="+JSON.stringify(result));
    assert.ok(typeof browser.sessionId === 'string' && browser.sessionId.length>0, 'genuine WebDriver session');
    assert.equal(result.body,true);
    assert.ok(["interactive","complete"].includes(result.ready));
  });
});
