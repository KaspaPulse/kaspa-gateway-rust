//! Rust-owned orchestration of hermetic Node/WebView adapter regressions.
//! No native IPC, network access, or actual worker lifecycle actions are used.
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

const FRONTEND: &str = r###"
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import initRawWasm from './frontend/generated/kgw_frontend_wasm/kgw_frontend_wasm.js';
import { renderLocalMinerView, clearLocalMinerView } from './frontend/src/tabs/settings/scoped-local-miner-view-v60.js';
await initRawWasm({module_or_path:await readFile('./frontend/generated/kgw_frontend_wasm/kgw_frontend_wasm_bg.wasm')});

class Element {
 constructor(tag) {
  this.tag=tag;this.children=[];this.listeners={};this.dataset={};this.style={};
  this.attrs={};this.textContent='';this.isConnected=true;this.hidden=false;
  this.scrollHeight=0;this.scrollTop=0;this.clientHeight=0;
 }
 append(...children){this.children.push(...children);}
 setAttribute(key,value){this.attrs[key]=value;}
 addEventListener(key,fn){this.listeners[key]=fn;}
}
globalThis.document={documentElement:{lang:'en'},visibilityState:'visible',createElement:tag=>new Element(tag)};
let clock=100;
globalThis.performance={now:()=>clock};
const setClipboard=writeText=>Object.defineProperty(globalThis,'navigator',{configurable:true,value:{clipboard:{writeText}}});
const view=(text='CPU log',generation='1')=>({
 network:'testnet10',workerPid:123,bridgeEpoch:'1',sessionOpen:true,devices:null,
 cpu:{generation,active:true,text,discarded:0},
 gpu:{generation:'0',active:false,text:'',discarded:0}
});
function setup(data=view()){
 const root=new Element('div');document.documentElement.lang='en';document.visibilityState='visible';clock=100;
 assert.equal(renderLocalMinerView(root,data,clock),true);
 const section=root.children[0], details=section.children[2];
 const [,,copy,status,pre]=details.children;
 assert.equal(status.attrs.role,'status');
 return {root,section,copy,status,pre};
}
test('clipboard success reports completion only after write resolves',async()=>{
 const {copy,status}=setup();let done;let sent;
 setClipboard(text=>{sent=text;return new Promise(resolve=>{done=resolve;});});
 const pending=copy.listeners.click();assert.equal(sent,'CPU log');assert.equal(status.textContent,'');
 done();await pending;assert.equal(status.textContent,'Log copied');
});
test('clipboard rejection reports failure, not success',async()=>{
 const {copy,status}=setup();setClipboard(async()=>{throw Error('denied');});
 await copy.listeners.click();assert.equal(status.textContent,'Could not copy log');
});
test('missing clipboard API reports failure in Arabic',async()=>{
 const {copy,status}=setup();document.documentElement.lang='ar';
 Object.defineProperty(globalThis,'navigator',{configurable:true,value:{}});
 await copy.listeners.click();assert.equal(status.textContent,'\u062a\u0639\u0630\u0651\u0631 \u0646\u0633\u062e \u0627\u0644\u0633\u062c\u0644');
});
test('new log generation rejects late clipboard completion',async()=>{
 const {root,copy,status}=setup();let done;
 setClipboard(()=>new Promise(resolve=>{done=resolve;}));
 const pending=copy.listeners.click();renderLocalMinerView(root,view('updated','2'),clock);
 done();await pending;assert.equal(status.textContent,'');
});
test('hidden or cleared source rejects late completion and new clicks',async()=>{
 const {root,copy,status,pre}=setup();let done;let calls=0;
 setClipboard(()=>{calls++;return new Promise(resolve=>{done=resolve;});});
 const pending=copy.listeners.click();clearLocalMinerView(root,false);
 done();await pending;assert.equal(status.textContent,'');assert.equal(pre.textContent,'');
 assert.equal(copy.disabled,true);await copy.listeners.click();assert.equal(calls,1);
});
test('identical refresh preserves completion, changed text clears it',async()=>{
 const {root,copy,status}=setup();setClipboard(async()=>{});
 await copy.listeners.click();renderLocalMinerView(root,view(),clock);assert.equal(status.textContent,'Log copied');
 renderLocalMinerView(root,view('new text'),clock);assert.equal(status.textContent,'');
});
test('newer click wins when older clipboard promise finishes last',async()=>{
 const {copy,status}=setup();const waits=[];
 setClipboard(()=>new Promise((resolve,reject)=>waits.push({resolve,reject})));
 const first=copy.listeners.click();const second=copy.listeners.click();
 waits[1].resolve();await second;waits[0].reject(Error('old'));await first;
 assert.equal(status.textContent,'Log copied');
});
test('scoped raw clipboard refuses expired and hidden evidence without renewing timestamp',async()=>{
 const {root,copy,pre,status}=setup();let calls=0;
 setClipboard(async()=>{calls++;});
 clock=8099;await copy.listeners.click();assert.equal(calls,1);
 clock=8100;await copy.listeners.click();
 assert.equal(calls,1);assert.equal(pre.textContent,'');assert.equal(copy.disabled,true);
 assert.equal(renderLocalMinerView(root,view(),100),false);
 assert.equal(renderLocalMinerView(root,view(),clock),true);
 document.visibilityState='hidden';
 await copy.listeners.click();assert.equal(calls,1);
 document.visibilityState='visible';
 let done;setClipboard(()=>new Promise(resolve=>{done=resolve;}));
 const pending=copy.listeners.click();clock+=8000;done();await pending;
 assert.equal(status.textContent,'');
});
"###;

const EXPLORER_DATE: &str = r###"
import { test } from 'node:test';
import assert from 'node:assert/strict';
const { readFile } = await import('node:fs/promises');
const { default: initExplorerWasm, explorerResetDateRange } =
 await import('./frontend/generated/kgw_frontend_wasm/kgw_frontend_wasm.js');
await initExplorerWasm({module_or_path:await readFile('./frontend/generated/kgw_frontend_wasm/kgw_frontend_wasm_bg.wasm')});
const nativeDate=globalThis.Date;
function fixedDate(stamp, fn){
 const oldTz=process.env.TZ;
 globalThis.Date=class extends nativeDate {
  constructor(...args){super(...(args.length?args:[stamp]));}
  static now(){return new nativeDate(stamp).getTime();}
 };
 try{return fn();}
 finally{globalThis.Date=nativeDate;if(oldTz===undefined)delete process.env.TZ;else process.env.TZ=oldTz;}
}
function dateControls(missing=[]){
 const fields={};let dispatched=0;
 for(const key of ['explorerFromDate','explorerToDate','explorerFromDateNative','explorerToDateNative']){
  if(!missing.includes(key))fields['#'+key]={value:'2025-06-12',dispatchEvent(){dispatched++;}};
 }
 return {fields,section:{querySelector:s=>fields[s]??null},events:()=>dispatched};
}
test('explicit reset uses UTC before midnight in Riyadh and synchronizes native inputs',()=>{
 fixedDate('2026-12-13T22:30:00Z',()=>{
  process.env.TZ='Asia/Riyadh';
  assert.equal(new Date().getDate(),14);
  const {fields,section,events}=dateControls();
  assert.equal(explorerResetDateRange(section),true);
  assert.equal(fields['#explorerFromDate'].value,'2021-11-07');
  assert.equal(fields['#explorerFromDateNative'].value,'2021-11-07');
  assert.equal(fields['#explorerToDate'].value,'2026-12-13');
  assert.equal(fields['#explorerToDateNative'].value,'2026-12-13');
  assert.equal(events(),0);
 });
});
test('explicit reset uses UTC after midnight even on previous local day',()=>{
 fixedDate('2026-12-14T01:15:00Z',()=>{
  process.env.TZ='America/Los_Angeles';
  assert.equal(new Date().getDate(),13);
  const {fields,section,events}=dateControls();
  assert.equal(explorerResetDateRange(section),true);
  assert.equal(fields['#explorerToDate'].value,'2026-12-14');
  assert.equal(fields['#explorerToDateNative'].value,'2026-12-14');
  assert.equal(events(),0);
 });
});
test('explicit reset rejects incomplete required range without changing remaining field',()=>{
 const {fields,section,events}=dateControls(['explorerToDate']);
 assert.equal(explorerResetDateRange(section),false);
 assert.equal(fields['#explorerFromDate'].value,'2025-06-12');
 assert.equal(fields['#explorerFromDateNative'].value,'2025-06-12');
 assert.equal(events(),0);
});
test('explicit reset works without optional native picker fields and is idempotent',()=>{
 fixedDate('2026-12-14T12:00:00Z',()=>{
  const {fields,section,events}=dateControls(['explorerFromDateNative','explorerToDateNative']);
  assert.equal(explorerResetDateRange(section),true);
  assert.equal(explorerResetDateRange(section),true);
  assert.equal(fields['#explorerFromDate'].value,'2021-11-07');
  assert.equal(fields['#explorerToDate'].value,'2026-12-14');
  assert.equal(events(),0);
 });
});

"###;

const DATABASE_ALERT: &str = r###"

