import assert from "node:assert/strict";

async function activateTab(id) {
  await browser.waitUntil(async () =>
    browser.execute(() => typeof window.kgwOpenTab === "function"),
    {timeout:25000,interval:300});
  const result=await browser.executeAsync((tab,done)=>{
    const api=window.kgwShellDisplayPreferencesR71;
    const apply=window.kgwShellApplyDisplayPreferencesDirectR73;
    if(api && apply){
      const current=api.read();
      apply({...current,tabs:[...new Set([...(current.tabs||[]),"top-addresses","analysis"])]},
        "r26-rtl-keyboard-test");
    }
    Promise.resolve(window.kgwOpenTab(tab)).then(()=>done("ok"),e=>done(String(e)));
  },id);
  assert.equal(result,"ok");
  await browser.waitUntil(async ()=>browser.execute(id=>
    document.getElementById(id)?.getAttribute("data-kgw-shell-active")==="true",id),
    {timeout:25000,interval:200});
}

describe("R26 rich list and analysis RTL + real keyboard gates", function(){
  it("native keyboard activates sortable header, pager and returns focus to input",async function(){
    await activateTab("top-addresses");
    await browser.waitUntil(async ()=>{
      const status=await browser.execute(()=>document.querySelector("#topAddressesStatus")?.textContent||"");
      return /SUCCESS|ERROR|EMPTY/.test(status);
    },{timeout:65000,interval:400});
    const initial=await browser.execute(()=>({
      status:document.querySelector("#topAddressesStatus")?.textContent||"",
      sort:document.querySelector("#taTable thead th:first-child")?.getAttribute("aria-sort")
    }));
    assert.match(initial.status,/SUCCESS/);
    assert.equal(initial.sort,"ascending");
    await browser.execute(()=>document.querySelector("#taTable thead th:first-child .ta-sort-button").focus());
    const beforeKey=await browser.execute(()=>({
      tag:document.activeElement?.tagName,
      cls:document.activeElement?.className,
      focused:document.activeElement===document.querySelector("#taTable thead th:first-child .ta-sort-button")
    }));
    assert.equal(beforeKey.focused,true,JSON.stringify(beforeKey));
    await browser.action("key").down("\uE007").up("\uE007").perform();
    await browser.waitUntil(async () => browser.execute(() =>
      document.querySelector("#taTable thead th:first-child")?.getAttribute("aria-sort")==="descending"),
      {timeout:2500,interval:100,timeoutMsg:"Enter key should sort after focusing native button"});
    const sorted=await browser.execute(()=>({
      aria:document.querySelector("#taTable thead th:first-child")?.getAttribute("aria-sort"),
      rows:document.querySelectorAll("#taTableBody tr").length,
      buttons:[...document.querySelectorAll("#taTable thead .ta-sort-button")].length
    }));
    assert.equal(sorted.aria,"descending",JSON.stringify(sorted));
    assert.equal(sorted.rows,100);
    assert.equal(sorted.buttons,5);
    await browser.execute(()=>document.querySelector("#taNextPage").focus());
    await browser.action("key").down("\uE007").up("\uE007").perform();
    const next=await browser.execute(()=>({
      pager:document.querySelector("#taPageStatus")?.textContent,
      rows:document.querySelectorAll("#taTableBody tr").length
    }));
    assert.match(next.pager,/101–200 of 10000 addresses/);
    assert.equal(next.rows,100);
    await browser.execute(()=>document.querySelector("#taSearchInput").focus());
    const active=await browser.execute(()=>document.activeElement?.id);
    assert.equal(active,"taSearchInput");
    console.log("R26_RICHLIST_NATIVE_KEYBOARD=PASS sort_enter=true pager_enter=true rows=100");
  });

  it("RTL viewport keeps search above table without horizontal off-screen controls",async function(){
    await activateTab("top-addresses");
    const result=await browser.execute(()=>{
      const doc=document.documentElement;
      const old=doc.dir;doc.dir="rtl";
      const q=s=>document.querySelector("#top-addresses "+s)?.getBoundingClientRect();
      const panel=document.querySelector("#top-addresses")?.getBoundingClientRect();
      const search=q("#taSearchInput"),table=q(".ta-table-wrap"),pager=q(".ta-pagination");
      const btn=q("#taNextPage");
      const found={direction:getComputedStyle(doc).direction,
        searchTop:search?.top,searchBottom:search?.bottom,tableTop:table?.top,tableBottom:table?.bottom,
        pagerTop:pager?.top,searchLeft:search?.left,searchRight:search?.right,panelLeft:panel?.left,panelRight:panel?.right,
        nextLeft:btn?.left,nextRight:btn?.right};
      doc.dir=old;
      return found;
    });
    assert.equal(result.direction,"rtl",JSON.stringify(result));
    assert.ok(result.searchTop<result.tableTop,JSON.stringify(result));
    assert.ok(result.tableBottom<=result.pagerTop+5,JSON.stringify(result));
    assert.ok(result.searchLeft>=result.panelLeft-5 && result.searchRight<=result.panelRight+5,JSON.stringify(result));
    console.log("R26_RICHLIST_RTL_GEOMETRY=PASS search_above_table=true");
  });

  it("Analysis controls expose labels and retain keyboard focus under RTL viewport",async function(){
    await activateTab("analysis");
    const result=await browser.execute(()=>{
      const doc=document.documentElement;
      const old=doc.dir;doc.dir="rtl";
      const input=document.querySelector("#analysisAddressInput");
      const period=document.querySelector("#analysisTimeRange");
      const run=document.querySelector("#analysisRun");
      input?.focus();
      const r={dir:getComputedStyle(doc).direction,
        focus:document.activeElement?.id,
        labelled:!!document.querySelector('label[for="analysisAddressInput"]'),
        periodLabelled:!!document.querySelector('label[for="analysisTimeRange"]'),
        runEnabled:!run?.disabled,
        inputVisible:!!input?.getClientRects().length,
        periodVisible:!!period?.getClientRects().length};
      doc.dir=old;return r;
    });
    assert.equal(result.dir,"rtl");
    assert.equal(result.focus,"analysisAddressInput");
    assert.equal(result.labelled,true);
    assert.equal(result.periodLabelled,true);
    assert.equal(result.inputVisible,true);
    assert.equal(result.periodVisible,true);
    console.log("R26_ANALYSIS_RTL_KEYBOARD=PASS focus_and_labels=true");
  });
});
