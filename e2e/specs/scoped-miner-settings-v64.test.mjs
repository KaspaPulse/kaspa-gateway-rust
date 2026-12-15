import test from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import initMinerWasm from '../../apps/kaspa-gateway-desktop/frontend/generated/kgw_frontend_wasm/kgw_frontend_wasm.js';
import {
 readSavedTestnetReward,scopedMiningStages,allowedEngineOperation,currentDeviceMetrics,engineOperationBlocker,minerDiagnosticText,
 renderScopedMinerControls,clearScopedMinerControls,observationAgeMs,freshObservationAge
} from '../../apps/kaspa-gateway-desktop/frontend/src/tabs/settings/scoped-miner-controls-v62.js';

await initMinerWasm({module_or_path:await readFile(new URL('../../apps/kaspa-gateway-desktop/frontend/generated/kgw_frontend_wasm/kgw_frontend_wasm_bg.wasm',import.meta.url))});

// Public syntax fixtures only. The native attach command still validates the
// complete address checksum/network before creating an authenticated owner.
const ADDRESS_A='kaspatest:qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqhqrxplya';
const ADDRESS_B=ADDRESS_A.replace('kaspatest:q','kaspatest:p');
const KEY='kgw.bridge.direct.v51.saved:testnet10';
const FIELD='bridge-testnet10-internalCpuMinerAddress';
const GPU='GPU-470e9dbb-3b60-dba7-b2ba-153671dc6f09';
const saved=address=>JSON.stringify({[FIELD]:{type:'value',value:address}});
const storage=value=>({getItem:key=>key===KEY?value:null});
function status(attached=false){
 const endpoint='https://100.64.0.31:36229';
 return {
  selected_profile:{id:'qa_tn10',network:'testnet10',endpoint},
  remote:{network:'testnet10',endpoint,state:'attached',attached:true,network_verified:true,
   persistent_connection:true,local_core_started:false,mining_enabled:false},
  controlled_miner_release_qualified:true,can_start_controlled_miner:!attached,
  controlled_miner_attached:attached,controlled_miner_pid:attached?42:null,
  controlled_miner_epoch:attached?'73':null,bridge_state:attached?'running':'stopped',
  can_control_miner:attached
 };
}
function view(){
 return {
  network:'testnet10',workerPid:42,bridgeEpoch:'73',sessionOpen:true,
  devices:{frame:{version:2,network:'testnet10',workerPid:42,bridgeEpoch:'73',sequence:'1',
   sessionOpen:true,measurementsCurrent:true,devices:[
    {backend:'cpu',deviceId:'cpu',requested:true,lastState:'running',ticket:'1',
     live:{hashes:'18446744073709551615',submitted:'9007199254740994',confirmedBlue:'9007199254740993',hashrateHs:1234,sampleAgeMs:200}},
    {backend:'gpu',deviceId:'gpu:'+GPU,requested:true,lastState:'running',ticket:'1',
     live:{hashes:'9007199254740995',submitted:'3',confirmedBlue:'2',hashrateHs:2000000,sampleAgeMs:300}}
   ]}}
 };
}