import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
const {default:init,settingsDatabaseInstallMaintenance}=await import('./frontend/generated/kgw_frontend_wasm/kgw_frontend_wasm.js');
await init({module_or_path:await readFile('./frontend/generated/kgw_frontend_wasm/kgw_frontend_wasm_bg.wasm')});
class Node {
 constructor(tag,id=''){this.tag=tag;this.id=id;this.className='';this.dataset={};this.attributes={};this.children=[];this.textContent='';this.hidden=false;this.disabled=false;}
 appendChild(node){this.children.push(node);return node;}
 setAttribute(k,v){this.attributes[k]=v;}
 querySelector(selector){return this.children.find(n=>selector==='.'+n.className)??null;}
 closest(selector){
  if(selector==='#settingsDbFailureAlert .kgw-db-failure-close')return this.className==='kgw-db-failure-close'?this:null;
  if(selector==='#settingsDatabaseRows tr')return null;
  return selector.split(',').includes('#'+this.id)?this:null;
 }
}
const callbacks=[], panel=new Node('div'), rows=new Node('tbody','settingsDatabaseRows'), backup=new Node('button','settingsDbBackup'), del=new Node('button','settingsDbDelete');
const find=id=>[rows,backup,del,...panel.children].find(n=>n.id===id)??null;
globalThis.document={documentElement:{lang:'en'},getElementById:find,querySelector:s=>s==='#settingsDatabaseRows'?rows:s.includes('.database-panel')?panel:null,createElement:tag=>new Node(tag),addEventListener:(type,cb)=>{assert.equal(type,'click');callbacks.push(cb);}};
globalThis.window=globalThis;
const calls=[];let failure=true;
globalThis.__TAURI__={core:{invoke:async cmd=>{
 calls.push(cmd);assert.equal(cmd,'kgw_settings_database_backup');
 if(failure)throw new Error('<script>fixture</script>');
 return {rows:[],message:'Backup completed.'};
}}};
const activate=async target=>{
 const event={target,preventDefault(){},stopImmediatePropagation(){}};
 for(const cb of callbacks)cb(event);
 await new Promise(resolve=>setImmediate(resolve));
};
const alert=()=>find('settingsDbFailureAlert');
settingsDatabaseInstallMaintenance();
settingsDatabaseInstallMaintenance();
test('maintenance registers one owner',()=>{assert.equal(callbacks.length,2);assert.equal(alert(),null);});
test('mocked backup rejection creates accessible text-only alert',async()=>{
 await activate(backup);const a=alert();assert.ok(a);assert.equal(a.hidden,false);assert.equal(a.attributes.role,'alert');
 assert.equal(a.attributes['data-kgw-no-i18n'],'true');
 assert.equal(a.querySelector('.kgw-db-failure-message').textContent,'Database action failed: <script>fixture</script>');
 assert.equal(a.querySelector('.kgw-db-failure-close').attributes['aria-label'],'Dismiss database error');
 assert.equal(calls.length,1);
});
test('dismiss does not issue IPC; repeat failure reopens same banner',async()=>{
 const a=alert();await activate(a.querySelector('.kgw-db-failure-close'));assert.equal(a.hidden,true);assert.equal(calls.length,1);
 await activate(backup);assert.equal(alert(),a);assert.equal(a.hidden,false);assert.equal(panel.children.length,1);assert.equal(calls.length,2);
});
test('Arabic dismissal label and successful backup clear prior error',async()=>{
 document.documentElement.lang='ar-SA';
 await activate(backup);const a=alert();assert.equal(a.querySelector('.kgw-db-failure-close').attributes['aria-label'],'\u0625\u063a\u0644\u0627\u0642 \u062a\u0646\u0628\u064a\u0647 \u062e\u0637\u0623 \u0642\u0627\u0639\u062f\u0629 \u0627\u0644\u0628\u064a\u0627\u0646\u0627\u062a');
 failure=false;await activate(backup);assert.equal(a.hidden,true);assert.equal(rows.dataset.kgwLastStatus,'Backup completed.');assert.equal(calls.length,4);
});
"###;

const CHAIN_LINKS: &str = r###"
import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
const {default:init,chainRecordLinksInstall}=await import('./frontend/generated/kgw_frontend_wasm/kgw_frontend_wasm.js');
await init({module_or_path:await readFile('./frontend/generated/kgw_frontend_wasm/kgw_frontend_wasm_bg.wasm')});
const ID='a'.repeat(64);
class Node {
 constructor(id='',tag='div'){this.id=id;this.tag=tag;this.dataset={};this.textContent='';this.value='';this.attrs=new Map();this.classes=new Set();this.selectors=new Map();this.parentElement=null;this.children=[];
 this.classList={contains:k=>this.classes.has(k),add:k=>this.classes.add(k),remove:k=>this.classes.delete(k)};}
 getAttribute(k){return this.attrs.get(k)??null;}
 setAttribute(k,v){this.attrs.set(k,v);}
 removeAttribute(k){this.attrs.delete(k);}
 querySelector(s){return this.selectors.get(s)??null;}
 closest(s){
  if(s==='button,td,div,span,strong,a')return this;
  if(s==='#explorerSelectedTxId,#kcvSearchCompactLabel,.kgw-chain-record-link')return ['explorerSelectedTxId','kcvSearchCompactLabel'].includes(this.id)||this.classes.has('kgw-chain-record-link')?this:null;
  if(s==='#'+this.id)return this;
  return this.selectors.get(s)??null;
 }
}
const selected=new Node('explorerSelectedTxId'),root=new Node('kgwMain'),compact=new Node('kcvSearchCompactLabel'),kcv=new Node('kcv'),kind=new Node('kcvLookupKind'),value=new Node('kcvLookupValue');
selected.textContent=ID;selected.setAttribute('title','original');
compact.selectors.set('#kcv',kcv);
const ids=new Map([selected,root,compact,kcv,kind,value].map(n=>[n.id,n]));
const callbacks=new Map(),frames=[],calls=[];let observer;
globalThis.window=globalThis;
globalThis.document={getElementById:id=>ids.get(id)??null,querySelectorAll:()=>[],addEventListener:(name,cb,capture)=>{assert.equal(capture,true);if(!callbacks.has(name))callbacks.set(name,[]);callbacks.get(name).push(cb);}};
globalThis.MutationObserver=class{constructor(cb){this.cb=cb;observer=this;}observe(node,options){assert.equal(node,root);assert.equal(options.childList,true);assert.equal(options.characterData,true);}};
globalThis.requestAnimationFrame=cb=>{frames.push(cb);return frames.length;};
globalThis.__TAURI__={core:{invoke:async (cmd,args)=>{assert.equal(cmd,'kgw_open_chain_record_v1');calls.push(args);return 'fixture only';}}};
const fire=async (name,target,extra={})=>{
 const e={target,isTrusted:true,button:0,key:'Enter',defaultPrevented:false,preventDefault(){this.defaultPrevented=true;},stopImmediatePropagation(){this.stopped=true;},...extra};
 for(const cb of callbacks.get(name)||[])cb(e);
 await new Promise(resolve=>setImmediate(resolve));
 return e;
};
function flush(){while(frames.length)frames.shift()();}
chainRecordLinksInstall();chainRecordLinksInstall();
test('one capture owner and valid record decorated',()=>{assert.equal(callbacks.get('click').length,1);assert.equal(callbacks.get('keydown').length,1);assert.equal(selected.getAttribute('role'),'link');assert.equal(selected.getAttribute('tabindex'),'0');});
test('trusted click invokes only the typed record IPC',async()=>{const e=await fire('click',selected);assert.equal(e.defaultPrevented,true);assert.deepEqual(calls,[{kind:'transaction',value:ID}]);});
test('synthetic, modifier, non-primary and busy clicks do not dispatch',async()=>{
 for(const extra of [{isTrusted:false},{ctrlKey:true},{shiftKey:true},{button:2},{defaultPrevented:true}])await fire('click',selected,extra);
 globalThis.__kgwExplorerTransactionEngineBusy=true;await fire('click',selected);globalThis.__kgwExplorerTransactionEngineBusy=false;assert.equal(calls.length,1);
});
test('keyboard Enter dispatches once and repeated or different key does not',async()=>{await fire('keydown',selected,{key:'Enter'});await fire('keydown',selected,{repeat:true});await fire('keydown',selected,{key:' '});assert.equal(calls.length,2);});
test('invalid identifier restores preexisting accessibility attributes',async()=>{
 selected.textContent='invalid';observer.cb([],observer);observer.cb([],observer);assert.equal(frames.length,1);flush();
 assert.equal(selected.getAttribute('role'),null);assert.equal(selected.getAttribute('tabindex'),null);assert.equal(selected.getAttribute('title'),'original');assert.equal(selected.classes.has('kgw-chain-record-link'),false);
 await fire('click',selected);assert.equal(calls.length,2);
});
test('compact KCV address is typed and invalid changes remove link metadata',async()=>{
 kind.value='address';value.value='kaspa:'+'q'.repeat(18);await fire('input',value);flush();
 assert.equal(compact.getAttribute('role'),'link');await fire('keydown',compact);assert.equal(calls.length,3);assert.deepEqual(calls.at(-1),{kind:'address',value:value.value});
 value.value='kaspatest:'+'q'.repeat(18);await fire('change',value);flush();assert.equal(compact.getAttribute('role'),null);await fire('click',compact);assert.equal(calls.length,3);
});
test('outpoint requires a matching row and valid bounded output index',async()=>{
 const output=new Node('output','td'),row=new Node('row','tr'),table=new Node('table');row.parentElement=table;table.children=[row];output.selectors.set('#kcv',kcv);output.selectors.set('#kcvOutputsTable tbody tr td:first-child',output);output.selectors.set('tr',row);
 const raw=new Node('kcvLookupRaw');ids.set(raw.id,raw);raw.textContent=JSON.stringify({utxos:[{outpoint:ID+':65535'}]});output.textContent='wrong';
 await fire('click',output);assert.equal(calls.length,3);output.textContent=ID+':65535';await fire('click',output);assert.equal(calls.length,4);assert.deepEqual(calls.at(-1),{kind:'outpoint',value:ID+':65535'});
 raw.textContent=JSON.stringify({utxos:[{outpoint:ID+':65536'}]});output.textContent=ID+':65536';await fire('click',output);assert.equal(calls.length,4);
});
"###;

