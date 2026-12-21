
const root=document.documentElement;

const ar=()=>document.querySelector('#shellLanguageSelect')?.value==='ar'||root.lang==='ar';
const t=(en,arabic)=>ar()?arabic:en;
function refresh(){
 const nav=document.querySelector('.kgw-tabs');if(!nav)return;


 for(const el of document.querySelectorAll('.bridge-v7-runtime-status'))el.classList.toggle('keep-notice',/fail|error|blocked|denied|warning/i.test(el.textContent));
}
refresh();setInterval(refresh,850);

function compactStatus(el){
 const parts=el.textContent.split('|').map(x=>x.trim());
 if(parts.length<2||!parts.some(x=>/^Profile:/.test(x)))return;
 let row=el.nextElementSibling;
 if(!row?.classList.contains('summary014')){
  row=document.createElement('div');row.className='summary014';row.role='status';el.after(row)
 }
 const keys={'Node':t('Node','العقدة'),'Bridge':t('Bridge','الجسر'),'RPC':t('Node link','اتصال العقدة'),'Sync':t('Sync','المزامنة'),'LIVE Stratum':t('Mining address','عنوان التعدين'),'Startup readiness':t('Status','الحالة')};
 const short=parts.filter(x=>/^(Node|Bridge|RPC|Sync|LIVE Stratum|Startup readiness):/.test(x)).filter(x=>!x.startsWith('Startup readiness:')||!/Not ready|Waiting for node sync|Synchronizing/.test(x));
 if(!short.length)return;
 const signature=short.join('|')+ar();if(row.dataset.state===signature)return;
 row.dataset.state=signature;row.replaceChildren();
 for(const field of short){
  const key=field.split(':')[0],val=field.slice(key.length+1).trim();
  const tag=document.createElement('span');tag.className=/^(Running|Available|Synchronized|Ready)$/.test(val)?'ok':/sync|waiting/i.test(val)?'wait':'idle';
  const tr={'Running':'يعمل','Available':'متصل','Not synchronized':'غير متزامن','Stopped':'متوقف','Unknown':'غير معروف','Synchronized':'متزامن','Not reported':'غير متاح','Ready':'جاهز'};
  tag.textContent=keys[key]+' · '+(ar()&&tr[val]||val);row.append(tag)
 }
}
setInterval(()=>{for(const el of document.querySelectorAll('.kgw-monitor-state'))if(el.parentElement.getClientRects().length)compactStatus(el);},900);

// The isolated Windows PQ host does not implement indexing or peer discovery.
function applyPqControls() {
 const index=document.getElementById('node-testnet14-utxoIndex');
 if(index instanceof HTMLInputElement) {
   if(index.checked) {
     index.checked=false;
     index.dispatchEvent(new Event('change',{bubbles:true}));
   }
   index.disabled=true;
   index.title=t('Unavailable for the isolated TN14 node','غير متاح لعقدة TN14 المعزولة');
 }
 const policy=document.querySelector('[data-node-network-enabled="testnet14"]')?.closest('section')?.querySelector('div:first-child > span:last-child');
 if(policy) {
   const note=t('TN14 is local only. Peer connections, UTXO indexing, bridge and mining are unavailable.','شبكة TN14 محلية فقط. الاتصال بالنظراء وفهرسة UTXO والجسر والتعدين غير متاحة.');
   if(policy.textContent!==note) policy.textContent=note;
 }
}
const pqPanelObserver=new MutationObserver(applyPqControls);
pqPanelObserver.observe(document.body,{childList:true,subtree:true});
document.addEventListener('click',event=>{
 if(event.target.closest?.('[data-net="testnet14"][data-node-action]')) applyPqControls();
},true);
applyPqControls();