test('reward is read only from the canonical saved TN10 field',()=>{
 const calls=[];
 const s={getItem:key=>{calls.push(key);return saved(ADDRESS_A);},
  setItem:()=>assert.fail('reward lookup must not write settings')};
 assert.deepEqual(readSavedTestnetReward(s),{state:'ready',address:ADDRESS_A});
 assert.deepEqual(calls,[KEY]);
});
test('missing, malformed, wrong-network and non-value settings never provide a reward',()=>{
 const invalid=[
  null,'{',JSON.stringify([]),JSON.stringify(null),
  JSON.stringify({}),JSON.stringify({[FIELD]:{type:'value',value:''}}),
  JSON.stringify({[FIELD]:{type:'checkbox',value:ADDRESS_A}}),
  JSON.stringify({[FIELD]:{type:'value',value:4}}),
  saved(' '+ADDRESS_A),saved(ADDRESS_A+' '),saved(ADDRESS_A.replace('kaspatest:','kaspa:')),
  JSON.stringify({'bridge-mainnet-internalCpuMinerAddress':{type:'value',value:ADDRESS_A}}),
  ' '.repeat(65537)
 ];
 for(const value of invalid){
  const result=readSavedTestnetReward(storage(value));
  assert.notEqual(result.state,'ready');assert.equal(result.address,null);
 }
});
test('storage denial fails closed without recovering from stale data',()=>{
 assert.deepEqual(readSavedTestnetReward({getItem(){throw Error('storage denied');}}),
  {state:'unavailable',address:null});
 assert.deepEqual(readSavedTestnetReward(undefined),{state:'unavailable',address:null});
});
test('a bound provider socket alone is not authenticated RPC',()=>{
 const s=status();s.provider={phase:'bound'};s.remote.attached=false;
 assert.equal(scopedMiningStages(s,null,true,0).rpc,'unverified');
 assert.equal(scopedMiningStages(status(),null,true,0).rpc,'authenticated');
 assert.equal(scopedMiningStages(status(),null,false,0).rpc,'unavailable');
});
test('admission and owner attachment alone never claim CPU or GPU execution',()=>{
 const s=status(true);s.lastReceipt={admitted:true,executionVerified:false};
 const stage=scopedMiningStages(s,null,true,0);
 assert.equal(stage.owner,'attached');assert.deepEqual(stage.engines,[]);
 assert.deepEqual(scopedMiningStages(status(false),view(),true,0).engines,[]);
});
test('CPU and GPU can both be shown running only from a fresh matching native owner',()=>{
 const s=status(true),v=view();
 assert.deepEqual(scopedMiningStages(s,v,true,0).engines.map(d=>[d.backend,d.lastState]),
  [['cpu','running'],['gpu','running']]);
 assert.equal(allowedEngineOperation(s,v,true,0,'disable cpu'),true);
 assert.equal(allowedEngineOperation(s,v,true,0,'disable '+GPU),true);
 assert.equal(allowedEngineOperation(s,v,true,0,'stop-all'),true);
 assert.equal(allowedEngineOperation(s,v,true,0,'enable cpu'),false);
});
test('stale observations, changed owner epochs and lost RPC suppress engine control',()=>{
 for(const change of [
  (s,v)=>{v.bridgeEpoch='74';},(s,v)=>{v.devices.frame.workerPid=43;},
  (s,v)=>{s.remote.network_verified=false;},(s,v)=>{v.devices.frame.measurementsCurrent=false;}
 ]){
  const s=status(true),v=view();change(s,v);
  assert.deepEqual(scopedMiningStages(s,v,true,0).engines,[]);
  assert.equal(allowedEngineOperation(s,v,true,0,'stop-all'),false);
 }
 assert.deepEqual(scopedMiningStages(status(true),view(),true,2501).engines,[]);
 assert.equal(allowedEngineOperation(status(true),view(),true,2501,'enable cpu'),false);
});

