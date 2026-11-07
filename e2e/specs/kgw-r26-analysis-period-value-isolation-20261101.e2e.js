import assert from "node:assert/strict";
describe("R26 period select native vs programmatic isolated diagnostic", function () {
  it("records native select transition and DOM mutation independently", async function () {
    await browser.waitUntil(async()=>browser.execute(()=>typeof window.kgwOpenTab==="function"),{timeout:25000});
    const setup=await browser.execute(()=>{
      const api=window.kgwShellDisplayPreferencesR71;
      const apply=window.kgwShellApplyDisplayPreferencesDirectR73;
      if(!api||!apply)return false;
      const current=api.read();
      apply({...current,tabs:[...new Set([...(current.tabs||[]),"analysis","top-addresses"])]},"r26-period-transition-test");
      return true;
    });
    assert.equal(setup,true);
    const tab=await browser.$('[data-tab="analysis"]');
    await tab.waitForDisplayed({timeout:15000});
    await tab.click();
    await browser.waitUntil(async()=>browser.execute(()=>!!document.querySelector("#analysisTimeRange")?.getClientRects().length),{timeout:25000});
    const read=()=>browser.execute(()=>{
      const node=document.querySelector("#analysisTimeRange");
      return {value:node?.value,index:node?.selectedIndex,html:node?.outerHTML,
        selected:[...(node?.options||[])].map(o=>({value:o.value,selected:o.selected,defaultSelected:o.defaultSelected,text:o.textContent})),
        active:document.querySelector("#analysis")?.getAttribute("data-kgw-shell-active")};
    });
    const before=await read();
    await (await browser.$("#analysisTimeRange")).selectByAttribute("value","90d");
    const native=await read();
    await browser.execute(()=>{
      const node=document.querySelector("#analysisTimeRange");
      node.value="90d";
      node.dispatchEvent(new Event("change",{bubbles:true}));
    });
    const programmatic=await read();
    await browser.pause(650);
    const delayed=await read();
    console.log("R26_PERIOD_NATIVE_DIAGNOSTIC="+JSON.stringify({before,native,programmatic,delayed}));
    assert.equal(delayed.active,"true");
    assert.ok(["all","90d"].includes(delayed.value));
  });
});