const HEADER_EVIDENCE: &str = r###"
import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
const {default:init,headerLiveMetricsApplySnapshot:apply,headerLiveMetricsRefreshSelectedCurrencyPrice:refresh,headerLiveMetricsSelectedCurrencyValue:selectedValue,headerLiveMetricsExpireSamples:expire,parseHeaderUsdPrice:usdPrice,headerLiveMetricsInit:startHeader,headerLiveMetricsInstallModule:installHeader}=await import('./frontend/generated/kgw_frontend_wasm/kgw_frontend_wasm.js');
await init({module_or_path:await readFile('./frontend/generated/kgw_frontend_wasm/kgw_frontend_wasm_bg.wasm')});
let now=Date.parse('2026-12-14T12:00:00Z');
const realDate=globalThis.Date;
globalThis.Date=class extends realDate{constructor(...args){super(...(args.length?args:[now]));}static now(){return now;}};
class Node{constructor(id){this.id=id;this.dataset={};this.textContent='';this.title='';this.attrs={};}
setAttribute(k,v){this.attrs[k]=v;}removeAttribute(k){delete this.attrs[k];}}
const ids=new Map(['kgwHeaderPrice','kgwHeaderPriceBox','kgwHeaderHashrate','kgwHeaderHashrateBox','kgwHeaderDifficulty','kgwHeaderDifficultyBox','shellCurrencySelect'].map(id=>[id,new Node(id)]));
const el=id=>ids.get(id);
el('shellCurrencySelect').value='USD';
globalThis.window=globalThis;
globalThis.document={documentElement:new Node('html'),getElementById:id=>el(id)??null,querySelector:s=>el(s.slice(1))??null};
const pending=[];let calls=0;
globalThis.__kgwKaspaUsdPrice=999;
globalThis.document.body={innerText:'Fake 987 USD'};
globalThis.__kgwHeaderRustResolveInvoke=async()=>cmd=>{assert.equal(cmd,'kgw_get_kaspa_prices');calls++;return new Promise((resolve,reject)=>pending.push({resolve,reject}));};
const metric=(value,epoch=now,status='ok',source='fixture')=>({value,updated_at_epoch_ms:epoch,status,source});
const snapshot=(p=metric('0.25 USD'),h=metric('12 TH/s'),d=metric('100'))=>({price:p,hashrate:h,difficulty:d});
const flush=()=>new Promise(resolve=>setImmediate(resolve));
const price=()=>el('kgwHeaderPrice'),box=()=>el('kgwHeaderPriceBox'),hash=()=>el('kgwHeaderHashrate');
test('unverified DOM and legacy globals are not USD evidence',()=>{
 price().textContent='SAR 100';assert.equal(usdPrice(),0);
});
test('snapshot preserves actual sample time and source',()=>{
 const epoch=now-1000;apply(snapshot(metric('0.25 USD',epoch),metric('12 TH/s',epoch)));
 assert.equal(price().dataset.kgwSampleEpochMs,String(epoch));assert.equal(price().dataset.kgwSource,'fixture');
 assert.equal(price().textContent,'$0.25');assert.equal(usdPrice(),0.25);assert.equal(hash().dataset.liveStatus,'ok');assert.match(box().title,/Status: OK/);
});
test('invoke failure keeps last known sample time rather than failure time',()=>{
 const old=hash().dataset.kgwSampleEpochMs;now+=10000;
 apply(snapshot(metric('Error',now,'error','Tauri invoke'),metric('Error',now,'error','Tauri invoke')));
 assert.equal(hash().dataset.liveStatus,'stale');assert.equal(hash().dataset.kgwSampleEpochMs,old);
 assert.equal(hash().textContent,'12 TH/s');assert.equal(price().dataset.liveStatus,'stale');
});
test('missing or future timestamps do not display live metrics',()=>{
 apply(snapshot(metric('0.30 USD',now+1),metric('50 TH/s',0)));
 assert.equal(price().dataset.liveStatus,'error');assert.equal(hash().textContent,'Error');
 assert.equal(hash().dataset.kgwUpdatedAt,'Unknown');
});
test('selected currency waits for its own quote and coalesces overlapping requests',async()=>{
 el('shellCurrencySelect').value='SAR';const a=refresh('switch');await flush();
 assert.equal(price().textContent,'-');assert.equal(calls,1);
 el('shellCurrencySelect').value='EUR';const b=refresh('switch-again');assert.equal(await b,false);assert.equal(calls,1);
 pending[0].resolve({prices:{usd:0.25,sar:0.9375,eur:0.23},source:'fx fixture',fetched_at_ms:now-1000});
 assert.equal(await a,true);assert.match(price().textContent,/0.23/);assert.equal(price().dataset.kgwSelectedCurrency,'EUR');assert.equal(usdPrice(),0.25);assert.equal(price().dataset.kgwSampleEpochMs,String(now-1000));
});
test('missing new currency never reuses old currency or raw USD',async()=>{
 el('shellCurrencySelect').value='KAS';const p=refresh('unsupported');await flush();
 assert.equal(price().textContent,'-');pending[1].resolve({prices:{usd:0.25,sar:0.9375},source:'fx fixture',fetched_at_ms:now});
 assert.equal(await p,false);assert.equal(price().dataset.liveStatus,'error');assert.equal(selectedValue('0.25 USD','SAR 0.9375'),'-');
});
test('older FX result cannot overwrite newer accepted quote',async()=>{
 el('shellCurrencySelect').value='SAR';const p=refresh('older');await flush();pending[2].resolve({prices:{usd:0.1,sar:0.375},source:'older',fetched_at_ms:now-5000});
 assert.equal(await p,true);assert.match(price().textContent,/0.9375/);assert.equal(price().dataset.liveStatus,'stale');assert.equal(price().dataset.kgwSource,'fx fixture');
});
test('expired readings are cleared without a new IPC response',()=>{
 now+=600001;assert.equal(usdPrice(),0);expire();assert.equal(usdPrice(),0);assert.equal(price().textContent,'Error');assert.equal(price().dataset.liveStatus,'error');assert.equal(price().dataset.kgwUpdatedAt,'Unknown');assert.equal(selectedValue('0.25 USD','SAR 0.9375'),'-');
});
test('one lifecycle owner, two timers, delegated currency and hidden pause/resume',async()=>{
 const doc=globalThis.document,handlers=new Map(),timers=new Map(),commands=[];
 const originalSet=globalThis.setInterval,originalClear=globalThis.clearInterval;let next=0;
 doc.readyState='loading';doc.hidden=false;
 doc.addEventListener=(kind,cb,options)=>{const list=handlers.get(kind)??[];list.push({cb,options});handlers.set(kind,list);};
 const fire=(kind,target=doc)=>{for(const entry of [...(handlers.get(kind)??[])]){if(entry.options?.once)handlers.set(kind,handlers.get(kind).filter(x=>x!==entry));entry.cb({target});}};
 globalThis.setInterval=(cb,ms)=>{const id=++next;timers.set(id,{cb,ms});return id;};
 globalThis.clearInterval=id=>timers.delete(id);
 for(const name of ['kgwHeaderClock','kgwHeaderClockTime','kgwHeaderClockDate'])ids.set(name,new Node(name));
 el('kgwHeaderClock').style={};
 el('shellCurrencySelect').value='USD';
 globalThis.__kgwHeaderRustResolveInvoke=async()=>async cmd=>{
  commands.push(cmd);
  if(cmd==='kgw_get_kaspa_prices')return {prices:{usd:0.25,sar:0.9375},source:'lifecycle fx',fetched_at_ms:now};
  return snapshot();
 };
 try{
  installHeader();installHeader();startHeader();
  assert.equal((handlers.get('DOMContentLoaded')??[]).length,1);assert.equal(timers.size,0);
  doc.readyState='interactive';fire('DOMContentLoaded');await flush();
  assert.equal(handlers.get('change').length,1);assert.equal(handlers.get('visibilitychange').length,1);
  assert.deepEqual([...timers.values()].map(x=>x.ms).sort((a,b)=>a-b),[1000,15000]);
  assert.deepEqual(commands,['kgw_live_metrics_refresh_now']);
  assert.match(el('kgwHeaderClockTime').textContent,/^[0-9]{2}:[0-9]{2}:[0-9]{2}$/);
  installHeader();startHeader();fire('visibilitychange');await flush();
  assert.equal(next,2);assert.equal(commands.length,1);
  fire('change',new Node('unrelated'));await flush();assert.equal(commands.length,1);
  const replacement=new Node('shellCurrencySelect');replacement.value='SAR';ids.set(replacement.id,replacement);
  fire('change',replacement);await flush();
  assert.deepEqual(commands,['kgw_live_metrics_refresh_now','kgw_get_kaspa_prices']);
  assert.equal(price().dataset.kgwSelectedCurrency,'SAR');
  const beforeHidden=[...timers.values()].map(x=>x.cb);
  doc.hidden=true;fire('visibilitychange');assert.equal(timers.size,0);
  fire('change',replacement);await flush();assert.equal(commands.length,2);
  doc.hidden=false;fire('visibilitychange');await flush();
  assert.equal(timers.size,2);assert.equal(next,4);assert.equal(commands.at(-1),'kgw_live_metrics_snapshot');
  fire('visibilitychange');await flush();assert.equal(next,4);assert.equal(commands.length,3);
  assert.equal(price().dataset.kgwSelectedCurrency,'SAR');
  doc.hidden=true;fire('visibilitychange');assert.equal(timers.size,0);
 }finally{
  doc.hidden=true;fire('visibilitychange');globalThis.setInterval=originalSet;globalThis.clearInterval=originalClear;
 }
});
"###;

