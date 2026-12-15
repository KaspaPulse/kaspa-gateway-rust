import test from "node:test";
import assert from "node:assert/strict";
import {readFile} from "node:fs/promises";
import init, {kgwLogInitTab} from "../../apps/kaspa-gateway-desktop/frontend/generated/kgw_frontend_wasm/kgw_frontend_wasm.js";

const bytes = await readFile(new URL("../../apps/kaspa-gateway-desktop/frontend/generated/kgw_frontend_wasm/kgw_frontend_wasm_bg.wasm", import.meta.url));
await init({module_or_path: bytes});
const flush = () => new Promise(resolve => setImmediate(resolve));

// Real generated WASM with controlled IPC completions and a deterministic clock.
const timers = new Map(), reads = [], clears = [];
let serial = 0;
const win = new EventTarget(), doc = new EventTarget();
const clear = new EventTarget();
let output = {innerHTML: "", style: {}};
const panel = {
  hidden: true, isConnected: true,
  querySelector: key => key === "#logOutput" ? output : key === "#logClear" ? clear : null
};
Object.assign(doc, {hidden: false, getElementById: id => id === "log" ? panel : null, querySelector: panel.querySelector});
win.__TAURI__ = {core: {invoke(name, args) {
  const request = Promise.withResolvers();
  if (name === "kgw_log_read") {
    assert.equal(args.maxLines, 5000);
    reads.push(request);
  } else if (name === "kgw_log_clear") clears.push(request);
  else throw Error(name);
  return request.promise;
}}};
Object.assign(globalThis, {window: win, document: doc, localStorage: {getItem() {return null;}, setItem() {}},
  setInterval(fn, ms) {assert.equal(ms, 1200); timers.set(++serial, fn); return serial;},
  clearInterval(id) {timers.delete(id);}
});
Object.assign(win, {window: win, document: doc, localStorage: globalThis.localStorage,
  setInterval: globalThis.setInterval, clearInterval: globalThis.clearInterval});
async function tick(n = 1) {
  while (n--) {
    for (const fn of [...timers.values()]) fn();
    await flush();
  }
}
async function visibility(hidden) {
  doc.hidden = hidden;
  doc.dispatchEvent(new Event("visibilitychange"));
  await flush();
}

test("inactive log never polls, repeated mounting and slow IPC stay single-flight", async () => {
  kgwLogInitTab();
  await tick(5);
  assert.equal(reads.length, 0);
  assert.equal(timers.size, 0);
  panel.hidden = false;
  for (let i=0; i<10; i++) kgwLogInitTab();
  await tick(10);
  assert.equal(timers.size, 1);
  assert.equal(reads.length, 1);
});

test("hide and resume invalidate a pending result even if the same node returns", async () => {
  await visibility(true);
  assert.equal(timers.size, 0);
  await visibility(false);
  await visibility(false);
  assert.equal(reads.length, 1);
  reads[0].resolve(["obsolete"]);
  await flush();
  assert.equal(output.innerHTML, "");
  assert.equal(reads.length, 2);
  reads[1].resolve(["current"]);
  await flush();
  assert.match(output.innerHTML, /current/);
});

test("clear suppresses older reads and triggers one fresh read after completion", async () => {
  await tick();
  clear.dispatchEvent(new Event("click"));
  await tick(3);
  assert.equal(clears.length, 1);
  assert.equal(reads.length, 3);
  clears[0].resolve();
  await flush();
  reads[2].resolve(["pre-clear"]);
  await flush();
  assert.doesNotMatch(output.innerHTML, /pre-clear/);
  assert.equal(reads.length, 4);
  reads[3].resolve([]);
  await flush();
  assert.equal(output.innerHTML, "");
});