class Element{
 constructor(tag){this.tagName=tag;this.children=[];this.dataset={};this.listeners=new Map();
  this.isConnected=true;this.value='';this.disabled=false;this.hidden=false;this.textContent='';}
 append(...nodes){for(const n of nodes){n.parent=this;this.children.push(n);}}
 replaceChildren(...nodes){this.children=[];this.append(...nodes);}
 remove(){if(this.parent)this.parent.children=this.parent.children.filter(n=>n!==this);}
 setAttribute(name,value){this[name]=value;}
 addEventListener(name,fn){this.listeners.set(name,fn);}
 click(){this.listeners.get('click')?.({target:this});}
}
function find(root,id){
 if(root.id===id)return root;
 for(const child of root.children){const found=find(child,id);if(found)return found;}
 return null;
}
function browserFixture(run){
 const previousDocument=Object.getOwnPropertyDescriptor(globalThis,'document');
 const previousStorage=Object.getOwnPropertyDescriptor(globalThis,'localStorage');
 let current=saved(ADDRESS_A),writes=0;
 const source={getItem:key=>key===KEY?current:null,setItem(){writes++;}};
 const root=new Element('main');
 Object.defineProperty(globalThis,'document',{configurable:true,value:{
  documentElement:{lang:'en'},createElement:tag=>new Element(tag),getElementById:id=>find(root,id)}});
 Object.defineProperty(globalThis,'localStorage',{configurable:true,value:source});
 try{return run({root,setSaved:value=>{current=value;},writes:()=>writes});}
 finally{
  if(previousDocument)Object.defineProperty(globalThis,'document',previousDocument);else delete globalThis.document;
  if(previousStorage)Object.defineProperty(globalThis,'localStorage',previousStorage);else delete globalThis.localStorage;
 }
}
test('scoped panel displays the saved reward read-only and never starts on render/remount',()=>{
 browserFixture(({root,writes})=>{
  const attached=[];
  const opts={known:true,busy:false,ageMs:0,onAttach:value=>attached.push(value),onRequest:()=>assert.fail('no implicit request')};
  renderScopedMinerControls(root,status(),null,opts);
  const reward=find(root,'kgwScopedMinerReward');
  assert.equal(reward.readOnly,true);assert.equal(reward.value,ADDRESS_A);
  assert.equal(find(root,'kgwScopedMinerAttach').disabled,false);
  const other=status();other.selected_profile.id='qa_other';
  renderScopedMinerControls(root,other,null,opts);
  assert.equal(reward.value,ADDRESS_A);assert.deepEqual(attached,[]);
  clearScopedMinerControls(root);renderScopedMinerControls(root,status(),null,opts);
  assert.equal(reward.value,ADDRESS_A);assert.deepEqual(attached,[]);assert.equal(writes(),0);
 });
});
test('a settings change after rendering requires another review before explicit attach',()=>{
 browserFixture(({root,setSaved,writes})=>{
  const attached=[],opts={known:true,busy:false,ageMs:0,onAttach:value=>attached.push(value),onRequest:()=>{}};
  renderScopedMinerControls(root,status(),null,opts);
  setSaved(saved(ADDRESS_B));
  find(root,'kgwScopedMinerAttach').click();
  assert.deepEqual(attached,[]);assert.equal(find(root,'kgwScopedMinerAttach').disabled,true);
  assert.equal(find(root,'kgwScopedMinerReward').value,ADDRESS_B);
  renderScopedMinerControls(root,status(),null,opts);
  find(root,'kgwScopedMinerAttach').click();
  assert.deepEqual(attached,[ADDRESS_B]);assert.equal(writes(),0);
 });
});
test('clearing the saved reward disables attach without starting or saving anything',()=>{
 browserFixture(({root,setSaved,writes})=>{
  const opts={known:true,busy:false,ageMs:0,onAttach:()=>assert.fail('no attach'),onRequest:()=>{}};
  renderScopedMinerControls(root,status(),null,opts);
  setSaved(saved(''));renderScopedMinerControls(root,status(),null,opts);
  assert.equal(find(root,'kgwScopedMinerReward').value,'');
  assert.equal(find(root,'kgwScopedMinerAttach').disabled,true);
  find(root,'kgwScopedMinerAttach').click();assert.equal(writes(),0);
 });
});

test('live metrics preserve exact u64 counters for each authenticated engine',()=>{
 const metrics=currentDeviceMetrics(status(true),view(),true,100);
 assert.equal(metrics.length,2);
 assert.deepEqual(metrics[0],{engine:'cpu',hashrateHs:1234,
  hashes:'18446744073709551615',submitted:'9007199254740994',confirmedBlue:'9007199254740993',expiresAfterMs:2400});
 assert.equal(metrics[1].engine,GPU);assert.equal(metrics[1].hashrateHs,2000000);
 assert.equal(metrics[1].hashes,'9007199254740995');
});

