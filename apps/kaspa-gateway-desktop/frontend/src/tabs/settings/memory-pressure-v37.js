// J09-M02: presentation only; evidence validation and polling are Rust-owned.
import init, {
 memoryPressureValidateSnapshot,
 memoryPressureValidateOwners,
 memoryPressureInstall
} from "../../../generated/kgw_frontend_wasm/kgw_frontend_wasm.js";
const PANEL='[data-settings-panel="performance-settings"]';
const GIB=1024**3;
const words={
 title:['System memory','ذاكرة الجهاز'],physical:['Available physical RAM','ذاكرة RAM المتاحة'],
 commit:['Committed memory','الذاكرة الملتزم بها'],headroom:['Commit headroom','احتياطي الذاكرة الافتراضية'],
 normal:['Normal','طبيعية'],warning:['Warning','تحذير'],critical:['Critical','حرجة'],
 unavailable:['Memory readings unavailable','قراءات الذاكرة غير متاحة'],
 waiting:['Reading memory…','جارٍ قراءة الذاكرة…'],
 hold:['New heavy workloads held','الأحمال الثقيلة الجديدة معلّقة'],
 allHold:['New local runtime starts held','بدء مكونات محلية جديدة معلّق'],
 allowed:['Memory preflight currently clear','فحص الذاكرة الحالي سليم'],
 info:['Physical RAM and Windows commit are separate. Existing runtimes are not stopped by this guard.','ذاكرة RAM وحد الذاكرة الملتزم بها في Windows قياسان مختلفان. لا توقف الحماية أي مكوّن يعمل بالفعل.'],
 updated:['Sample time','وقت القياس'],
 ownersTitle:['Process memory','ذاكرة عمليات البرنامج'],ownersNote:['Desktop and locally owned workers only. External nodes and Windows service processes are not included.','الواجهة والمكونات التي يملكها البرنامج فقط. لا تشمل العقد الخارجية أو عمليات خدمات Windows.'],
 ownersNone:['No locally owned node or bridge','لا توجد عقدة أو جسر مملوك للواجهة'],ownersMeasured:['Locally owned workers measured','تم قياس المكونات المملوكة محليًا'],ownersBusy:['Worker readings temporarily unavailable','قراءات المكونات غير متاحة مؤقتًا'],
 ownerDesktop:['Desktop','الواجهة'],ownerNode:['Node','عقدة'],ownerBridge:['Bridge','جسر'],ownerPhysical:['RAM','RAM'],ownerPrivate:['Private commit','ذاكرة خاصة']};
const t=k=>words[k][document.documentElement.lang.toLowerCase().split('-')[0]==='ar'?1:0];
const by=id=>document.getElementById('kgw-memory-'+id);
const write=(id,value)=>{const e=by(id);if(e&&e.textContent!==value)e.textContent=value;};
function mount(){
 const p=document.querySelector(PANEL);if(!p)return;
 if(by('card'))return;
 const f=document.createElement('fieldset');f.id='kgw-memory-card';f.className='settings-group';f.dataset.kgwNoI18n='true';
 const legend=document.createElement('legend');legend.id='kgw-memory-title';f.append(legend);
 for(const key of ['physical','commit','headroom','updated']){
  const row=document.createElement('div');row.className='perf-row';
  const label=document.createElement('span');label.id='kgw-memory-'+key+'-label';
  const val=document.createElement('strong');val.id='kgw-memory-'+key;val.dir='ltr';val.textContent='—';
  row.append(label,val);f.append(row);
 }
 const status=document.createElement('p');status.id='kgw-memory-status';status.setAttribute('role','status');f.append(status);
 const info=document.createElement('p');info.id='kgw-memory-info';info.className='kgw-settings-info';f.append(info);
 const heading=document.createElement('h4');heading.id='kgw-memory-owners-title';f.append(heading);
 const note=document.createElement('p');note.id='kgw-memory-owners-note';note.className='kgw-settings-info';f.append(note);
 const state=document.createElement('p');state.id='kgw-memory-owners-state';f.append(state);
 const rows=document.createElement('div');rows.id='kgw-memory-owners-rows';f.append(rows);
 p.prepend(f);render(null,'waiting');
}
export function validSnapshot(r,now=Date.now()){
 return memoryPressureValidateSnapshot(r,now);
}
const gib=n=>(n/GIB).toFixed(2)+' GiB';
export function validOwnerMemory(v){
 return memoryPressureValidateOwners(v);
}
function renderOwners(v){
 write('owners-title',t('ownersTitle'));write('owners-note',t('ownersNote'));
 const root=by('owners-rows');if(!root)return;
 const valid=validOwnerMemory(v);
 let state=valid?(v.registry==='available'?(v.rows.length===1?t('ownersNone'):t('ownersMeasured')):t('ownersBusy')):t('unavailable');
 write('owners-state',state);
 const sig=JSON.stringify([document.documentElement.lang,valid?v.rows:null]);
 if(root.dataset.snapshot===sig)return;root.dataset.snapshot=sig;root.replaceChildren();
 if(!valid)return;
 const names={mainnet:'Mainnet',testnet10:'Testnet 10',testnet13:'Testnet 13',testnet14:'Testnet 14'};
 for(const r of v.rows){
  const row=document.createElement('div');row.className='perf-row';
  const label=document.createElement('span');label.textContent=(r.role==='desktop'?t('ownerDesktop'):t(r.role==='node'?'ownerNode':'ownerBridge')+' — '+names[r.network])+' · PID '+r.pid;
  const val=document.createElement('strong');val.textContent=r.status==='available'?t('ownerPhysical')+' '+gib(r.working_set_bytes)+' · '+t('ownerPrivate')+' '+gib(r.private_bytes):t('unavailable');
  row.append(label,val);root.append(row);
 }
}

function render(r,reason='unavailable'){
 write('title',t('title'));write('info',t('info'));
 renderOwners(validSnapshot(r)?r.owned_memory:null);
 for(const key of ['physical','commit','headroom','updated'])write(key+'-label',t(key));
 if(!validSnapshot(r)){for(const k of ['physical','commit','headroom','updated'])write(k,'—');write('status',t(reason));if(by('card'))by('card').dataset.memoryPressure='unknown';return;}
 write('physical',gib(r.physical_available_bytes)+' / '+gib(r.physical_total_bytes));
 write('commit',gib(r.commit_charge_bytes)+' / '+gib(r.commit_limit_bytes)+' ('+(r.commit_used_permille/10).toFixed(1)+'%)');
 write('headroom',gib(r.commit_headroom_bytes));
 write('updated',new Date(r.sampled_ms).toLocaleTimeString('en-GB',{hour12:false}));
 write('status',t(r.pressure)+' — '+t(!r.light_start_allowed?'allHold':!r.heavy_start_allowed?'hold':'allowed'));
 by('card').dataset.memoryPressure=r.pressure;
}
const visible=()=>{const e=by('card');return Boolean(e&&e.getClientRects().length>0&&getComputedStyle(e).visibility!=='hidden');};
if(typeof document!=='undefined'){
 await init();
 memoryPressureInstall(mount,visible,render);
}