test("replacement output rejects stale errors and recovers from a current read error", async () => {
  await tick();
  const previous = output;
  output = {innerHTML:"", style:{}};
  kgwLogInitTab();
  reads[4].reject(new Error("retired"));
  await flush();
  assert.equal(previous.textContent, undefined);
  assert.equal(output.textContent, undefined);
  assert.equal(reads.length, 6);
  reads[5].reject(new Error("expected"));
  await flush();
  assert.match(output.textContent, /expected/);
  await tick();
  reads[6].resolve(["recovered"]);
  await flush();
  assert.match(output.innerHTML, /recovered/);
});

test("page cache and detached panels release the timer", async () => {
  win.dispatchEvent(new Event("pagehide"));
  await tick(2);
  assert.equal(timers.size, 0);
  win.dispatchEvent(new Event("pageshow"));
  await flush();
  assert.equal(reads.length, 8);
  panel.isConnected = false;
  await tick();
  reads[7].resolve(["detached"]);
  await flush();
  assert.equal(timers.size, 0);
  assert.doesNotMatch(output.innerHTML, /detached/);
});

test("log size, counts and filtering survive duplicate snapshots without replacing the text", async () => {
  const size = new EventTarget(), search = new EventTarget(), count = {};
  const fields = {"#logFontSize": size, "#logSearch": search, "#logCount": count};
  const originalQuery = panel.querySelector;
  panel.querySelector = key => fields[key] || originalQuery(key);
  panel.isConnected = true;
  let writes = 0, html = "";
  output = {style: {}, get innerHTML() {return html;}, set innerHTML(value) {writes++; html = value;}};
  let prefs = JSON.stringify({fontSize: "9"});
  localStorage.getItem = () => prefs;
  localStorage.setItem = (_, data) => {prefs = data;};
  kgwLogInitTab();
  await flush();
  const lines = ["2026-12-15 09:00:00 - ERROR - [Main] - <tag>", "plain text"];
  reads.at(-1).resolve(lines);
  await flush();
  assert.equal(size.value, "14");
  assert.equal(output.style.fontSize, "14px");
  assert.equal(count.textContent, "2 / 2");
  assert.match(html, /log-error/);
  assert.match(html, /&lt;tag&gt;/);
  assert.equal(writes, 1);
  await tick();
  reads.at(-1).resolve([...lines]);
  await flush();
  assert.equal(writes, 1);
  search.value = "plain";
  search.dispatchEvent(new Event("input"));
  assert.equal(count.textContent, "1 / 2");
  assert.equal(html, "plain text");
  size.value = "18";
  size.dispatchEvent(new Event("change"));
  assert.equal(output.style.fontSize, "18px");
  assert.equal(JSON.parse(prefs).fontSize, "18");
  await tick();
  reads.at(-1).reject(Error("read failed"));
  await flush();
  assert.equal(count.textContent, "-");
  const previousWrites = writes;
  await tick();
  reads.at(-1).resolve(lines);
  await flush();
  assert.equal(writes, previousWrites + 1);
  assert.equal(count.textContent, "1 / 2");
  await visibility(true);
});

test("the shipped log and bootstrap are independent of startup diagnostics", async () => {
  const base = new URL("../../apps/kaspa-gateway-desktop/frontend/", import.meta.url);
  const template = (await import(new URL("src/tabs/log/log.template.js", base))).default;
  for (const file of ["src/tabs/log/log.template.html", "src/tabs/log/log.html"]) {
    assert.equal(await readFile(new URL(file, base), "utf8"), template);
  }
  assert.match(template, /id="logOutput"/);
  assert.match(template, /id="logCount"/);
  assert.doesNotMatch(template, /kgwStartup|rc21Startup|startup-diagnostics|<details/i);
  const main = await readFile(new URL("main.js", base), "utf8");
  assert.doesNotMatch(main, /startup-os-evidence|kgw_startup_os_evidence/);
  assert.match(main, /startup-simple-rc21/);
  await assert.rejects(readFile(new URL("src/tabs/settings/startup-os-evidence-rc21.js", base)), {code: "ENOENT"});
});