test('stale, foreign and closed native frames never provide current metrics',()=>{
 for(const change of [
  (s,v)=>{s.remote.attached=false;},(s,v)=>{s.controlled_miner_attached=false;},
  (s,v)=>{s.bridge_state='stopped';},(s,v)=>{v.workerPid=43;},
  (s,v)=>{v.bridgeEpoch='74';},(s,v)=>{v.sessionOpen=false;},
  (s,v)=>{v.devices.frame.workerPid=43;},(s,v)=>{v.devices.frame.bridgeEpoch='74';},
  (s,v)=>{v.devices.frame.network='mainnet';},(s,v)=>{v.devices.frame.sessionOpen=false;},
  (s,v)=>{v.devices.frame.measurementsCurrent=false;},(s,v)=>{v.devices.frame.sequence='0';},
  (s,v)=>{v.devices.frame.devices.push({...v.devices.frame.devices[0]});}
 ]){
  const s=status(true),v=view();change(s,v);assert.deepEqual(currentDeviceMetrics(s,v,true,0),[]);
 }
 for(const age of [-1,2501,Infinity,NaN])assert.deepEqual(currentDeviceMetrics(status(true),view(),true,age),[]);
 assert.deepEqual(currentDeviceMetrics(status(true),view(),false,0),[]);
});

test('sample age includes elapsed frontend time and expires independently per device',()=>{
 const v=view();v.devices.frame.devices[0].live.sampleAgeMs=5750;
 assert.equal(currentDeviceMetrics(status(true),v,true,250)[0].expiresAfterMs,0);
 assert.deepEqual(currentDeviceMetrics(status(true),v,true,251).map(m=>m.engine),[GPU]);
 assert.equal(currentDeviceMetrics(status(true),view(),true,2500).length,2);
 for(const value of [-1,6001,1.5,NaN,Infinity]){
  const sample=view();sample.devices.frame.devices[0].live.sampleAgeMs=value;
  assert.deepEqual(currentDeviceMetrics(status(true),sample,true,0).map(m=>m.engine),[GPU]);
 }
});

test('unknown rate remains distinct from measured zero and corrupt metrics are hidden',()=>{
 const zero=view();zero.devices.frame.devices[0].live={hashes:'0',submitted:'0',confirmedBlue:'0',hashrateHs:0,sampleAgeMs:0};
 assert.equal(currentDeviceMetrics(status(true),zero,true,0)[0].hashrateHs,0);
 zero.devices.frame.devices[0].live.hashrateHs=null;
 assert.equal(currentDeviceMetrics(status(true),zero,true,0)[0].hashrateHs,null);
 assert.equal(currentDeviceMetrics(status(true),zero,true,0)[0].hashes,'0');
 for(const change of [
  m=>{m.hashrateHs=-1;},m=>{m.hashrateHs=NaN;},m=>{m.hashrateHs=Infinity;},
  m=>{m.hashrateHs='1';},m=>{delete m.hashrateHs;},
  m=>{m.hashes='18446744073709551616';},m=>{m.hashes=9007199254740992;},
  m=>{m.hashes='01';},m=>{m.submitted='-1';},m=>{m.confirmedBlue='1.0';},
  m=>{m.submitted='2';m.confirmedBlue='3';}
 ]){
  const v=view();change(v.devices.frame.devices[0].live);
  assert.deepEqual(currentDeviceMetrics(status(true),v,true,0).map(m=>m.engine),[GPU]);
 }
 const stopped=view();stopped.devices.frame.devices[0].lastState='stopped';
 assert.deepEqual(currentDeviceMetrics(status(true),stopped,true,0).map(m=>m.engine),[GPU]);
 const unticketed=view();unticketed.devices.frame.devices[0].ticket='0';
 assert.deepEqual(currentDeviceMetrics(status(true),unticketed,true,0).map(m=>m.engine),[GPU]);
});

function timerFixture(run){
 const originalSet=globalThis.setTimeout,originalClear=globalThis.clearTimeout;
 let now=0,next=0;const timers=new Map();
 globalThis.setTimeout=(fn,delay)=>{const id=++next;timers.set(id,{fn,at:now+delay});return id;};
 globalThis.clearTimeout=id=>timers.delete(id);
 try{return run({advance:ms=>{now+=ms;for(const [id,t] of [...timers])if(t.at<=now){timers.delete(id);t.fn();}},
  callbacks:()=>[...timers.values()].map(t=>t.fn),pending:()=>timers.size});}
 finally{globalThis.setTimeout=originalSet;globalThis.clearTimeout=originalClear;}
}
const readMetricsCell=(root,engine,key)=>find(root,'kgwScopedMiner-'+engine+'-'+key);
const noActionOpts=ageMs=>({known:true,busy:false,ageMs,
 onAttach:()=>assert.fail('metrics cannot attach an owner'),onRequest:()=>assert.fail('metrics cannot control an engine')});

