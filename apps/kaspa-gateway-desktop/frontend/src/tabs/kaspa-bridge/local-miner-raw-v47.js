// Exact original miner payloads only; a single read returns both engines.
// Source reader status is not a claim that mining is active.
import init, {localRawLogValidatePair,localRawLogValidateScoped,localRawLogInstall,localRawLogRead,localRawLogInvalidate,localRawLogFresh} from "../../../generated/kgw_frontend_wasm/kgw_frontend_wasm.js";
const nets=['testnet10','testnet13','testnet14'];
const engines=['cpu','gpu'];
const state=new Map();
const fresh=s=>s.updated!==null&&localRawLogFresh(s.updated,performance.now());
const tr=(en,ar)=>document.documentElement.lang.toLowerCase().startsWith('ar')?ar:en;
export function validMinerRawPair(r,network){
 return localRawLogValidatePair(r,network);
}
function set(e,text){if(e.textContent!==text)e.textContent=text;}
function panel(net){return document.getElementById('kgw-bridge-live-panel-'+net);}
function visible(p){return p&&p.isConnected&&!p.hidden&&p.getClientRects().length>0&&document.visibilityState==='visible';}
// Reuse the same bounded, validated payload as Live Bridge Monitor. A tab
// switch changes presentation only. A late read cannot cross owner boundaries.
function activeOwner(mode){
 const owner=document.getElementById('kgwRemoteSettings');
 return owner?.dataset.mode===mode&&owner.dataset.network==='testnet10'&&!owner.dataset.checking;
}
function rawNode(engine,part){
 return document.getElementById('bridge-testnet10-'+engine+'-'+part);
}
export function clearEngineLogs(reason){
 for(const engine of engines){
  const pre=rawNode(engine,'raw'),source=rawNode(engine,'source');
  if(!pre||!source)continue;
  set(pre,'');delete pre.dataset.session;
  if(reason)delete source.dataset.bridgeLabel;else source.dataset.bridgeLabel='noLogs';
  set(source,reason||tr('Logs are available when a mining session is open.','تظهر السجلات عند فتح جلسة تعدين.'));
 }
}
export function showEngineLogs(frame,mode){
 if(!activeOwner(mode))return;
 if(!(mode==='scoped'?localRawLogValidateScoped(frame):mode==='managed'&&validMinerRawPair(frame,'testnet10')&&frame.configured))return;
 for(const engine of engines){
  const pre=rawNode(engine,'raw'),source=rawNode(engine,'source');
  if(!pre||!source)continue;
  const scoped=mode==='scoped',item=frame[engine];
  const identity=[mode,frame.workerPid,scoped?frame.bridgeEpoch:frame.epoch,item.generation].join(':');
  const follow=pre.dataset.session!==identity||pre.scrollHeight-pre.scrollTop-pre.clientHeight<32;
  const status=scoped
    ? (frame.sessionOpen&&item.active?tr('Log writer active','كاتب السجل نشط'):tr('Log writer inactive','كاتب السجل غير نشط'))
    : sourceLabel(frame);
  const omitted=item.discarded?' · '+tr('Omitted events','أحداث غير معروضة')+' '+item.discarded:'';
  const invalid=frame.invalid?' · '+tr('Invalid records','سجلات غير صالحة')+' '+frame.invalid:'';
  delete source.dataset.bridgeLabel;
  set(source,engine.toUpperCase()+' · '+status+omitted+invalid);
  pre.dataset.session=identity;
  set(pre,item.text);
  if(follow)pre.scrollTop=pre.scrollHeight;
 }
}
function unavailable(i,reason){i.copyEpoch++;set(i.pre,'');set(i.status,reason);i.copy.disabled=true;}
function absent(s,reason){
 if(activeOwner('managed'))clearEngineLogs(reason);
 for(const i of s.items.values())unavailable(i,reason);s.updated=null;s.identity=null;}
