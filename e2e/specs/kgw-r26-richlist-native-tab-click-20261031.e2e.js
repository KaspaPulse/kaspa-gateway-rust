import assert from "node:assert/strict";

async function openRichList() {
  await browser.waitUntil(async () => browser.execute(() => typeof window.kgwOpenTab==="function"), {timeout:30000});
  const setup=await browser.execute(()=>{
    const api=window.kgwShellDisplayPreferencesR71;
    const direct=window.kgwShellApplyDisplayPreferencesDirectR73;
    if (!api || !direct) return "missing display preferences API";
    const current=api.read();
    direct({...current,tabs:[...new Set([...(current.tabs||[]),"top-addresses","analysis"])]},"r26-native-user-navigation-test");
    return "ok";
  });
  assert.equal(setup,"ok");
  const tabButton=await browser.$('[data-tab="top-addresses"]');
  await tabButton.waitForDisplayed({timeout:15000});
  await tabButton.click();
  await browser.waitUntil(async()=>browser.execute(()=>{
    const panel=document.querySelector("#top-addresses");
    const button=panel?.querySelector(".ta-sort-button");
    const s=panel && getComputedStyle(panel);
    return !!button && !!button.getClientRects().length && panel?.getAttribute("data-kgw-shell-active")==="true" && s.display!=="none";
  }),{timeout:35000,interval:300});
  await browser.waitUntil(async()=>browser.execute(()=>/SUCCESS/.test(document.querySelector("#topAddressesStatus")?.textContent||"")),
    {timeout:60000,interval:400});
}

describe("R26 isolated real keyboard regression after pager fix",function(){
  it("Enter activates native sort and next/previous page with stable focus",async function(){
    await openRichList();
    const focus=await browser.execute(()=>{
      const el=document.querySelector("#taTable thead th:first-child .ta-sort-button");
      el?.focus();
      return {focused:document.activeElement===el,visible:!!el?.getClientRects().length,active:document.querySelector("#top-addresses")?.getAttribute("data-kgw-shell-active")};
    });
    assert.equal(focus.focused,true,JSON.stringify(focus));
    assert.equal(focus.visible,true,JSON.stringify(focus));
    await browser.action("key").down("\uE007").up("\uE007").perform();
    await browser.waitUntil(async()=>browser.execute(()=>document.querySelector("#taTable thead th:first-child")?.getAttribute("aria-sort")==="descending"),{timeout:3000,interval:120});
    const afterSort=await browser.execute(()=>({
      aria:document.querySelector("#taTable thead th:first-child")?.getAttribute("aria-sort"),
      focus:document.activeElement?.getAttribute("data-sort-key"),
      count:document.querySelectorAll("#taTableBody tr").length
    }));
    assert.equal(afterSort.aria,"descending");
    assert.equal(afterSort.focus,"rank","keyboard focus should persist through header rerender");
    assert.equal(afterSort.count,100);
    const pager=await browser.execute(()=>{
      const el=document.querySelector("#taNextPage");
      el?.focus();
      return {focused:document.activeElement===el,disabled:!!el?.disabled};
    });
    assert.equal(pager.focused,true,JSON.stringify(pager));
    assert.equal(pager.disabled,false);
    await browser.action("key").down("\uE007").up("\uE007").perform();
    await browser.waitUntil(async()=>browser.execute(()=>/101–200/.test(document.querySelector("#taPageStatus")?.textContent||"")),{timeout:3000,interval:120});
    const pages=await browser.execute(()=>({
      label:document.querySelector("#taPageStatus")?.textContent,
      count:document.querySelectorAll("#taTableBody tr").length
    }));
    assert.match(pages.label,/101–200 of 10000 addresses/);
    assert.equal(pages.count,100);
    console.log("R26_NATIVE_KEYBOARD_STABLE=PASS sort_enter=true focus_retained=true pager_enter=true pagesize=100");
  });
});