test('normal rendered rows show rates and all exact counters without implicit actions',()=>{
 browserFixture(({root,writes})=>timerFixture(()=>{
  renderScopedMinerControls(root,status(true),view(),noActionOpts(0));
  assert.equal(readMetricsCell(root,'cpu','hashrate').textContent,'1.23 kH/s');
  assert.equal(readMetricsCell(root,'cpu','hashrate').parent.children[0].textContent,'Hash rate');
  assert.equal(readMetricsCell(root,'cpu','hashes').textContent,'18446744073709551615');
  assert.equal(readMetricsCell(root,'cpu','submitted').textContent,'9007199254740994');
  assert.equal(readMetricsCell(root,'cpu','confirmedBlue').textContent,'9007199254740993');
  assert.equal(readMetricsCell(root,GPU,'hashrate').textContent,'2 MH/s');
  const zero=view();zero.devices.frame.devices[0].live={hashes:'0',submitted:'0',confirmedBlue:'0',hashrateHs:0,sampleAgeMs:0};
  renderScopedMinerControls(root,status(true),zero,noActionOpts(0));
  assert.equal(readMetricsCell(root,'cpu','hashrate').textContent,'0 H/s');
  assert.equal(readMetricsCell(root,'cpu','hashes').textContent,'0');
  zero.devices.frame.devices[0].live.hashrateHs=null;
  renderScopedMinerControls(root,status(true),zero,noActionOpts(0));
  assert.equal(readMetricsCell(root,'cpu','hashrate').textContent,'Unavailable');
  assert.equal(readMetricsCell(root,'cpu','hashes').textContent,'0');
  assert.equal(writes(),0);clearScopedMinerControls(root);
 }));
});

test('rendered measurements expire without another RPC, separately for CPU and GPU',()=>{
 browserFixture(({root,writes})=>timerFixture(clock=>{
  const v=view();v.devices.frame.devices[0].live.sampleAgeMs=5900;
  renderScopedMinerControls(root,status(true),v,noActionOpts(10));
  clock.advance(90);
  assert.equal(readMetricsCell(root,'cpu','hashes').textContent,'18446744073709551615');
  clock.advance(1);
  assert.equal(readMetricsCell(root,'cpu','hashes').textContent,'Unavailable');
  assert.equal(readMetricsCell(root,GPU,'hashes').textContent,'9007199254740995');
  clock.advance(2400);
  assert.equal(readMetricsCell(root,GPU,'hashrate').textContent,'Unavailable');
  assert.equal(readMetricsCell(root,GPU,'submitted').textContent,'Unavailable');
  assert.equal(writes(),0);clearScopedMinerControls(root);assert.equal(clock.pending(),0);
 }));
});

test('old expiry callbacks cannot erase a newer frame; owner loss removes the cells',()=>{
 browserFixture(({root})=>timerFixture(clock=>{
  renderScopedMinerControls(root,status(true),view(),noActionOpts(0));
  const obsolete=clock.callbacks();
  const newer=view();newer.devices.frame.sequence='2';newer.devices.frame.devices[0].live.hashes='18446744073709551614';
  renderScopedMinerControls(root,status(true),newer,noActionOpts(0));
  for(const callback of obsolete)callback();
  assert.equal(readMetricsCell(root,'cpu','hashes').textContent,'18446744073709551614');
  const foreign=view();foreign.devices.frame.bridgeEpoch='99';
  renderScopedMinerControls(root,status(true),foreign,noActionOpts(0));
  assert.equal(readMetricsCell(root,'cpu','hashes'),null);assert.equal(clock.pending(),0);
  renderScopedMinerControls(root,status(true),view(),noActionOpts(2501));
  assert.equal(readMetricsCell(root,GPU,'hashrate'),null);clearScopedMinerControls(root);
 }));
});