const FETCH_LOCK: &str = r###"
import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
const {default:init,fetchInteractionLockInstall:install,fetchInteractionLockSetEngineBusy:engine,explorerSetStatus:setStatus}=await import('./frontend/generated/kgw_frontend_wasm/kgw_frontend_wasm.js');
await init({module_or_path:await readFile('./frontend/generated/kgw_frontend_wasm/kgw_frontend_wasm_bg.wasm')});
class Node {
 constructor(id,allowed=false){this.id=id;this.allowed=allowed;this.dataset={};this.attrs=new Map();this.disabled=false;this.style={};this.classList={add(){},remove(){}};this.textContent='';}
 getAttribute(k){return this.attrs.get(k)??null;}
 hasAttribute(k){return this.attrs.has(k);}
 setAttribute(k,v){this.attrs.set(k,v);}
 removeAttribute(k){this.attrs.delete(k);}
 closest(s){return this.allowed||this.allowedParent?this:null;}
 querySelector(){return this.allowedChild??null;}
 blur(){this.blurred=true;}
}
const root=new Node('html'),body=new Node('body'),normal=new Node('shellCurrencySelect'),disabled=new Node('intrinsic-disabled'),cancel=new Node('explorerCancel',true),log=new Node('log',true),explorer=new Node('explorer',true),parent=new Node('allowed-parent'),alreadyInert=new Node('intrinsic-inert'),ready=new Node('kgwShellReadyStatus');
disabled.disabled=true;disabled.setAttribute('aria-disabled','true');alreadyInert.setAttribute('inert','inert');parent.allowedChild=cancel;
normal.style.pointerEvents='auto';normal.setAttribute('aria-disabled','false');
const nodes=[normal,disabled,cancel,log,explorer,parent,alreadyInert];
const ids=new Map([root,body,ready,...nodes].map(n=>[n.id,n]));
const docListeners=new Map(),winListeners=new Map(),events=[],micro=[];
const add=(map,name,cb)=>{if(!map.has(name))map.set(name,[]);map.get(name).push(cb);};
let observer;
globalThis.window=globalThis;
globalThis.document={documentElement:root,body,head:{appendChild(){}},activeElement:normal,createElement:()=>new Node('style'),getElementById:id=>ids.get(id)??null,querySelectorAll:()=>nodes,addEventListener:(n,cb,o)=>{assert.equal(o.capture,true);assert.equal(o.passive,false);add(docListeners,n,cb);}};
globalThis.addEventListener=(n,cb)=>add(winListeners,n,cb);
globalThis.dispatchEvent=e=>{events.push(e.type);for(const cb of winListeners.get(e.type)||[])cb(e);return true;};
globalThis.Event=class{constructor(type){this.type=type;}};
globalThis.MutationObserver=class{constructor(cb){this.cb=cb;this.active=false;observer=this;}observe(node){assert.equal(node,root);this.active=true;}disconnect(){this.active=false;}};
globalThis.queueMicrotask=cb=>micro.push(cb);
const flush=()=>{while(micro.length)micro.shift()();};
const fire=(name,target,key='')=>{const e={target,key,preventDefault(){this.prevented=true;},stopImmediatePropagation(){this.stopped=true;},stopPropagation(){}};for(const cb of docListeners.get(name)||[])cb(e);return e;};
const compat=busy=>dispatchEvent({type:'kgw:explorer-fetch-busy',detail:{busy}});
install();install();
test('single capture owner and no observer while idle',()=>{assert.equal(docListeners.get('click').length,1);assert.equal(observer.active,false);assert.equal(fire('click',normal).prevented,undefined);});
test('overlay preserves native disabled state and keeps Cancel and Log reachable',()=>{
 engine(true);assert.equal(root.getAttribute('data-kgw-fetch-lock'),'active');assert.equal(observer.active,true);assert.equal(normal.hasAttribute('inert'),true);assert.equal(normal.disabled,false);assert.equal(disabled.disabled,true);assert.equal(normal.getAttribute('aria-disabled'),'false');assert.equal(normal.style.pointerEvents,'auto');assert.equal(normal.blurred,true);
 for(const node of [cancel,log,explorer,parent])assert.equal(node.hasAttribute('inert'),false);
 assert.equal(fire('click',normal).prevented,true);assert.equal(fire('click',cancel).prevented,undefined);assert.equal(fire('click',log).prevented,undefined);assert.equal(fire('keydown',body,'Tab').prevented,undefined);
});
test('compatibility false cannot release actual engine claim',()=>{compat(false);assert.equal(normal.hasAttribute('inert'),true);assert.equal(root.getAttribute('data-kgw-fetch-lock'),'active');});
test('recreated controls receive overlay and detached controls are restored immediately',()=>{
 const n=new Node('new-control');nodes.push(n);observer.cb([]);observer.cb([]);assert.equal(micro.length,1);flush();assert.equal(n.hasAttribute('inert'),true);
 nodes.splice(nodes.indexOf(n),1);observer.cb([]);flush();assert.equal(n.hasAttribute('inert'),false);assert.equal(n.hasAttribute('data-kgw-fetch-lock-owned'),false);
});
test('engine completion removes only its overlay, never intrinsic or updated disabled state',()=>{
 normal.disabled=true;disabled.disabled=false;engine(false);
 assert.equal(root.hasAttribute('data-kgw-fetch-lock'),false);assert.equal(normal.hasAttribute('inert'),false);assert.equal(normal.disabled,true);assert.equal(disabled.disabled,false);assert.equal(alreadyInert.getAttribute('inert'),'inert');assert.equal(observer.active,false);assert.equal(fire('click',normal).prevented,undefined);assert.equal(events.at(-1),'kgw:explorer-fetch-owner-settled');
});
test('compatibility-only lock is released without touching intrinsic state',()=>{compat(true);assert.equal(normal.hasAttribute('inert'),true);compat(false);assert.equal(normal.hasAttribute('inert'),false);assert.equal(normal.disabled,true);assert.equal(observer.active,false);});
test('terminal Explorer errors use the visible shell region and survive busy release',()=>{
 const local=new Node('explorerStatus');const section={querySelector:()=>local};
 setStatus(section,'Invalid address','error');
 assert.equal(local.textContent,'Invalid address');
 assert.equal(ready.textContent,'Invalid address');
 assert.equal(ready.getAttribute('role'),'alert');
 assert.equal(ready.getAttribute('aria-live'),'assertive');
 assert.equal(ready.getAttribute('data-kgw-no-i18n'),'true');
 assert.equal(ready.dataset.statusTone,'negative');
 setStatus(section,'Ready','info');
 assert.equal(ready.textContent,'Ready');
 assert.equal(ready.getAttribute('role'),'status');
 assert.equal(ready.getAttribute('aria-live'),'polite');
 assert.equal(ready.hasAttribute('data-kgw-no-i18n'),false);
 engine(true);setStatus(section,'Fetch failed','error');engine(false);
 assert.equal(ready.textContent,'Fetch failed');
 assert.equal(ready.getAttribute('role'),'alert');
 engine(false);assert.equal(ready.textContent,'Fetch failed');
 setStatus(section,'Ready','info');assert.equal(ready.textContent,'Ready');
});
"###;

const BOOTSTRAP: &str = r###"
import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtemp, mkdir, readFile, writeFile, rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join,dirname} from 'node:path';
import {pathToFileURL} from 'node:url';