function sourceLabel(r){
 const prefix=r.readerState==='open'?tr('Local log stream open — PID ','قناة السجل المحلي مفتوحة — PID '):
 r.readerState==='ended'?tr('Retained local log — stream closed — PID ','سجل محلي محفوظ — القناة مغلقة — PID '):
 tr('Local log awaiting reader — PID ','السجل المحلي بانتظار القارئ — PID ');
 return prefix+r.workerPid;
}
function mount(net,p){
 const old=state.get(net);if(old?.panel===p&&old.root.isConnected)return old;
 const root=document.createElement('section');root.id='kgw-local-miner-logs-'+net;root.dataset.kgwNoI18n='true';
 const items=new Map();
 const s={panel:p,root,items,updated:null,identity:null};
 for(const engine of engines){
  const details=document.createElement('div');details.className='miner-log-view';details.id='kgw-local-miner-'+net+'-'+engine;
  const summary=document.createElement('summary');summary.textContent=(engine==='cpu'?'CPU':'GPU')+' '+tr('raw log','السجل الخام');
  const status=document.createElement('div');status.setAttribute('role','status');status.textContent=tr('Reading local source','قراءة المصدر المحلي');
  const copy=document.createElement('button');copy.type='button';copy.textContent=tr('Copy Log','نسخ السجل');copy.disabled=true;
  const pre=document.createElement('pre');pre.id='kgw-local-miner-output-'+net+'-'+engine;pre.dir='ltr';pre.setAttribute('aria-label',(engine==='cpu'?'CPU':'GPU')+' raw log');pre.tabIndex=0;pre.style.cssText='white-space:pre;overflow:auto;direction:ltr;text-align:left;min-height:100px;max-height:36vh;max-width:100%';
  details.append(status,copy,pre);root.append(details);
  const item={details,summary,status,copy,pre,copyEpoch:0};items.set(engine,item);
  copy.addEventListener('click',async()=>{if(copy.disabled||!visible(details))return;if(!fresh(s)){absent(s,tr('Local log read unavailable','تعذرت قراءة السجل المحلي'));return;}const epoch=++item.copyEpoch,text=pre.textContent??'';const current=()=>state.get(net)===s&&visible(details)&&fresh(s)&&!copy.disabled&&item.copyEpoch===epoch&&pre.textContent===text;try{await navigator.clipboard.writeText(text);if(current())set(copy,tr('Copied','تم النسخ'));}catch{if(current())set(copy,tr('Copy unavailable','تعذر النسخ'));}});

 }
 const bridgePre=p.querySelector('pre.bridge-v7-log');if(bridgePre)p.insertBefore(root,bridgePre);else p.append(root);
 state.set(net,s);logTabs(net,p,s,bridgePre);return s;
}
function renderPair(s,r,observedAt){
 if(!localRawLogFresh(observedAt,performance.now())){absent(s,tr('Local log read unavailable','تعذرت قراءة السجل المحلي'));return;}
 if(!r.configured){absent(s,tr('No local miner log source','لا يوجد مصدر سجل معدّن محلي'));return;}
 const identity=r.workerPid+':'+r.epoch;
 if(s.identity!==identity){for(const i of s.items.values()){i.copyEpoch++;set(i.pre,'');i.copy.disabled=true;}}
 for(const engine of engines){
  const i=s.items.get(engine),value=r[engine],atBottom=i.pre.scrollHeight-i.pre.scrollTop-i.pre.clientHeight<32;
  if(i.pre.textContent!==value.text)i.copyEpoch++;
  set(i.pre,value.text);if(atBottom)i.pre.scrollTop=i.pre.scrollHeight;
  const omission=value.discarded?' | '+tr('omitted events','أحداث غير معروضة')+': '+value.discarded:'';
  const invalid=r.invalid?' | '+tr('invalid source records','سجلات مصدر غير صالحة')+': '+r.invalid:'';
  set(i.status,sourceLabel(r)+omission+invalid);i.copy.disabled=value.text.length===0;
 }
 s.identity=identity;s.updated=observedAt;
 showEngineLogs(r,'managed');
}
function wantsRead(s){
 const managed=activeOwner('managed')&&engines.some(k=>visible(rawNode(k,'raw')));
 return managed||(visible(s.panel)&&[...s.items.values()].some(i=>i.details.open));
}
export function invalidateManagedLogOwner(){
 localRawLogInvalidate('miner');
 for(const s of state.values()){
  // This is the old managed source only; never erase a new scoped projection.
  for(const i of s.items.values())unavailable(i,tr('Local log read unavailable','تعذّر قراءة السجل المحلي'));
  s.updated=null;s.identity=null;
 }
}
function read(net,s){
 const owner=document.getElementById('kgwRemoteSettings'),mode=owner?.dataset.mode;
 const current=()=>state.get(net)===s&&s.root.isConnected&&panel(net)===s.panel&&
  document.getElementById('kgwRemoteSettings')===owner&&owner?.dataset.mode===mode&&
  mode!=='scoped'&&wantsRead(s);
 const reason=()=>tr('Local log read unavailable','تعذرت قراءة السجل المحلي');
 const observedAt=performance.now();
 localRawLogRead('miner',net,'',current,r=>renderPair(s,r,observedAt),()=>absent(s,reason()));
}
function tick(){
 for(const net of nets){
  const p=panel(net);
  const inSettings=activeOwner('managed')&&engines.some(k=>visible(rawNode(k,'raw')));
  if(!p||(!visible(p)&&!inSettings)||activeOwner('scoped'))continue;
  const s=mount(net,p);if(net!=='testnet10')continue;
  for(const engine of engines){const i=s.items.get(engine);set(i.summary,(engine==='cpu'?'CPU':'GPU')+' '+tr('raw log','السجل الخام'));}
  if(inSettings||[...s.items.values()].some(i=>i.details.open)){if(s.updated!==null&&!fresh(s))absent(s,tr('Local log read unavailable','تعذرت قراءة السجل المحلي'));void read(net,s);}
 }
}
if(typeof document!=='undefined'){
 await init();localRawLogInstall('miner',tick);
 document.addEventListener('visibilitychange',()=>{if(document.visibilityState!=='visible'){for(const s of state.values())absent(s,tr('Local log read unavailable','تعذرت قراءة السجل المحلي'));}});
}