// V67: a pending stop is not live mining, even if a frame still carries an old sample.
test('V67 stop intent hides old rate before the owner acknowledges stop',()=>{
 const v=view();v.devices.frame.devices[0].requested=false;
 assert.deepEqual(currentDeviceMetrics(status(true),v,true,0).map(m=>m.engine),[GPU]);
});

test('V67 operation blockers distinguish confirmed facts and fail closed',()=>{
 const cases=[
  [s=>s.remote.network_verified=false,'network_unverified'],
  [s=>s.bridge_state='stopped','bridge_not_running'],
  [s=>s.can_control_miner=false,'owner_unavailable'],
  [s=>s.controlled_miner_release_qualified=false,'release_unqualified']
 ];
 for(const [change,reason] of cases){
  const s=status(true);change(s);
  assert.equal(engineOperationBlocker(s,view(),true,0,'enable cpu'),reason);
  assert.equal(allowedEngineOperation(s,view(),true,0,'enable cpu'),false);
 }
 const s=status(true),v=view();
 assert.equal(engineOperationBlocker(s,v,false,0,'enable cpu'),'status_unavailable');
 assert.equal(engineOperationBlocker(s,v,true,2501,'enable cpu'),'observation_stale');
 v.devices.frame.measurementsCurrent=false;
 assert.equal(engineOperationBlocker(s,v,true,0,'enable cpu'),'safety_closed');
 assert.equal(allowedEngineOperation(s,v,true,0,'enable cpu'),false);
 v.devices.frame.measurementsCurrent=true;
 v.devices.frame.devices[0].lastState='faulted';
 v.devices.frame.devices[0].requested=false;
 assert.equal(engineOperationBlocker(s,v,true,0,'enable cpu'),'fault_ack_required');
});
test('V67 disabled controls explain why in both languages without leaking raw errors',()=>{
 browserFixture(({root})=>timerFixture(()=>{
  const s=status(true),v=view();
  v.devices.frame.devices[0].lastState='faulted';v.devices.frame.devices[0].requested=false;
  renderScopedMinerControls(root,s,v,noActionOpts(0));
  const reason=find(root,'kgwScopedMinerReason-cpu');
  assert.match(reason.textContent,/resolve its fault/);
  const row=find(root,'kgwScopedMinerDevice-cpu');
  const button=row.children.find(x=>x.tagName==='button');
  assert.equal(button.disabled,true);
  assert.equal(button['aria-describedby'],reason.id);
  assert.match(minerDiagnosticText('invalid_limits'),/operating limits/);
  assert.doesNotMatch(minerDiagnosticText('secret raw exception'),/secret raw exception/);
  document.documentElement.lang='ar';
  renderScopedMinerControls(root,s,v,noActionOpts(0));
  assert.match(reason.textContent,/معالجة العطل/);
  v.devices.frame.measurementsCurrent=false;
  renderScopedMinerControls(root,s,v,noActionOpts(0));
  assert.match(find(root,'kgwScopedMinerBlockedReason').textContent,/شروط أمان التعدين/);
  assert.equal(find(root,'kgwScopedMinerDevice-cpu'),null);
  clearScopedMinerControls(root);
 }));
});

// V67-A7: a stalled native poll must not leave actionable controls or current states.
test('V67 expiry disables all engine controls even without another native observation',()=>{
 browserFixture(({root})=>timerFixture(clock=>{
  let requests=0;
  const opts={...noActionOpts(10),onRequest:()=>requests++};
  renderScopedMinerControls(root,status(true),view(),opts);
  const button=find(root,'kgwScopedMinerDevice-cpu').children.find(x=>x.tagName==='button');
  const stop=find(root,'kgwScopedMinerStopAll');
  assert.equal(button.disabled,false);
  assert.equal(stop.disabled,false);
  clock.advance(2490);
  assert.equal(button.disabled,false);
  clock.advance(1);
  assert.equal(button.disabled,true);
  assert.equal(stop.disabled,true);
  assert.match(find(root,'kgwScopedMinerReason-cpu').textContent,/stale/i);
  assert.equal(readMetricsCell(root,'cpu','hashrate').textContent,'Unavailable');
  assert.doesNotMatch(find(root,'kgwScopedMinerDevice-cpu').children[0].textContent,/Running/);
  button.click();stop.click();
  assert.equal(requests,0);
  clearScopedMinerControls(root);
  assert.equal(clock.pending(),0);
 }));
});