const html=await readFile('./frontend/index.html','utf8');
const main=await readFile('./frontend/main.js','utf8');
const modules=[
 ['header','src/core/header-live-metrics.js'],
 ['bridge','src/tabs/kaspa-bridge/bridge-controller.js'],
 ['startup-simple','src/tabs/settings/startup-simple-rc21.js'],
 ['memory','src/tabs/settings/memory-pressure-v37.js'],
 ['node-log','src/tabs/kaspa-node/local-raw-node-log-v43.js'],
 ['miner-log','src/tabs/kaspa-bridge/local-miner-raw-v47.js'],
];
const core=['wasm-init','shell','aux','display','i18n'];
async function fixture({failCore=false,failModule=null}={}){
 const dir=await mkdtemp(join(tmpdir(),'kgw-bootstrap-'));
 const put=async(path,content)=>{const dest=join(dir,path);await mkdir(dirname(dest),{recursive:true});await writeFile(dest,content);};
 try{
  await put('package.json','{"type":"module"}');
  await put('main.js',main);
  await put('src/tabs/tab-registry.js','export const KGW_TABS=[];');
  await put('generated/kgw_frontend_wasm/kgw_frontend_wasm.js',[
   'export default async function init(){globalThis.events.push("wasm-init");'+(failCore?'throw Error("core failed");':'')+'}',
   ...[['shellRuntimeInstall','shell'],['shellAuxInstall','aux'],['shellDisplayInstall','display'],['shellI18nInstall','i18n']].map(([fn,label])=>'export function '+fn+'(){globalThis.events.push('+JSON.stringify(label)+');}'),
   'export function shellRuntimeActivateTab(){} export function shellRuntimeApplyTheme(){} export function shellRuntimeOpenTab(){}'
  ].join('\n'));
  for(const [name,path] of modules){
   const dependency=name==='bridge'?'import "./local-miner-raw-v47.js";\n':'';
   await put(path,dependency+'globalThis.events.push('+JSON.stringify(name)+');'+(name===failModule?'throw Error("fixture module failed");':''));
  }
  return {dir,url:pathToFileURL(join(dir,'main.js')).href};
 }catch(error){await rm(dir,{recursive:true,force:true});throw error;}
}
test('HTML has exactly one canonical external bootstrap script',()=>{
 const scripts=html.match(/<script\b[^>]*>[\s\S]*?<\/script>/gi)??[];
 assert.deepEqual(scripts,['<script type="module" src="./main.js"></script>']);
});
test('core completes first and all optional modules are loaded once',async()=>{
 const f=await fixture();globalThis.events=[];globalThis.window=globalThis;
 try{
  const m=await import(f.url);const results=await m.bootstrapReady;
  assert.deepEqual(globalThis.events.slice(0,core.length),core);
  assert.deepEqual(globalThis.events.slice(core.length).sort(),modules.map(x=>x[0]).sort());
  assert.equal(results.length,modules.length);assert.ok(results.every(x=>x.status==='fulfilled'));
  await import(f.url);assert.equal(globalThis.events.length,core.length+modules.length);
 }finally{await rm(f.dir,{recursive:true,force:true});}
});
test('one legacy module failure is reported without blocking other modules',async()=>{
 const f=await fixture({failModule:'bridge'});globalThis.events=[];globalThis.window=globalThis;
 const original=console.error,errors=[];console.error=(...args)=>errors.push(args);
 try{
  const m=await import(f.url);const results=await m.bootstrapReady;
  assert.equal(results.filter(x=>x.status==='rejected').length,1);
  assert.equal(results.filter(x=>x.status==='fulfilled').length,modules.length-1);
  assert.ok(errors.some(x=>String(x[0]).includes('bridge-controller')));
  assert.equal(globalThis.events.filter(x=>x==='miner-log').length,1);
  assert.ok(globalThis.events.includes('memory'));assert.ok(globalThis.events.includes('node-log'));
 }finally{console.error=original;await rm(f.dir,{recursive:true,force:true});}
});
test('core initialization failure starts no legacy runtime adapters',async()=>{
 const f=await fixture({failCore:true});globalThis.events=[];globalThis.window=globalThis;
 try{await assert.rejects(import(f.url),/core failed/);assert.deepEqual(globalThis.events,['wasm-init']);}
 finally{await rm(f.dir,{recursive:true,force:true});}
});
"###;

const MEMORY_EVIDENCE: &str = r###"
import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
const {default:init,memoryPressureValidateSnapshot:valid,memoryPressureValidateOwners:owners,memoryPressureInstall:install}=await import('./frontend/generated/kgw_frontend_wasm/kgw_frontend_wasm.js');
await init({module_or_path:await readFile('./frontend/generated/kgw_frontend_wasm/kgw_frontend_wasm_bg.wasm')});
const G=1024**3;let now=Date.now();
const realDate=globalThis.Date;
globalThis.Date=class extends realDate{static now(){return now;}};
const row={pid:123,role:'desktop',network:'',status:'available',working_set_bytes:100,private_bytes:150,peak_working_set_bytes:200};
const owned={version:1,scope:'desktop_and_registry_owned_workers',registry:'available',rows:[row]};
const sample=()=>({version:1,source:'windows_get_performance_info',physical_total_bytes:32*G,physical_available_bytes:12*G,commit_charge_bytes:20*G,commit_limit_bytes:60*G,commit_headroom_bytes:40*G,commit_used_permille:333,sampled_ms:now,pressure:'normal',heavy_start_allowed:true,light_start_allowed:true,owned_memory:owned});
test('valid memory sample, exact integer arithmetic and bounded freshness',()=>{
 const s=sample();assert.equal(valid(s,now),true);assert.equal(valid(s,now+8000),true);
 assert.equal(valid(s,now+8001),false);assert.equal(valid(s,now-1),false);
 for(const patch of [{sampled_ms:0},{commit_used_permille:334},{commit_headroom_bytes:1},{physical_available_bytes:33*G},{commit_limit_bytes:0},{commit_charge_bytes:'20'},{commit_charge_bytes:2**53},{physical_total_bytes:NaN},{version:'1'},{source:'cache'}])assert.equal(valid({...s,...patch},now),false,JSON.stringify(patch));
});
test('native admission claims must agree and excess commit cannot underflow',()=>{
 const s=sample();assert.equal(valid({...s,pressure:'warning'},now),false);
 assert.equal(valid({...s,pressure:'warning',heavy_start_allowed:false},now),true);
 assert.equal(valid({...s,pressure:'critical',heavy_start_allowed:false,light_start_allowed:false},now),true);
 assert.equal(valid({...s,commit_charge_bytes:61*G,commit_headroom_bytes:0,commit_used_permille:1016,pressure:'critical',heavy_start_allowed:false,light_start_allowed:false},now),true);
 assert.equal(valid({...s,heavy_start_allowed:1},now),false);
});
test('owner evidence requires unique bounded identities and exact counters',()=>{
 assert.equal(owners(owned),true);
 const worker={...row,pid:124,role:'node',network:'testnet14'};
 assert.equal(owners({...owned,rows:[row,worker]}),true);
 for(const rows of [[worker],[row,{...worker,pid:123}],[row,{...row,pid:124}],[row,{...worker,network:'unknown'}],[{...row,pid:2**32}],[{...row,working_set_bytes:201}],[{...row,status:'unavailable',reason:'unknown'}]])assert.equal(owners({...owned,rows}),false);
 assert.equal(owners({...owned,registry:'busy',rows:[row,worker]}),false);
 assert.equal(owners({...owned,rows:[{...row,status:'unavailable',reason:'not_running'}]}),true);
});
test('Rust owns one visible polling interval and rejects late hidden or timed-out IPC',async()=>{
 let seq=0,visible=true;
 const intervals=new Map(),timeouts=new Map(),handlers=new Map(),pending=[],rendered=[];
 const old={si:globalThis.setInterval,ci:globalThis.clearInterval,st:globalThis.setTimeout,ct:globalThis.clearTimeout};
 globalThis.window=globalThis;globalThis.document={visibilityState:'visible',addEventListener:(k,f)=>handlers.set(k,f),removeEventListener:k=>handlers.delete(k)};
 globalThis.addEventListener=(k,f)=>handlers.set(k,f);
 globalThis.setInterval=(f,ms)=>{const id=++seq;intervals.set(id,{f,ms});return id;};
 globalThis.clearInterval=id=>intervals.delete(id);
 globalThis.setTimeout=(f,ms)=>{const id=++seq;timeouts.set(id,{f,ms});return id;};
 globalThis.clearTimeout=id=>timeouts.delete(id);
 globalThis.__TAURI__={core:{invoke(cmd){assert.equal(cmd,'kgw_memory_pressure_v1');return new Promise((resolve,reject)=>pending.push({resolve,reject}));}}};
 const flush=()=>new Promise(resolve=>setImmediate(resolve));
 const fire=()=>[...intervals.values()][0].f();
 const show=state=>{document.visibilityState=state;handlers.get('visibilitychange')();};
 try{
  install(()=>{},()=>visible,r=>rendered.push(r));install(()=>{},()=>visible,()=>assert.fail('duplicate owner'));
  await flush();assert.equal(intervals.size,1);assert.equal([...intervals.values()][0].ms,5000);assert.equal(pending.length,1);
  fire();await flush();assert.equal(pending.length,1);
  show('hidden');assert.equal(intervals.size,0);
  const n=rendered.length;pending[0].resolve(sample());await flush();assert.equal(rendered.length,n);
  show('visible');await flush();assert.equal(intervals.size,1);assert.equal(pending.length,2);
  pending[1].resolve(sample());await flush();assert.equal(rendered.at(-1).commit_used_permille,333);
  visible=false;fire();await flush();assert.equal(pending.length,2);
  visible=true;fire();await flush();assert.equal(pending.length,3);
  const timer=[...timeouts.values()][0];assert.equal(timer.ms,8000);timer.f();assert.equal(rendered.at(-1),null);
  pending[2].resolve(sample());await flush();assert.equal(rendered.at(-1),null);
  fire();await flush();assert.equal(pending.length,4);
  pending[3].resolve(sample());await flush();assert.equal(rendered.at(-1).pressure,'normal');
  now+=8001;handlers.get('kgw:language-applied')();assert.equal(rendered.at(-1),null);
 }finally{
  show('hidden');globalThis.setInterval=old.si;globalThis.clearInterval=old.ci;globalThis.setTimeout=old.st;globalThis.clearTimeout=old.ct;
 }
});
"###;

