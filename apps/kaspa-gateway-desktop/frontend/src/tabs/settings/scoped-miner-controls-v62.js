// Explicit local engine controls for a verified scoped Testnet10 owner.
// Native admission is authoritative; no automatic start or retry.
import {
 scopedMinerObservationAge, scopedMinerFreshAge, scopedMinerVerified,
 scopedMinerCanAttach, scopedMinerValidReward, scopedMinerFreshDevices,
 scopedMinerDeviceMetrics, scopedMinerOperationBlocker
} from "../../../generated/kgw_frontend_wasm/kgw_frontend_wasm.js";
const tr=(ar,en)=>document.documentElement.lang.toLowerCase().startsWith('ar')?ar:en;
const states=new WeakMap();
export const OBSERVATION_MAX_AGE_MS=2500;
// Include the entire native call's elapsed time, not just time after receipt.
export function observationAgeMs(startedAt,now){
 return typeof startedAt==='number'&&typeof now==='number'?scopedMinerObservationAge(startedAt,now):Infinity;
}
export const freshObservationAge=age=>typeof age==='number'&&scopedMinerFreshAge(age);
const verified=s=>scopedMinerVerified(s);
export function canAttachControlled(s,known){
 return scopedMinerCanAttach(s,known===true);
}
export function validReward(value){return scopedMinerValidReward(value);}
const REWARD_STORAGE_KEY='kgw.bridge.direct.v51.saved:testnet10';
const REWARD_FIELD='bridge-testnet10-internalCpuMinerAddress';
// The ordinary saved Testnet10 setting is the only public reward source.
// Do not fall back to a detached DOM input, another network, or a cached value.
export function readSavedTestnetReward(storage){
 try{
  const source=arguments.length?storage:globalThis.localStorage;
  if(!source||typeof source.getItem!=='function')return {state:'unavailable',address:null};
  const raw=source.getItem(REWARD_STORAGE_KEY);
  if(raw===null)return {state:'missing',address:null};
  if(typeof raw!=='string'||raw.length>65536)return {state:'invalid',address:null};
  const saved=JSON.parse(raw);
  if(!saved||typeof saved!=='object'||Array.isArray(saved))return {state:'invalid',address:null};
  const field=saved[REWARD_FIELD];
  if(field===undefined)return {state:'missing',address:null};
  if(!field||typeof field!=='object'||Array.isArray(field)||field.type!=='value'||typeof field.value!=='string')return {state:'invalid',address:null};
  if(field.value==='')return {state:'missing',address:null};
  if(!validReward(field.value))return {state:'invalid',address:null};
  return {state:'ready',address:field.value};
 }catch{return {state:'unavailable',address:null};}
}
export function freshDeviceList(s,v,known,ageMs){
 return scopedMinerFreshDevices(s,v,known===true,typeof ageMs==='number'?ageMs:Infinity);
}
export function currentDeviceMetrics(s,v,known,ageMs){
 return scopedMinerDeviceMetrics(s,v,known===true,typeof ageMs==='number'?ageMs:Infinity);
}
function formatRate(rate){
 if(rate===null)return tr('غير متاح','Unavailable');
 const scale=rate>=1e12?[1e12,'TH/s']:rate>=1e9?[1e9,'GH/s']:rate>=1e6?[1e6,'MH/s']:rate>=1e3?[1e3,'kH/s']:[1,'H/s'];
 return new Intl.NumberFormat('en',{maximumFractionDigits:2}).format(rate/scale[0])+' '+scale[1];
}
function renderMetricCells(row,m){
 const unavailable=tr('غير متاح','Unavailable');
 const fields=[
  ["hashrate",tr("معدل الهاش","Hash rate"),m?formatRate(m.hashrateHs):unavailable],
  ["hashes",tr("إجمالي الهاش","Total hashes"),m?m.hashes:unavailable],
  ["submitted",tr("المُرسلة","Submitted"),m?m.submitted:unavailable],
  ["confirmedBlue",tr("تأكيدات BLUE","Confirmed BLUE"),m?m.confirmedBlue:unavailable]
 ];
 for(const [key,label,value] of fields){
  const {name,number}=row.metricFields[key];
  if(name.textContent!==label)name.textContent=label;
  if(number.textContent!==value)number.textContent=value;
 }
 row.metrics.dataset.current=String(Boolean(m));
 const work=!row.runningRequested?'':m?.hashrateHs===0?tr('لا توجد تجزئات في نافذة القياس','No hashes in the measurement window'):
 !m||m.hashrateHs===null?tr('لم يتأكد إنتاج الهاش بعد','Hash production not measured') : '';
 if(row.work.textContent!==work)row.work.textContent=work;
 row.work.hidden=!work;
}
function cancelMetricExpiry(x){
 for(const timer of x.metricsTimers)clearTimeout(timer);x.metricsTimers=[];x.metricsRevision++;
}
function expireMetricCells(x,row,delay){
 if(!Number.isFinite(delay))return;
 const revision=x.metricsRevision;
 // Expiration does not wait for the next RPC or change any engine control.
 x.metricsTimers.push(setTimeout(()=>{
  if(revision!==x.metricsRevision)return;
  if(!x.panel.isConnected)return;
  renderMetricCells(row,null);
 },Math.max(0,Math.floor(delay))+1));
}
// A stalled poll cannot leave an apparently current state or enabled button.
function expireControlFrame(x,ageMs){
 if(!freshObservationAge(ageMs))return;
 const revision=x.metricsRevision;
 x.metricsTimers.push(setTimeout(()=>{
  if(revision!==x.metricsRevision||!x.panel.isConnected)return;
  const explanation=minerDiagnosticText('observation_stale');
  x.status.textContent=tr('مالك التعدين المحلي مهيأ؛ انتهت صلاحية قراءة المحركات.','Local mining owner attached; engine observation expired.');
  x.blockedReason.textContent=explanation;
  x.blockedReason.hidden=false;
  x.stop.disabled=true;
  for(const [engine,row] of x.devices){
   row.operation=null;row.button.disabled=true;row.runningRequested=false;
   row.label.textContent=(engine==='cpu'?'CPU':engine)+' · '+tr('القراءة غير محدثة','Observation expired');
   row.reason.textContent=explanation;row.reason.hidden=false;
   renderMetricCells(row,null);
  }
 },Math.max(0,Math.floor(OBSERVATION_MAX_AGE_MS-ageMs))+1));
}
// One decision for the button and its explanation. Never infer an RPC root
// cause from a composite safety flag, and never relax the native admission gate.
export function engineOperationBlocker(s,v,known,ageMs,operation){
 return scopedMinerOperationBlocker(s,v,known===true,typeof ageMs==='number'?ageMs:Infinity,typeof operation==='string'?operation:'');
}
export function allowedEngineOperation(s,v,known,ageMs,operation){
 return engineOperationBlocker(s,v,known,ageMs,operation)===null;
}
const diagnosticLabels=new Map([
 ['busy',['يوجد طلب قيد المعالجة؛ انتظر نتيجته.','A request is in progress; wait for its result.']],
 ['status_unavailable',['حالة الجسر غير متاحة؛ حدّث الاتصال.','Bridge status unavailable; refresh the connection.']],
 ['release_unqualified',['هذه الوظيفة لم تُؤهّل في هذا الإصدار.','This feature is not qualified in this release.']],
 ['network_unverified',['اتصال TN10 غير موثّق؛ تحقق من ملف الاتصال.','TN10 attachment is not verified; check the connection profile.']],
 ['bridge_not_running',['الجسر غير عامل؛ تحقق من حالته قبل التشغيل.','Bridge is not running; check its status before starting.']],
 ['owner_unavailable',['جلسة التحكم غير جاهزة؛ راجع حالة الجسر.','Control session not ready; check bridge status.']],
 ['observation_unavailable',['لا توجد قراءة موثوقة للمحركات؛ حدّث الحالة.','No verified engine observation; refresh status.']],
 ['observation_stale',['قراءة المحركات قديمة؛ حدّث الحالة.','Engine observation is stale; refresh status.']],
 ['safety_closed',['شروط أمان التعدين غير متحققة؛ تحقق من الاتصال والمزامنة.','Mining safety conditions are not satisfied; check connection and synchronization.']],
 ['device_unavailable',['الجهاز غير متاح في الجلسة الحالية؛ تحقق من الجرد.','Device is unavailable in this session; check inventory.']],
 ['fault_ack_required',['يلزم التحقق من انتهاء المحرك ومعالجة العطل قبل التشغيل.','Verify that the engine has ended and resolve its fault before starting.']],
 ['transition_pending',['حالة المحرك لا تسمح بهذا الطلب الآن؛ راجع تحديث الحالة.','Engine state does not permit this request; check the updated status.']],
 ['session_closed',['أُغلقت جلسة التحكم؛ تحقق من توقف المحركات قبل إنشاء جلسة جديدة.','Control session closed; verify engines have stopped before opening a new session.']],
 ['owner_changed',['تغيرت هوية جلسة التحكم؛ حدّث الحالة.','Control session identity changed; refresh status.']],
 ['request_expired',['انتهت صلاحية الطلب؛ تحقق من الحالة قبل طلب جديد.','Request expired; verify status before a new request.']],
 ['request_out_of_order',['ترتيب الطلب غير صالح؛ حدّث حالة الجلسة.','Request order invalid; refresh session status.']],
 ['network_unsupported',['العملية غير مدعومة على هذه الشبكة.','Operation is unsupported on this network.']],
 ['invalid_request',['الطلب غير صالح؛ راجع الخيارات.','Invalid request; review the selection.']],
 ['invalid_limits',['حدود التشغيل غير صالحة؛ راجع إعدادات الجهاز.','Invalid operating limits; review device settings.']],
 ['device_unsupported',['هذا الجهاز أو الإعداد غير مؤهل.','This device or setting is not qualified.']],
 ['internal_error',['تعذر تأكيد الطلب؛ تحقق من حالة المحرك والسجل قبل إعادة المحاولة.','Request could not be confirmed; check engine status and logs before retrying.']]
]);
export function minerDiagnosticText(code){
 return tr(...(diagnosticLabels.get(code)||diagnosticLabels.get('internal_error')));
}
// These stages come only from the authenticated native session and a fresh
// matching local observation. Listener binding or request admission is not mining.
export function scopedMiningStages(s,v,known,ageMs){
 return {
  rpc:known!==true?'unavailable':!s?.selected_profile?'not_selected':verified(s)?'authenticated':'unverified',
  owner:known!==true?'unavailable':s?.controlled_miner_attached===true?'attached':'stopped',
  engines:freshDeviceList(s,v,known,ageMs)
 };
}
function engineStateText(d){
 if(d.lastState==='stopped'&&d.requested)return tr('طلب التشغيل مقبول','Start requested');
 if((d.lastState==='running'||d.lastState==='starting')&&!d.requested)return tr('طلب الإيقاف؛ لم يتأكد الانتهاء','Stop requested; exit not confirmed');
 const labels={
  stopped:['متوقف','Stopped'],starting:['جارٍ التشغيل','Starting'],running:['يعمل','Running'],
  stop_required:['يتطلب الإيقاف','Stop required'],stopping:['جارٍ الإيقاف','Stopping'],
  faulted:['عطل','Faulted'],stop_failed:['تعذر الإيقاف','Stop failed']
 };
 return tr(...labels[d.lastState]);
}
function create(root){
 const panel=document.createElement('section');panel.id='kgwScopedMinerControls';panel.dataset.kgwNoI18n='true';panel.hidden=true;
 const title=document.createElement('h3');title.textContent=tr('التعدين المحلي عبر العقدة البعيدة','Local mining via remote node');
 const connection=document.createElement('div');connection.id='kgwScopedMinerConnection';connection.setAttribute('role','status');
 const status=document.createElement('div');status.setAttribute('role','status');
 const blockedReason=document.createElement('div');blockedReason.id='kgwScopedMinerBlockedReason';blockedReason.setAttribute('role','status');
 const label=document.createElement('label'),caption=document.createElement('span');label.append(caption);
 const reward=document.createElement('input');reward.id='kgwScopedMinerReward';reward.type='text';reward.readOnly=true;reward.maxLength=160;reward.autocomplete='off';reward.spellcheck=false;reward.dir='ltr';reward.placeholder='kaspatest:...';reward.setAttribute('aria-label','Saved Testnet10 reward address');label.append(reward);
 const attach=document.createElement('button');attach.type='button';attach.id='kgwScopedMinerAttach';attach.textContent=tr('تهيئة مالك التعدين','Attach mining owner');
 const rows=document.createElement('div');rows.className='bridge-engine-grid';
 const stop=document.createElement('button');stop.type='button';stop.id='kgwScopedMinerStopAll';stop.textContent=tr('إيقاف جميع المحركات','Stop all engines');
 const receipt=document.createElement('div');receipt.setAttribute('role','status');
 panel.append(title,connection,status,blockedReason,label,attach,rows,stop,receipt);root.append(panel);
 const x={panel,title,caption,connection,status,blockedReason,label,reward,attach,rows,stop,receipt,profile:null,identity:null,callbacks:null,devices:new Map(),metricsTimers:[],metricsRevision:0};
 states.set(root,x);
 attach.addEventListener('click',()=>{
  if(attach.disabled)return;
  const saved=readSavedTestnetReward();
  if(saved.state!=='ready'||saved.address!==reward.value){
   reward.value=saved.address??'';attach.disabled=true;
   receipt.textContent=tr('تغير عنوان المكافأة المحفوظ. راجع العنوان ثم أعد المحاولة.','The saved reward address changed. Review it and try again.');
   return;
  }
  x.callbacks?.onAttach(saved.address);
 });
 stop.addEventListener('click',()=>{if(!stop.disabled)x.callbacks?.onRequest('stop-all');});
 return x;
}
export function clearScopedMinerControls(root){
 const x=states.get(root);if(!x)return;cancelMetricExpiry(x);x.panel.hidden=true;x.reward.value='';x.attach.disabled=true;x.stop.disabled=true;for(const row of x.devices.values())row.root.remove();x.rows.replaceChildren();x.devices.clear();x.profile=null;x.identity=null;x.callbacks=null;x.receipt.textContent='';
}
export function showMinerReceipt(root,message){
 const x=states.get(root);if(x&&!x.panel.hidden)x.receipt.textContent=String(message);
}
export function renderScopedMinerControls(root,s,v,opts){
 if(!root?.isConnected)return;
 const x=states.get(root)||create(root);x.panel.hidden=false;
 const lang=document.documentElement.lang;
 if(x.language!==lang){
  x.title.textContent=tr('محركات التعدين','Mining engines');
  x.caption.textContent=tr('عنوان مكافأة TN10','TN10 reward address');
  x.reward.setAttribute('aria-label',x.caption.textContent);
  x.stop.textContent=tr('إيقاف المحركات','Stop all engines');
  x.attach.textContent=tr('تهيئة التعدين','Prepare mining');
  x.receipt.textContent='';x.language=lang;
 }
 cancelMetricExpiry(x);
 const identity=s?.controlled_miner_attached===true?s.controlled_miner_pid+':'+s.controlled_miner_epoch:null;
 const profile=s?.selected_profile?.id??null;
 if(x.profile!==profile||x.identity!==identity){x.receipt.textContent='';x.profile=profile;x.identity=identity;}
 const savedReward=readSavedTestnetReward();
 x.reward.value=savedReward.address??'';
 const attached=s?.controlled_miner_attached===true;
 const qualified=s?.controlled_miner_release_qualified===true;
 const attachAllowed=!opts.busy&&canAttachControlled(s,opts.known);
 x.callbacks={attachAllowed,onAttach:opts.onAttach,onRequest:opts.onRequest};
 x.label.hidden=attached;
 x.attach.hidden=attached || root.id==="kgwRemoteSettings";
 x.reward.disabled=attached;x.attach.disabled=!attachAllowed||savedReward.state!=='ready';
 const stages=scopedMiningStages(s,v,opts.known,opts.ageMs);
 x.connection.textContent=stages.rpc==='authenticated'?tr('اتصال عقدة Testnet10: موثّق','Testnet10 node connection: authenticated'):
 stages.rpc==='not_selected'?tr('اتصال العقدة: اختر ملف اتصال معتمدًا','Node connection: select an approved profile'):
 stages.rpc==='unavailable'?tr('حالة اتصال العقدة غير متاحة','Node connection status unavailable'):
 tr('اتصال العقدة غير موثّق','Node connection is not authenticated');
 const devices=attached?stages.engines:[];
 const metrics=new Map(currentDeviceMetrics(s,v,opts.known,opts.ageMs).map(m=>[m.engine,m]));
 x.status.textContent=!qualified?tr('التعدين عبر العقدة البعيدة ينتظر التحقق من الإصدار.','Remote-node mining awaits release qualification.'):
 !opts.known?tr('حالة المالك المحلي غير متاحة','Local owner status unavailable'):
 attached?(devices.length?tr('مالك التعدين المحلي مهيأ','Local mining owner attached')+' | '+devices.map(d=>d.backend.toUpperCase()+': '+engineStateText(d)).join(' | '):
 tr('مالك التعدين المحلي مهيأ؛ رصد المحركات غير متاح.','Local mining owner attached; engine observation unavailable.')):
 savedReward.state!=='ready'?tr('احفظ عنوان مكافأة Testnet10 في إعدادات الجسر أولًا.','Save a Testnet10 reward address in Bridge Settings first.'):
 attachAllowed?tr('سيُستخدم عنوان المكافأة المحفوظ. تهيئة المالك لا تشغّل المحركات.','The saved reward address will be used. Attaching the owner does not start engines.'):
 tr('يلزم اتصال موثّق وجسر متوقف','Verified attachment and stopped bridge required');
 x.status.hidden=false;
 x.connection.hidden=root.id==='kgwRemoteSettings';
 if(!attached && attachAllowed && savedReward.state==='ready')x.status.hidden=true;
 const blocked=attached?(opts.busy?'busy':engineOperationBlocker(s,v,opts.known,opts.ageMs,'stop-all')):null;
 const blockedText=blocked?minerDiagnosticText(blocked):'';
 if(x.blockedReason.textContent!==blockedText)x.blockedReason.textContent=blockedText;
 x.blockedReason.hidden=!blocked;
 x.stop.setAttribute('aria-describedby',x.blockedReason.id);
 x.panel.hidden=!attached && (!s?.selected_profile || document.getElementById("kgwScopedPurpose")?.value==="observe");
 const keep=new Set(devices.map(d=>d.engine));
 for(const [k,row] of x.devices){if(!keep.has(k)){row.root.remove();x.devices.delete(k);}}
 for(const d of devices){
  let row=x.devices.get(d.engine);
  if(!row){
   const root=document.createElement('div'),label=document.createElement('span'),button=document.createElement('button');button.type='button';
   root.id='kgwScopedMinerDevice-'+d.engine;root.className='bridge-engine-card';
   const metrics=document.createElement('dl'),metricFields={};metrics.className='kgw-scoped-device-metrics';
   for(const key of ['hashrate','hashes','submitted','confirmedBlue']){
    const cell=document.createElement('div'),name=document.createElement('dt'),number=document.createElement('dd');
    number.id='kgwScopedMiner-'+d.engine+'-'+key;number.dir='auto';
    cell.append(name,number);metrics.append(cell);metricFields[key]={name,number};
   }
   button.addEventListener('click',()=>{if(!button.disabled&&row.operation)x.callbacks?.onRequest(row.operation);});
   const reason=document.createElement('small');reason.id='kgwScopedMinerReason-'+d.engine;
   button.setAttribute('aria-describedby',reason.id);
   const work=document.createElement('small');work.id='kgwScopedMinerWork-'+d.engine;work.hidden=true;
   root.append(label,button,reason,work,metrics);
   // Keep the original event target, identity and admission guards. A card
   // belongs only to its own settings tab, including on multi-GPU systems.
   const target=document.getElementById('bridge-testnet10-'+d.backend+'-devices');
   (target||x.rows).append(root);row={root,label,button,reason,work,metrics,metricFields,operation:null,runningRequested:false};x.devices.set(d.engine,row);
  }
  row.runningRequested=d.lastState==='running'&&d.requested===true;
  const metric=metrics.get(d.engine)||null;renderMetricCells(row,metric);
  if(metric)expireMetricCells(x,row,metric.expiresAfterMs);
  const operation=(d.requested||d.lastState==='running'||d.lastState==='starting'?'disable ':'enable ')+d.engine;
  row.operation=operation;
  const name=d.backend==='gpu'?d.engine:'CPU';
  const cpu=d.backend==='cpu'&&d.lastState==='running'?v.devices.frame.devices.find(device=>device.deviceId==='cpu'):null;
  const counts=Number.isInteger(cpu?.threads)&&Number.isInteger(cpu?.maxThreads)?' · '+cpu.threads+'/'+cpu.maxThreads+' '+tr('خيوط','threads'):'';
  row.label.dir='auto';row.label.textContent=name+' · '+engineStateText(d)+counts;
  row.button.setAttribute('aria-label', (operation.startsWith('disable ')?tr('إيقاف','Stop'):tr('تشغيل','Start'))+' '+name);
  row.button.textContent=operation.startsWith('disable ')?tr('إيقاف','Stop'):tr('تشغيل','Start');
  const reason=opts.busy?'busy':engineOperationBlocker(s,v,opts.known,opts.ageMs,operation);
  row.button.disabled=reason!==null;
  const explanation=reason?minerDiagnosticText(reason):'';
  if(row.reason.textContent!==explanation)row.reason.textContent=explanation;
  row.reason.hidden=!reason;
 }
 x.stop.hidden=!attached||devices.length<2;x.stop.disabled=opts.busy||!allowedEngineOperation(s,v,opts.known,opts.ageMs,'stop-all');
 if(devices.length)expireControlFrame(x,opts.ageMs);
}