test('V67 native response latency consumes the observation freshness budget',()=>{
 assert.equal(observationAgeMs(100,2599),2499);
 assert.equal(freshObservationAge(observationAgeMs(100,2600)),true);
 assert.equal(freshObservationAge(observationAgeMs(100,2601)),false);
 for(const [start,end] of [[NaN,100],[100,NaN],[100,99],[-1,10],[0,Infinity]]){
  assert.equal(observationAgeMs(start,end),Infinity);
  assert.equal(freshObservationAge(observationAgeMs(start,end)),false);
 }
});

test('V68 zero work is distinct from unmeasured work and stopped state',()=>{
 browserFixture(({root})=>timerFixture(clock=>{
  const v=view(); const cpu=v.devices.frame.devices[0];
  cpu.live.hashrateHs=0;cpu.live.sampleAgeMs=5900;
  renderScopedMinerControls(root,status(true),v,noActionOpts(0));
  const work=find(root,'kgwScopedMinerWork-cpu');
  assert.equal(work.hidden,false);
  assert.match(work.textContent,/No hashes/);
  assert.equal(readMetricsCell(root,'cpu','hashrate').textContent,'0 H/s');
  clock.advance(101);
  assert.match(work.textContent,/not measured/);
  assert.equal(readMetricsCell(root,'cpu','hashrate').textContent,'Unavailable');
  document.documentElement.lang='ar';
  cpu.live.hashrateHs=null;cpu.live.sampleAgeMs=0;
  renderScopedMinerControls(root,status(true),v,noActionOpts(0));
  assert.match(work.textContent,/لم يتأكد/);
  cpu.live.hashrateHs=0;
  renderScopedMinerControls(root,status(true),v,noActionOpts(0));
  assert.match(work.textContent,/لا توجد تجزئات/);
  cpu.live.hashrateHs=1;
  renderScopedMinerControls(root,status(true),v,noActionOpts(0));
  assert.equal(work.hidden,true);
  cpu.lastState='stopped';cpu.requested=false;
  renderScopedMinerControls(root,status(true),v,noActionOpts(0));
  assert.equal(work.hidden,true);
  clearScopedMinerControls(root);
 }));
});

test('noncanonical sequence and case-duplicate GPU identity cannot authorize controls',()=>{
 const s=status(true);
 for(const seq of ['0','01','18446744073709551616',1]){
  const v=view();v.devices.frame.sequence=seq;
  assert.deepEqual(scopedMiningStages(s,v,true,0).engines,[]);
  assert.equal(allowedEngineOperation(s,v,true,0,'stop-all'),false);
 }
 const v=view();const gpu=v.devices.frame.devices[1];
 v.devices.frame.devices.push({...gpu,deviceId:'gpu:GPU-'+GPU.slice(4).toUpperCase()});
 assert.deepEqual(currentDeviceMetrics(s,v,true,0),[]);
 assert.equal(allowedEngineOperation(s,v,true,0,'stop-all'),false);
});
test('matching but missing or non-TLS remote endpoints are not authentication',()=>{
 for(const ep of [undefined,'','grpc://127.0.0.1:1',42]){
  const s=status(true);s.selected_profile.endpoint=ep;s.remote.endpoint=ep;
  assert.equal(scopedMiningStages(s,view(),true,0).rpc,'unverified');
  assert.equal(allowedEngineOperation(s,view(),true,0,'stop-all'),false);
 }
});
test('non-number age and non-boolean known cannot become current evidence',()=>{
 for(const age of ['0',null,undefined]){
  assert.deepEqual(currentDeviceMetrics(status(true),view(),true,age),[]);
  assert.equal(allowedEngineOperation(status(true),view(),true,age,'stop-all'),false);
 }
 assert.equal(allowedEngineOperation(status(true),view(),1,0,'stop-all'),false);
});