const RAW_LOG_EVIDENCE: &str = r###"
import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
const {default:init,localRawLogValidateNode:node,localRawLogValidatePair:pair,localRawLogValidateScoped:scoped,localRawLogInstall:install,localRawLogRead:read,localRawLogInvalidate:invalidate,localRawLogFresh:fresh}=await import('./frontend/generated/kgw_frontend_wasm/kgw_frontend_wasm.js');
await init({module_or_path:await readFile('./frontend/generated/kgw_frontend_wasm/kgw_frontend_wasm_bg.wasm')});
const raw=(text='original text \r\n')=>({version:1,network:'mainnet',stream:'stdout',configured:true,available:true,pid:123,text});
const miners=(text='original miner log')=>({version:1,network:'testnet10',configured:true,workerPid:55,epoch:'18446744073709551615',readerState:'open',invalid:0,cpu:{text,discarded:0},gpu:{text:'',discarded:0}});
const scope=()=>({network:'testnet10',workerPid:55,bridgeEpoch:'42',sessionOpen:true,devices:null,cpu:{generation:'1',active:true,text:'CPU',discarded:0},gpu:{generation:'0',active:false,text:'',discarded:0}});
test('node evidence is bound to exact local network, stream, PID and UTF-8 byte limit',()=>{
 assert.equal(node(raw(),'mainnet','stdout'),true);
 assert.equal(node(raw('x'.repeat(131073)),'mainnet','stdout'),false);
 assert.equal(node(raw('é'.repeat(65536)),'mainnet','stdout'),true);
 assert.equal(node(raw('é'.repeat(65537)),'mainnet','stdout'),false);
 for(const patch of [{pid:0},{pid:2**32},{pid:'123'},{version:'1'},{stream:'stderr'},{network:'testnet10'},{text:123},{available:'true'}])assert.equal(node({...raw(),...patch},'mainnet','stdout'),false);
 assert.equal(node(raw(),'testnet14','stdout'),false);
 assert.equal(node(raw(),'mainnet','../stdout'),false);
 assert.equal(node({...raw(),available:false,text:null,reason:'source unavailable'},'mainnet','stdout'),true);
 assert.equal(node({...raw(),configured:false,available:false,text:null},'mainnet','stdout'),true);
 assert.equal(node({...raw(),configured:false},'mainnet','stdout'),false);
});
test('managed pair rejects invalid session identity and malformed engine counters',()=>{
 assert.equal(pair(miners(),'testnet10'),true);
 for(const epoch of ['0','01','18446744073709551616','9'.repeat(200),'1e3',1])assert.equal(pair({...miners(),epoch},'testnet10'),false);
 for(const patch of [{workerPid:2**32},{workerPid:0},{readerState:'active'},{invalid:-1},{invalid:2**53},{cpu:{text:'é'.repeat(65537),discarded:0}},{gpu:{text:'x',discarded:1.2}}])assert.equal(pair({...miners(),...patch},'testnet10'),false);
 assert.equal(pair({version:1,network:'testnet10',configured:false,workerPid:null,readerState:null,cpu:null,gpu:null},'testnet10'),true);
 assert.equal(pair(miners(),'mainnet'),false);
});
test('scoped view rejects cross-owner device evidence and invalid generation',()=>{
 const v=scope();assert.equal(scoped(v),true);
 for(const patch of [{workerPid:2**32},{bridgeEpoch:'18446744073709551616'},{gpu:{...v.gpu,text:'injected'}},{gpu:{...v.gpu,active:true}},{cpu:{...v.cpu,generation:'01'}},{devices:{frame:{network:'testnet10',workerPid:99,bridgeEpoch:'42',devices:[]}}},{devices:{frame:{network:'testnet10',workerPid:55,bridgeEpoch:'42',devices:Array(18).fill({})}}}])assert.equal(scoped({...v,...patch}),false);
 assert.equal(scoped({...v,devices:{frame:{network:'testnet10',workerPid:55,bridgeEpoch:'42',devices:[]}}}),true);
});
test('one Rust-owned interval per source; hidden state invalidates both and resumes once',()=>{
 const intervals=new Map(),listeners=[];let id=0,ticks=[0,0];
 globalThis.window=globalThis;
 globalThis.document={visibilityState:'visible',addEventListener(k,f){assert.equal(k,'visibilitychange');listeners.push(f);}};
 globalThis.setInterval=(f,ms)=>{intervals.set(++id,{f,ms});return id;};
 globalThis.clearInterval=id=>intervals.delete(id);
 install('node',()=>ticks[0]++);install('node',()=>assert.fail('duplicate owner'));
 install('miner',()=>ticks[1]++);
 assert.equal(intervals.size,2);assert.deepEqual(ticks,[1,1]);
 assert.deepEqual([...intervals.values()].map(x=>x.ms).sort(),[1800,2000]);
 document.visibilityState='hidden';for(const f of listeners)f();assert.equal(intervals.size,0);
 document.visibilityState='visible';for(const f of listeners)f();for(const f of listeners)f();
 assert.equal(intervals.size,2);assert.deepEqual(ticks,[2,2]);
 globalThis.qaRawVisibility=state=>{document.visibilityState=state;for(const f of listeners)f();};
});
test('fixed read commands, one flight across panel generations and timeout',async()=>{
 const pending=[],timers=new Map(),accepted=[],failed=[];let id=0,selected=true;
 globalThis.setTimeout=(f,ms)=>{timers.set(++id,{f,ms});return id;};
 globalThis.clearTimeout=id=>timers.delete(id);
 globalThis.__TAURI__={core:{invoke(cmd,args){return new Promise((resolve,reject)=>pending.push({cmd,args,resolve,reject}));}}};
 const flush=()=>new Promise(resolve=>setImmediate(resolve));
 const request=(kind,net,stream)=>read(kind,net,stream,()=>selected,r=>accepted.push(r),()=>failed.push(kind));
 assert.equal(request('node','testnet14','stdout'),false);assert.equal(request('miner','mainnet',''),false);
 assert.equal(request('node','mainnet','stdout'),true);assert.equal(request('node','mainnet','stderr'),false);
 assert.equal(request('miner','testnet10',''),true);await flush();
 assert.deepEqual(pending.map(x=>[x.cmd,x.args]),[['kgw_local_node_raw_log_v1',{network:'mainnet',stream:'stdout'}],['kgw_local_miner_raw_pair_v1',{network:'testnet10'}]]);
 const nodeTimer=[...timers.values()].find(x=>x.ms===8000);nodeTimer.f();assert.deepEqual(failed,['node']);
 assert.equal(request('node','mainnet','stdout'),false);
 pending[0].resolve(raw('expired'));await flush();assert.equal(accepted.length,0);
 invalidate('miner');assert.equal(request('miner','testnet10',''),false);
 pending[1].resolve(miners());await flush();assert.equal(accepted.length,0);
 assert.equal(request('miner','testnet10',''),true);await flush();
 qaRawVisibility('hidden');qaRawVisibility('visible');
 pending[2].resolve(miners());await flush();assert.equal(accepted.length,0);
 assert.equal(request('node','mainnet','stdout'),true);await flush();
 selected=false;pending[3].reject(Error('late failure'));await flush();assert.deepEqual(failed,['node']);
 selected=true;assert.equal(request('node','mainnet','stdout'),true);await flush();
 pending[4].resolve(raw('fresh'));await flush();assert.equal(accepted.at(-1).text,'fresh');
 assert.equal(request('miner','testnet10',''),true);await flush();
 pending[5].resolve({...miners(),epoch:'18446744073709551616'});await flush();assert.deepEqual(failed,['node','miner']);
 qaRawVisibility('hidden');assert.equal(request('node','mainnet','stdout'),false);
});
test('all raw log sources reject a late settlement even before its throttled timer fires',async()=>{
 const pending=[],timers=new Map(),accepted=[],failed=[];let id=0,clock=100;
 globalThis.performance={now:()=>clock};
 globalThis.setTimeout=(f,ms)=>{timers.set(++id,{f,ms});return id;};
 globalThis.clearTimeout=id=>timers.delete(id);
 globalThis.__TAURI__={core:{invoke(cmd,args){return new Promise(resolve=>pending.push({cmd,args,resolve}));}}};
 const flush=()=>new Promise(resolve=>setImmediate(resolve));
 qaRawVisibility('visible');
 assert.equal(fresh(0,0),true);assert.equal(fresh(100,8099),true);
 for(const [a,b] of [[100,8100],[100,99],[NaN,100],[-1,0],[100,Infinity]])assert.equal(fresh(a,b),false);
 const cases=[['node','mainnet','stdout',8000,raw()],['miner','testnet10','',7000,miners()],['scoped','testnet10','',2500,scope()]];
 for(const [kind,net,stream,limit,value] of cases){
  const req=()=>read(kind,net,stream,()=>true,r=>accepted.push(r),()=>failed.push(kind));
  assert.equal(req(),true);assert.equal(req(),false);await flush();
  assert.equal([...timers.values()][0].ms,limit);
  clock+=limit;pending.at(-1).resolve(value);await flush();
  assert.equal(accepted.length,0);assert.equal(failed.at(-1),kind);assert.equal(timers.size,0);
  assert.equal(req(),true);await flush();clock+=1;pending.at(-1).resolve(value);await flush();
  assert.equal(accepted.pop(),value);assert.equal(timers.size,0);
  clock+=1;
 }
 const n=pending.length;
 clock=NaN;
 assert.equal(read('node','mainnet','stdout',()=>true,()=>assert.fail('invalid clock accepted'),()=>failed.push('clock')),true);
 await flush();assert.equal(pending.length,n);assert.equal(failed.at(-1),'clock');
 assert.equal(timers.size,0);
 qaRawVisibility('hidden');
});
"###;

