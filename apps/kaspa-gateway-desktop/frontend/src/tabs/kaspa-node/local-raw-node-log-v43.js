// Display only the exact contents of explicitly attached LOCAL node log files.
// No remote transport, miner activation, fabricated status lines, or HTML rendering.
import init, {localRawLogValidateNode,localRawLogInstall,localRawLogRead,localRawLogInvalidate,localRawLogFresh} from "../../../generated/kgw_frontend_wasm/kgw_frontend_wasm.js";
const nets=['mainnet','testnet10'];
const state=new Map(),absent=new Set();
const fresh=s=>s.received!==null&&localRawLogFresh(s.updated,performance.now());
let watchedPanel=null,panelObserver=null;
const lang=()=>document.documentElement.lang.toLowerCase().split('-')[0]==='ar';
const tr=(en,ar)=>lang()?ar:en;
const visible=p=>p&&document.visibilityState==='visible'&&!p.hidden&&p.getClientRects().length>0&&getComputedStyle(p).visibility!=='hidden';
const byNet=net=>document.querySelector('[data-node-inner-panel="log"][data-net="'+net+'"]');

export function validLocalRawSnapshot(r,net,stream){
 return localRawLogValidateNode(r,net,stream);
}
function set(el,text){if(el.textContent!==text)el.textContent=text;}
function stylesheet(){
 if(document.getElementById('kgw-local-raw-style'))return;
 const style=document.createElement('style');style.id='kgw-local-raw-style';
 style.textContent='[data-kgw-local-raw-attached="true"] > .kgw-monitor-state,[data-kgw-local-raw-attached="true"] > .node-v6-log-toolbar,[data-kgw-local-raw-attached="true"] > .node-v6-log-empty,[data-kgw-local-raw-attached="true"] > .node-v6-log{display:none!important}.kgw-local-raw-tools{display:flex;align-items:center;flex-wrap:wrap;gap:8px;margin-bottom:8px}.kgw-local-raw-tools [role="status"]{flex:1;min-width:180px}.kgw-local-raw-output{white-space:pre!important;overflow:auto!important;direction:ltr;text-align:left;max-width:100%;min-height:220px;max-height:55vh}';
 document.head.append(style);
}
function mount(net,panel){
 let s=state.get(net);
 if(s?.panel===panel&&s.section.isConnected)return s;
 stylesheet();
 const initialStream=s?.stream??'stdout';
 const section=document.createElement('section');section.dataset.kgwNoI18n='true';
 section.id='kgw-local-node-raw-'+net;
 const tools=document.createElement('div');tools.className='node-v6-log-toolbar kgw-local-raw-tools';
 const status=document.createElement('span');status.setAttribute('role','status');
 const select=document.createElement('select');select.id='kgw-local-raw-stream-'+net;select.setAttribute('aria-label','Raw stream');
 for(const key of ['stdout','stderr']){const opt=document.createElement('option');opt.value=key;opt.textContent=key;select.append(opt);}
 select.value=initialStream;
 const copy=document.createElement('button');copy.type='button';copy.disabled=true;
 const auto=document.createElement('label'),check=document.createElement('input'),autoText=document.createElement('span');
 check.type='checkbox';check.checked=true;auto.append(check,autoText);
 const pre=document.createElement('pre');pre.id='kgw-local-raw-output-'+net;pre.className='node-v6-log kgw-local-raw-output';pre.dir='ltr';pre.setAttribute('aria-label','Raw local node log');pre.tabIndex=0;
 tools.append(status,select,copy,auto);section.append(tools,pre);panel.append(section);
 panel.dataset.kgwLocalRawAttached='true';
 s={panel,section,status,select,copy,check,autoText,pre,stream:initialStream,received:null,updated:0,generation:0,copyEpoch:0};
 state.set(net,s);
 select.addEventListener('change',()=>{s.generation++;s.copyEpoch++;s.stream=select.value;s.received=null;s.updated=0;set(pre,'');copy.disabled=true;status.title='';set(status,tr('Reading local file…','جارٍ قراءة الملف المحلي…'));void tick();});
 copy.addEventListener('click',async()=>{
  if(copy.disabled||!visible(panel))return;
  if(!fresh(s)){render(s,null);return;}
  const epoch=++s.copyEpoch,text=pre.textContent??'';
  const current=()=>state.get(net)===s&&visible(panel)&&fresh(s)&&!copy.disabled&&s.copyEpoch===epoch&&pre.textContent===text;
  try{await navigator.clipboard.writeText(text);if(current())set(copy,tr('Copied','تم النسخ'));}
  catch{if(current())set(copy,tr('Copy unavailable','تعذر النسخ'));}
 });
 return s;
}
function render(s,r,observedAt=0){
 set(s.copy,tr('Copy Log','نسخ السجل'));set(s.autoText,tr('Auto-scroll','تمرير تلقائي'));
 if(!r||!r.available||!localRawLogFresh(observedAt,performance.now())){
  s.copyEpoch++;s.received=null;s.updated=0;set(s.pre,'');s.copy.disabled=true;
  set(s.status,tr('Local raw source unavailable','مصدر السجل المحلي غير متاح'));
  s.status.title=r?.reason??'';return;
 }
 s.status.title='';set(s.status,tr('Local node (read-only) · PID ','عقدة محلية (قراءة فقط) · PID ')+r.pid+' · '+r.stream);
 const changed=s.pre.textContent!==r.text;
 if(changed||s.received?.pid!==r.pid)s.copyEpoch++;
 set(s.pre,r.text);
 if(changed&&s.check.checked)s.pre.scrollTop=s.pre.scrollHeight;
 s.received=r;s.updated=observedAt;s.copy.disabled=!r.text;
}
// Observe only the selected log panel and its ancestors. A hide/show ABA
// invalidates an outstanding read even if it is visible again at settlement.
function watchPanel(panel){
 if(watchedPanel===panel)return;
 const prior=watchedPanel;
 panelObserver?.disconnect();
 localRawLogInvalidate('node');
 watchedPanel=panel;
 for(const s of state.values())if(s.panel===prior)render(s,null);
 if(!panel)return;
 panelObserver=new MutationObserver(()=>{
  if(watchedPanel!==panel)return;
  localRawLogInvalidate('node');
  for(const s of state.values())if(s.panel===panel)render(s,null);
 });
 // Class/hidden/style changes on the selected surface can alter visibility.
 // No subtree-wide observer and no periodic extra IPC.
 for(let el=panel;el&&el!==document.documentElement;el=el.parentElement){
  panelObserver.observe(el,{attributes:true,attributeFilter:['hidden','class','style','aria-hidden']});
 }
}
// Only the request that still owns the exact panel and stream generation
// may render. A timeout never releases the in-flight slot before native
// completion; this prevents accumulation of blocking IPC tasks.
function tick(){
 const net=nets.find(n=>visible(byNet(n)));
 if(!net){watchPanel(null);return;}
 const panel=byNet(net);
 watchPanel(panel);
 if(absent.has(net))return;
 let s=state.get(net);
 if(s?.received&&!fresh(s))render(s,null);
 const stream=s?.stream??'stdout',generation=s?.generation??0,observedAt=performance.now();
 const requestState=s;
 const current=()=>panel.isConnected&&panel===byNet(net)&&visible(panel)&&
  state.get(net)===requestState&&(requestState?.generation??0)===generation&&
  (requestState?.stream??'stdout')===stream;
 localRawLogRead('node',net,stream,current,r=>{
  if(!r.configured){if(s)render(s,null);absent.add(net);return;}
  s=mount(net,panel);render(s,r,observedAt);
 },()=>{if(requestState)render(requestState,null);});
}
if(typeof document!=='undefined'){
 await init();
 localRawLogInstall('node',tick);
 document.addEventListener('visibilitychange',()=>{if(document.visibilityState!=='visible'){watchPanel(null);for(const s of state.values())render(s,null);}});
 window.addEventListener('kgw:language-applied',()=>{for(const s of state.values()){if(s.received)render(s,fresh(s)?s.received:null,s.updated);}});
}
