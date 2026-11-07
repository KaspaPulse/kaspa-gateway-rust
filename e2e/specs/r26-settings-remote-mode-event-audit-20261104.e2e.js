// R26 focused Settings DOM event audit; no network, no process start.
import path from "node:path";
import assert from "node:assert/strict";
import {artifactRoot,ensureDir,writeJson} from "../helpers/paths.mjs";
const proof={scope:"SETTINGS_REMOTE_OPTION_CHANGE_DOM_AUDIT",samples:[]};
async function save(){await ensureDir(artifactRoot);await writeJson(path.join(artifactRoot,"settings-mode-event-audit.json"),proof);}
async function sample(label){
 const v=await browser.execute(()=>{
   const mode=document.getElementById("kgwRemoteMode");
   const root=document.getElementById("kgwRemoteSettings");
   const start=document.getElementById("kgwRemoteStart");
   return {modeValue:mode?.value,rootMode:root?.dataset.mode,initialized:root?.dataset.r26Initialized,
    disabled:start?.disabled,scriptTag:!!document.querySelector('script[src*="settings-remote-r26.js"]'),
    scriptUrl:document.querySelector('script[src*="settings-remote-r26.js"]')?.src,
    stateText:document.getElementById("kgwRemoteStatus")?.textContent,
    tauri:typeof window.__TAURI__?.core?.invoke};
 });
 proof.samples.push({label,...v});return v;
}
describe("R26 Settings Remote selectable mode DOM diagnosis",function(){
 this.timeout(120000);
 it("observes actual option-change and input/change event path",async()=>{
  try{
   await (await browser.$('[data-tab="settings"]')).click();
   await (await browser.$("#kgwRemoteMode")).waitForDisplayed({timeout:30000});
   const before=await sample("before");
   const mode=await browser.$("#kgwRemoteMode");
   await mode.selectByAttribute("value","remote");
   const after=await sample("after_webdriver_select");
   await browser.execute(()=>document.getElementById("kgwRemoteMode")?.dispatchEvent(new Event("change",{bubbles:true})));
   const dispatched=await sample("after_explicit_browser_event");
   assert.equal(before.modeValue,"managed");
   assert.equal(after.modeValue,"remote");
   assert.equal(dispatched.modeValue,"remote");
   proof.status=(after.disabled===false?"PASS_NATIVE_WEBDRIVER_CHANGE_EVENT":"FAIL_WEBDRIVER_CHANGE_NOT_DISPATCHED");
   proof.nativeTauriAccessible=dispatched.tauri==="function";
  }catch(e){proof.error=String(e.stack||e);throw e;}
  finally{await save();console.log("R26_SETTINGS_MODE_AUDIT="+JSON.stringify(proof));}
 });
});