const SCOPED_STARTUP_EVIDENCE: &str = r###"
import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
const {default:init,localRawLogInstall:install,localRawLogRead:read,localRawLogInvalidate:invalidate,startupSnapshotValid:valid,BridgeStatusGate,ScopedFrameWatermark,scopedOwnerStatusValid:ownerValid,scopedOwnerProfilesValid:profilesValid}=await import('./frontend/generated/kgw_frontend_wasm/kgw_frontend_wasm.js');
await init({module_or_path:await readFile('./frontend/generated/kgw_frontend_wasm/kgw_frontend_wasm_bg.wasm')});
const snapshot=()=>({production_activation_available:false,choices:['gui','node:mainnet','node:testnet10','node:testnet13','bridge:mainnet','bridge:testnet10','bridge:testnet13'].map(key=>key.endsWith('13')?{key,enabled:false,available:false,reason:'unavailable',held_reason:'held'}:{key,enabled:false,available:true,reason:'disabled',held_reason:null})});
const view=()=>({network:'testnet10',workerPid:55,bridgeEpoch:'42',sessionOpen:true,devices:null,cpu:{generation:'1',active:true,text:'CPU',discarded:0},gpu:{generation:'0',active:false,text:'',discarded:0}});
test('startup snapshot rejects duplicate choices, unknown networks and production activation',()=>{
 assert.equal(valid(snapshot()),true);
 for(const patch of [{production_activation_available:true},{production_activation_available:0},{choices:[]},{choices:[...snapshot().choices.slice(0,6),snapshot().choices[0]]},{choices:[...snapshot().choices.slice(0,6),{key:'node:testnet14',enabled:false,available:false,reason:'unavailable'}]}]){
  assert.equal(valid({...snapshot(),...patch}),false);
 }
});
test('startup evidence fails closed on contradictory state but preserves revocable consent',()=>{
 const update=patch=>{const s=snapshot();Object.assign(s.choices[0],patch);return s;};
 assert.equal(valid(update({enabled:true,reason:'disabled'})),false);
 assert.equal(valid(update({available:false,reason:'disabled'})),false);
 assert.equal(valid(update({enabled:true,available:true,reason:'unavailable',held_reason:'held'})),true);
 assert.equal(valid(update({available:true,reason:'unavailable'})),false);
 assert.equal(valid(update({held_reason:123})),false);
 const s=snapshot();Object.assign(s.choices[3],{enabled:true,available:true,reason:'enabled'});
 assert.equal(valid(s),false);
});
test('scoped monitor uses a single native flight with 2500ms deadline',async()=>{
 const intervals=new Map(),timers=new Map(),listeners=[],calls=[],accepted=[],failed=[];let id=0,ticks=0;
 globalThis.window=globalThis;
 globalThis.document={visibilityState:'visible',addEventListener(k,f){assert.equal(k,'visibilitychange');listeners.push(f);}};
 globalThis.setInterval=(f,ms)=>{intervals.set(++id,{f,ms});return id;};
 globalThis.clearInterval=id=>intervals.delete(id);
 globalThis.setTimeout=(f,ms)=>{timers.set(++id,{f,ms});return id;};
 globalThis.clearTimeout=id=>timers.delete(id);
 globalThis.__TAURI__={core:{invoke(cmd,args){return new Promise((resolve,reject)=>calls.push({cmd,args,resolve,reject}));}}};
 const flush=()=>new Promise(r=>setImmediate(r));
 const visibility=state=>{document.visibilityState=state;for(const f of listeners)f();};
 let selected=true;
 const request=()=>read('scoped','testnet10','',()=>selected,r=>accepted.push(r),()=>failed.push(true));
 install('scoped',()=>ticks++);install('scoped',()=>assert.fail('duplicate timer'));
 assert.deepEqual([...intervals.values()].map(x=>x.ms),[1500]);assert.equal(ticks,1);
 assert.equal(read('scoped','mainnet','',()=>true,()=>{},()=>{}),false);
 assert.equal(request(),true);assert.equal(request(),false);await flush();
 assert.deepEqual([calls[0].cmd,calls[0].args],['kgw_scoped_desktop_miner_view_v1',{}]);
 const deadline=[...timers.values()][0];assert.equal(deadline.ms,2500);deadline.f();
 assert.equal(failed.length,1);assert.equal(request(),false);
 calls[0].resolve(view());await flush();assert.equal(accepted.length,0);
 assert.equal(request(),true);await flush();invalidate('scoped');assert.equal(request(),false);
 calls[1].resolve(view());await flush();assert.equal(accepted.length,0);
 assert.equal(request(),true);await flush();visibility('hidden');assert.equal(intervals.size,0);visibility('visible');assert.equal(ticks,2);
 calls[2].resolve(view());await flush();assert.equal(accepted.length,0);
 assert.equal(request(),true);await flush();selected=false;calls[3].reject(Error('stale'));await flush();assert.equal(failed.length,1);
 selected=true;assert.equal(request(),true);await flush();calls[4].resolve(view());await flush();assert.equal(accepted.length,1);
 assert.equal(accepted[0].workerPid,55);visibility('hidden');assert.equal(request(),false);
});

test('actual startup controls serialize reads and writes, reject late IPC, and never retry a write',async()=>{
 const calls=[],timers=new Map(),handlers=new Map();let clock=100,id=0;
 globalThis.window=globalThis;
 globalThis.performance={now:()=>clock};
 globalThis.addEventListener=()=>{};
 globalThis.setTimeout=(f,ms)=>{timers.set(++id,{f,ms});return id;};
 globalThis.clearTimeout=id=>timers.delete(id);
 globalThis.MutationObserver=class{observe(){}};
 const note={textContent:''},status={textContent:''},row={querySelector:()=>note,title:''};
 const choice={dataset:{rc21StartupChoice:'gui'},disabled:true,checked:false,indeterminate:false,
   matches:s=>s==='[data-rc21-startup-choice]',closest:s=>s==='[data-rc21-simple-row]'?row:null};
 const refresh={disabled:true,textContent:'',closest:s=>s==='#kgwStartupRefreshStatus'?refresh:null,matches:()=>false};
 globalThis.document={documentElement:{lang:'en'},visibilityState:'visible',
  getElementById:k=>k==='kgwStartupRefreshStatus'?refresh:null,querySelector:()=>null,
  querySelectorAll:s=>s==='[data-rc21-startup-choice]'?[choice]:s==='#kgwSimpleStartupStatus'?[status]:[],
  addEventListener(k,f){handlers.set(k,f);}
 };
 globalThis.__TAURI__={core:{invoke(cmd,args){return new Promise((resolve,reject)=>calls.push({cmd,args,resolve,reject}));}}};
 const flush=()=>new Promise(r=>setImmediate(r));
 const fire=(k,target)=>handlers.get(k)({target,preventDefault(){},stopImmediatePropagation(){}});
 const enabled=()=>{const s=snapshot();Object.assign(s.choices[0],{enabled:true,reason:'enabled'});return s;};
 await import('./frontend/src/tabs/settings/startup-simple-rc21.js');
 await flush();
 assert.equal(calls.length,1);assert.equal(choice.disabled,true);assert.equal(choice.indeterminate,true);
 fire('click',refresh);assert.equal(calls.length,1);
 calls[0].resolve(snapshot());await flush();
 assert.equal(choice.disabled,false);assert.equal(choice.indeterminate,false);assert.equal(choice.checked,false);
 fire('click',refresh);await flush();assert.equal(calls.length,2);assert.equal(choice.disabled,true);
 fire('click',choice);fire('click',refresh);await flush();assert.equal(calls.length,2);
 const stale=[...timers.values()][0];assert.equal(stale.ms,8000);
 clock+=8000;stale.f();await flush();
 assert.equal(choice.indeterminate,true);assert.equal(refresh.disabled,true);
 fire('click',refresh);await flush();assert.equal(calls.length,2);
 calls[1].resolve(enabled());await flush();
 assert.equal(choice.indeterminate,true);assert.equal(refresh.disabled,false);assert.match(status.textContent,/timed out/i);
 fire('click',refresh);await flush();assert.equal(calls.length,3);
 stale.f();await flush();assert.equal(refresh.disabled,true);
 calls[2].resolve(snapshot());await flush();assert.equal(choice.disabled,false);assert.equal(choice.checked,false);
 fire('click',choice);fire('input',choice);fire('change',choice);await flush();
 assert.equal(calls.length,4);assert.deepEqual([calls[3].cmd,calls[3].args],['kgw_startup_actual_set_v1',{key:'gui',expected:false,enable:true}]);
 assert.equal([...timers.values()][0].ms,30000);
 // Browser timer was delayed: the Rust monotonic deadline still rejects the response.
 clock+=30000;calls[3].resolve(enabled());await flush();
 assert.equal(calls.length,4);assert.equal(choice.indeterminate,true);assert.equal(refresh.disabled,false);
 fire('click',refresh);await flush();calls[4].resolve(enabled());await flush();
 assert.equal(choice.checked,true);assert.equal(choice.disabled,false);
 fire('click',choice);await flush();
 assert.deepEqual(calls[5].args,{key:'gui',expected:true,enable:false});
 calls[5].reject(Error('native refused'));await flush();
 assert.equal(calls.length,7);assert.equal(calls[6].cmd,'kgw_startup_actual_status_v1');assert.equal(choice.disabled,true);
 calls[6].resolve(enabled());await flush();
 assert.equal(choice.checked,true);assert.equal(choice.disabled,false);assert.equal(timers.size,0);
 assert.equal(calls.filter(x=>x.cmd==='kgw_startup_actual_set_v1').length,2);
});
test('scoped owner evidence fails closed on malformed no-owner replies and invalid profile sets',()=>{
 const profile={id:'approved-1',network:'testnet10',endpoint:'https://127.0.0.1:26210'};
 const stopped={selected_profile:null,remote:null,bridge_state:'stopped',controlled_miner_attached:false};
 assert.equal(ownerValid(stopped),true);
 for(const s of [null,{}, {...stopped,selected_profile:undefined},{...stopped,remote:{}},{...stopped,bridge_state:'running'},{...stopped,controlled_miner_attached:1},{...stopped,controlled_miner_attached:true}]){
  assert.equal(ownerValid(s),false);
 }
 assert.equal(ownerValid({...stopped,selected_profile:profile}),true);
 assert.equal(ownerValid({...stopped,selected_profile:{...profile,id:'../bad'}}),false);
 assert.equal(profilesValid([]),true);
 assert.equal(profilesValid([profile]),true);
 for(const p of [null,{},[profile,profile],[{...profile,network:'mainnet'}],[{...profile,endpoint:'grpc://127.0.0.1:26210'}],Array.from({length:17},(_,i)=>({...profile,id:'p'+i}))]){
  assert.equal(profilesValid(p),false);
 }
});
test('bridge read gate denies delayed callbacks and keeps the real native slot until settlement',()=>{
 const g=new BridgeStatusGate();
 const a=g.begin(100);
 assert.ok(a);
 assert.equal(g.accepts(a,6099),true);
 assert.equal(g.accepts(a,6100),false);
 assert.equal(g.begin(6101),0);
 assert.equal(g.expire(a),true);
 assert.equal(g.active(),true);
 assert.equal(g.finish(a,6200),false);
 const b=g.begin(6201);
 assert.notEqual(a,b);
 assert.equal(g.finish(a,6202),false);
 assert.equal(g.expire(a),false);
 assert.equal(g.accepts(b,6203),true);
 assert.equal(g.finish(b,6203),true);
 g.free();
});
test('scoped frame watermark preserves exact sequence across unavailable evidence and new epochs',()=>{
 const g=new ScopedFrameWatermark();
 const endpoint='https://127.0.0.1:26210';
 const status=(epoch='42',pid=55)=>({selected_profile:{id:'approved',network:'testnet10',endpoint},
  remote:{network:'testnet10',endpoint,state:'attached',attached:true,network_verified:true,persistent_connection:true,local_core_started:false,mining_enabled:false},
  controlled_miner_attached:true,controlled_miner_pid:pid,controlled_miner_epoch:epoch,bridge_state:'running'});
 const frame=(sequence,epoch='42',pid=55,current=true)=>({...view(),workerPid:pid,bridgeEpoch:epoch,devices:{frame:{
  version:2,network:'testnet10',workerPid:pid,bridgeEpoch:epoch,sequence,sessionOpen:true,measurementsCurrent:current,
  devices:[{backend:'cpu',deviceId:'cpu',requested:false,lastState:'stopped'}]}}});
 assert.equal(g.accept(status(),frame('9007199254740993'),0),true);
 assert.equal(g.accept(status(),frame('9007199254740993'),0),false);
 assert.equal(g.accept(status(),frame('9007199254740992'),0),false);
 assert.equal(g.accept(status(),{...frame('9007199254740994'),devices:null},0),false);
 assert.equal(g.accept(status(),frame('9007199254740994'),2501),false);
 assert.equal(g.accept(status(),frame('9007199254740994'),0),true);
 assert.equal(g.accept(status(),frame('9007199254740995','42',55,false),0),true);
 assert.equal(g.accept(status(),frame('9007199254740994'),0),false);
 assert.equal(g.accept(status(),frame('18446744073709551616'),0),false);
 assert.equal(g.accept(status(),frame('18446744073709551615'),0),true);
 assert.equal(g.accept(status('43'),frame('1','43'),0),true);
 assert.equal(g.accept(status(),frame('18446744073709551615'),0),false);
 assert.equal(g.accept(status('44',56),frame('1','44',56),0),false);
 assert.equal(g.accept(status('43'),frame('2','43'),0),true);
 g.free();
});
"###;