function logTabs(net,p,s,bridge){
 if(!bridge)return;
 const bar=document.createElement('div');
 bar.className='miner-tabs';bar.setAttribute('role','tablist');bar.setAttribute('aria-label',tr('Raw logs','السجلات الخام'));
 s.root.prepend(bar);
 const keys=['bridge','cpu','gpu'];
 const buttons=keys.map(k=>{
  const btn=document.createElement('button');btn.type='button';btn.id='raw-tab-'+net+'-'+k;
  btn.setAttribute('role','tab');
  btn.textContent=k==='bridge'?tr('Bridge','الجسر'):k.toUpperCase();
  const view=k==='bridge'?bridge:s.items.get(k).details;
  if(!view.id)view.id='raw-view-'+net+'-'+k;
  view.setAttribute('role','tabpanel');view.setAttribute('aria-labelledby',btn.id);btn.setAttribute('aria-controls',view.id);
  btn.onclick=()=>select(k);
  btn.onkeydown=e=>{
   const i=keys.indexOf(k),n={ArrowRight:(i+1)%3,ArrowLeft:(i+2)%3,Home:0,End:2}[e.key];
   if(n===undefined)return;
   e.preventDefault();e.stopPropagation();select(keys[n]);buttons[n].focus()
  };
  bar.append(btn);return btn
 });
 function select(key){
  s.root.classList.toggle('engine-active',key!=='bridge');
  bridge.classList.toggle('other-log',key!=='bridge');
  p.querySelector('.bridge-v7-log-toolbar')?.classList.toggle('other-log',key!=='bridge');
  buttons.forEach((btn,i)=>{btn.tabIndex=keys[i]===key?0:-1;btn.setAttribute('aria-selected',String(keys[i]===key))});
  for(const [engine,item] of s.items){
   item.details.hidden=engine!==key;
   item.details.open=engine===key;
   if(engine===key){
    if(net!=='testnet10')unavailable(item,tr('No local miner log source','لا يوجد مصدر سجل تعدين محلي'));
    else if(!fresh(s))absent(s,tr('Reading local source','قراءة المصدر المحلي'));
    requestAnimationFrame(()=>{item.pre.scrollTop=item.pre.scrollHeight});
   }
  }
  if(key!=='bridge'&&net==='testnet10')tick()
 }
 select('bridge')
}
