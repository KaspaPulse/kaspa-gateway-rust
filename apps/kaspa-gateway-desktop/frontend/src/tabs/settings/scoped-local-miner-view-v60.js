// Local native controlled-owner logs only. Never fetch remote node logs.
// Text is the original message bytes decoded to UTF-8 by the native owner.
import {localRawLogValidateScoped,localRawLogFresh} from "../../../generated/kgw_frontend_wasm/kgw_frontend_wasm.js";
export function validLocalMinerView(v){
 return localRawLogValidateScoped(v);
}
const tr=(ar,en)=>document.documentElement.lang.toLowerCase().startsWith('ar')?ar:en;
const set=(e,text)=>{if(e.textContent!==text)e.textContent=text;};
const states=new WeakMap();
const fresh=s=>s?.observedAt!==null&&typeof s?.observedAt==='number'&&localRawLogFresh(s.observedAt,performance.now());
function make(root){
 const section=document.createElement('section');section.dataset.kgwNoI18n='true';section.className='kgw-scoped-local-miner-logs';
 section.id='kgwScopedLocalMinerLogs';section.hidden=true;
 const title=document.createElement('h3');title.textContent=tr('سجلات التعدين المحلية','Local native miner logs');section.append(title);
 const status=document.createElement('div');status.setAttribute('role','status');section.append(status);
 const items={};
 for(const k of ['cpu','gpu']){
  const details=document.createElement('details');
  const label=document.createElement('summary');label.textContent=k.toUpperCase()+' '+tr('السجل الخام','raw log');
  const meta=document.createElement('div');meta.setAttribute('role','status');
  const pre=document.createElement('pre');pre.dir='ltr';pre.tabIndex=0;pre.style.cssText='white-space:pre;overflow:auto;direction:ltr;text-align:left;min-height:90px;max-height:34vh;max-width:100%';
  pre.setAttribute('aria-label',k.toUpperCase()+' local raw log');
  const copy=document.createElement('button');copy.type='button';copy.textContent=tr('نسخ السجل','Copy log');copy.disabled=true;
  const copyStatus=document.createElement('span');copyStatus.setAttribute('role','status');
  const item={meta,pre,copy,label,copyStatus,copyEpoch:0,identity:null};
  copy.addEventListener('click',async()=>{
   if(copy.disabled||section.hidden||!root.isConnected||document.visibilityState!=='visible')return;
   if(!fresh(states.get(root))){clearLocalMinerView(root,true);return;}
   const epoch=++item.copyEpoch,text=pre.textContent??'';
   set(copyStatus,'');
   const current=()=>root.isConnected&&!section.hidden&&document.visibilityState==='visible'&&fresh(states.get(root))&&epoch===item.copyEpoch&&!copy.disabled;
   try{await navigator.clipboard.writeText(text);if(current())set(copyStatus,tr('\u062a\u0645 \u0646\u0633\u062e \u0627\u0644\u0633\u062c\u0644','Log copied'));}
   catch{if(current())set(copyStatus,tr('\u062a\u0639\u0630\u0651\u0631 \u0646\u0633\u062e \u0627\u0644\u0633\u062c\u0644','Could not copy log'));}
  });
  details.append(label,meta,copy,copyStatus,pre);section.append(details);items[k]=item;
 }
 root.append(section);const s={section,title,status,items,observedAt:null};states.set(root,s);return s;
}
export function clearLocalMinerView(root,visible=false){
 if(!root?.isConnected)return;const s=states.get(root)||(visible?make(root):null);if(!s)return;
 s.observedAt=null;s.section.hidden=!visible;set(s.status,visible?tr('السجل المحلي غير متاح','Local source unavailable'):'');
 for(const i of Object.values(s.items)){i.copyEpoch++;i.identity=null;set(i.pre,'');set(i.meta,'');set(i.copyStatus,'');i.copy.disabled=true;}
}
export function renderLocalMinerView(root,v,observedAt){
 if(!root?.isConnected)return false;
 if(!validLocalMinerView(v)||!localRawLogFresh(observedAt,performance.now())){clearLocalMinerView(root,true);return false;}
 const s=states.get(root)||make(root);s.observedAt=observedAt;s.section.hidden=false;
 set(s.title,tr('سجلات التعدين','Mining logs'));
 set(s.status,(v.sessionOpen?tr('مصدر محلي مفتوح','Local source open'):tr('جلسة محلية مغلقة','Local session closed'))+' | PID '+v.workerPid+' | '+tr('الجلسة','Session')+' '+v.bridgeEpoch);
 for(const k of ['cpu','gpu']){
  const i=s.items[k],e=v[k],bottom=i.pre.scrollHeight-i.pre.scrollTop-i.pre.clientHeight<32;
  const identity=v.workerPid+':'+v.bridgeEpoch+':'+e.generation;
  if(i.identity!==identity||i.pre.textContent!==e.text){i.copyEpoch++;i.identity=identity;set(i.copyStatus,'');}
  set(i.label,k.toUpperCase()+' · '+tr('السجل الخام','Raw log'));
  set(i.copy,tr('نسخ السجل','Copy log'));i.pre.setAttribute('aria-label',i.label.textContent);
  set(i.pre,e.text);if(bottom)i.pre.scrollTop=i.pre.scrollHeight;
  set(i.meta,(e.active?tr('كاتب السجل نشط','Log writer active'):tr('كاتب السجل غير نشط','Log writer inactive'))+' | '+tr('الجيل','Generation')+' '+e.generation+(e.discarded?' | '+tr('رسائل مستبعدة','Omitted events')+': '+e.discarded:''));
  i.copy.disabled=!e.text.length;
 }
 return true;
}