const E2E: &str = r###"
import { test } from "node:test";
import assert from "node:assert/strict";
import { stopOwnedOfficialNodeOnce } from "./helpers/tauri-app.mjs";

const before = "parallel-owned-self-worker status;role=node;network=testnet10;pid=5252;running=true;rpc_ready=true";
const success = "parallel-owned-self-worker stopped;role=node;network=testnet10;pid=5252;running=false;graceful=true;forced=false;stop_outcome=STOPPED;exit_status=exit code: 0;evidence=official runtime shutdown joined;core_shutdown=true;core_join=true";

function withFakeBrowser(status = before, stop = success) {
  const calls = [];
  globalThis.browser = {
    async setTimeout(_options) {},
    async executeAsync(_callback, command, args) {
      calls.push({ command, args });
      if (command === "kgw_runtime_owner_status_v1") return { ok: true, value: status };
      if (command === "kgw_kgw_disable_network_v1") return { ok: true, value: stop };
      throw new Error("FAIL_CLOSED_UNEXPECTED_NATIVE_COMMAND:" + command);
    }
  };
  return calls;
}
function stops(calls) { return calls.filter(x=>x.command==="kgw_kgw_disable_network_v1"); }
function checks(calls) { return calls.filter(x=>x.command==="kgw_runtime_owner_status_v1"); }
const options={expectedPid:5252,timeoutMs:360000};

test("exact native owned Stop: one status preflight, one graceful Stop, matching PID",async()=>{
  const calls=withFakeBrowser();
  assert.equal(await stopOwnedOfficialNodeOnce("testnet10",options),success);
  assert.equal(checks(calls).length,1);
  assert.equal(stops(calls).length,1);
  assert.deepEqual(stops(calls)[0].args,{network:"testnet10",runtimeRole:"node"});
});
test("wrong PID refuses before any Stop",async()=>{
  const calls=withFakeBrowser(before.replace("pid=5252","pid=5253"));
  await assert.rejects(stopOwnedOfficialNodeOnce("testnet10",options),/owner PID changed/);
  assert.equal(stops(calls).length,0);
});
test("wrong network in status refuses before Stop",async()=>{
  const calls=withFakeBrowser(before.replace("network=testnet10","network=mainnet"));
  await assert.rejects(stopOwnedOfficialNodeOnce("testnet10",options),/different network/);
  assert.equal(stops(calls).length,0);
});
test("stopped worker refuses before Stop",async()=>{
  const calls=withFakeBrowser(before.replace("running=true","running=false"));
  await assert.rejects(stopOwnedOfficialNodeOnce("testnet10",options),/not running/);
  assert.equal(stops(calls).length,0);
});
test("a forced STOP never passes the attestation even if status is terminal",async()=>{
  const calls=withFakeBrowser(before,success.replace("forced=false","forced=true"));
  await assert.rejects(stopOwnedOfficialNodeOnce("testnet10",options),/forced Stop is not allowed/);
  assert.equal(stops(calls).length,1);
});
test("missing official core join cannot be accepted",async()=>{
  const calls=withFakeBrowser(before,success.replace("core_join=true","core_join=false"));
  await assert.rejects(stopOwnedOfficialNodeOnce("testnet10",options),/core_join=true/);
  assert.equal(stops(calls).length,1);
});
test("terminal pid mismatch cannot be accepted",async()=>{
  const calls=withFakeBrowser(before,success.replace("pid=5252","pid=9999"));
  await assert.rejects(stopOwnedOfficialNodeOnce("testnet10",options),/terminal proof PID mismatch/);
  assert.equal(stops(calls).length,1);
});
test("test-only timeouts must be explicit valid bounds",async()=>{
  const calls=withFakeBrowser();
  await assert.rejects(stopOwnedOfficialNodeOnce("testnet10",{expectedPid:5252,timeoutMs:10}),/bounded test command timeout/);
  await assert.rejects(stopOwnedOfficialNodeOnce("testnet10",{expectedPid:5252,timeoutMs:999999}),/bounded test command timeout/);
  assert.equal(calls.length,0);
});
test("bad official-network name cannot trigger a Stop",async()=>{
  const calls=withFakeBrowser();
  await assert.rejects(stopOwnedOfficialNodeOnce("fakechain",options),/invalid official node network/);
  assert.equal(calls.length,0);
});
"###;

pub(crate) fn run(root: &Path, suite: &str) -> Result<String, String> {
    let (directory, source) = match suite {
        "frontend" => ("apps/kaspa-gateway-desktop", FRONTEND),
        "explorer-date" => ("apps/kaspa-gateway-desktop", EXPLORER_DATE),
        "database-alert" => ("apps/kaspa-gateway-desktop", DATABASE_ALERT),
        "chain-links" => ("apps/kaspa-gateway-desktop", CHAIN_LINKS),
        "header-evidence" => ("apps/kaspa-gateway-desktop", HEADER_EVIDENCE),
        "fetch-lock" => ("apps/kaspa-gateway-desktop", FETCH_LOCK),
        "bootstrap" => ("apps/kaspa-gateway-desktop", BOOTSTRAP),
        "memory-evidence" => ("apps/kaspa-gateway-desktop", MEMORY_EVIDENCE),
        "raw-log-evidence" => ("apps/kaspa-gateway-desktop", RAW_LOG_EVIDENCE),
        "scoped-startup-evidence" => ("apps/kaspa-gateway-desktop", SCOPED_STARTUP_EVIDENCE),
        "e2e" => ("e2e", E2E),
        _ => return Err(format!("unknown hermetic regression suite: {suite}")),
    };
    let mut child = Command::new("node")
        .args(["--input-type=module", "-"])
        .current_dir(root.join(directory))
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|error| format!("hermetic {suite}: cannot start Node: {error}"))?;
    let written = child
        .stdin
        .take()
        .ok_or_else(|| format!("hermetic {suite}: stdin unavailable"))?
        .write_all(source.as_bytes());
    let status = child
        .wait()
        .map_err(|error| format!("hermetic {suite}: cannot wait for Node: {error}"))?;
    written.map_err(|error| format!("hermetic {suite}: cannot write fixture: {error}"))?;
    if !status.success() {
        return Err(format!("hermetic {suite}: Node failed: {status}"));
    }
    Ok(format!("KGW hermetic {suite} regressions PASSED"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_suite_is_rejected_without_launching_node() {
        assert!(run(Path::new("."), "live").is_err());
    }
}
