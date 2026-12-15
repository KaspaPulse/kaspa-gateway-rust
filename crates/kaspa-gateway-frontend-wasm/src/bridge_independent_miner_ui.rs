//! V32 manual independent Testnet10 controls. No automatic mining or
//! persisted opt-in. Native worker status is authoritative; an admission
//! never changes a displayed device state.
use js_sys::{Array,Function,JSON,Object,Reflect};
use std::cell::{Cell,RefCell};
use wasm_bindgen::{JsCast,closure::Closure,prelude::*};
use wasm_bindgen_futures::spawn_local;
const FRESH_MS:f64=2500.0;
const PREFIX:&str="kgw-independent-tn10-";
#[derive(Clone,Debug,PartialEq,Eq)]
struct Scope{pid:u32,epoch:String}
#[derive(Clone)]
struct Device{id:String,last:String,requested:bool}
struct UiState{scope:Option<Scope>,devices:Vec<Device>,gate:bool,received:f64,busy:bool,polling:bool,generation:u64,last_sequence:u64}
impl Default for UiState{fn default()->Self{Self{scope:None,devices:vec![],gate:false,received:f64::NAN,busy:false,polling:false,generation:0,last_sequence:0}}}
impl UiState{
 fn forget_observation(&mut self){self.devices.clear();self.gate=false;self.received=f64::NAN;}
 fn revoke(&mut self){
  // Retain the last observed scope and sequence watermark across loss of
  // contact. Only a genuinely different owner can reset that watermark.
  self.busy=false;self.polling=false;self.forget_observation();
  self.generation=self.generation.wrapping_add(1);
 }
 fn accepts_frame(&self,scope:&Scope,generation:u64,sequence:u64)->bool{
  self.generation==generation&&self.scope.as_ref()==Some(scope)&&sequence>self.last_sequence
 }
 fn switch_scope(&mut self,scope:Scope)->bool{
  if self.scope.as_ref()==Some(&scope){return false;}
  self.scope=Some(scope);self.busy=false;self.polling=false;self.forget_observation();
  self.last_sequence=0;self.generation=self.generation.wrapping_add(1);true
 }
}
thread_local!{
 static UI:RefCell<UiState>=RefCell::new(UiState::default());
 // One reusable callback and one cancellable deadline; no per-poll closure leak.
 static EXPIRY_TIMER:Cell<Option<i32>>=const {Cell::new(None)};
 static EXPIRY_CALLBACK:Closure<dyn FnMut()>=Closure::wrap(Box::new(||{
  EXPIRY_TIMER.with(|t|t.set(None));
  if !expire_if_stale(){
   let received=UI.with(|c|c.borrow().received);
   if received.is_finite()&&!arm_expiry(received){invalidate_observation();}
  }
 }) as Box<dyn FnMut()>);
 static VISIBILITY_BOUND:Cell<bool>=const {Cell::new(false)};
}
fn prop(v:&JsValue,k:&str)->JsValue{Reflect::get(v,&JsValue::from_str(k)).unwrap_or(JsValue::UNDEFINED)}
fn set(v:&JsValue,k:&str,x:&JsValue){if !v.is_null()&&!v.is_undefined(){let _=Reflect::set(v,&JsValue::from_str(k),x);}}
fn text(v:&JsValue,k:&str)->String{prop(v,k).as_string().unwrap_or_default()}
fn document()->JsValue{prop(&js_sys::global().into(),"document")}
fn by_id(suffix:&str)->JsValue{
 let doc=document();let id=format!("{PREFIX}{suffix}");
 prop(&doc,"getElementById").dyn_into::<Function>().ok().and_then(|f|f.call1(&doc,&JsValue::from_str(&id)).ok()).unwrap_or(JsValue::UNDEFINED)
}
fn exists(v:&JsValue)->bool{!v.is_null()&&!v.is_undefined()}
fn label(id:&str,value:&str){set(&by_id(id),"textContent",&JsValue::from_str(value));}
fn disabled(id:&str,value:bool){set(&by_id(id),"disabled",&JsValue::from_bool(value));}
fn ar()->bool{text(&prop(&document(),"documentElement"),"lang").split(['-','_']).next()==Some("ar")}
fn tr<'a>(en:&'a str,arabic:&'a str)->&'a str{if ar(){arabic}else{en}}
fn localize(){
 for (id,en,arabic) in [
 ("title","Manual mining","التعدين اليدوي"),
 ("opt-label","Prepare controls on the next bridge start","تجهيز التحكم اليدوي عند تشغيل الجسر القادم"),
 ("hint","Select an external node and disable legacy mining. Start CPU or GPU separately in its tab.","اختر عقدة خارجية وعطّل التعدين القديم. شغّل المعالج أو البطاقة من تبويبه بشكل مستقل."),
 ("cpu-start","Start CPU","تشغيل المعالج"),("cpu-stop","Stop CPU","إيقاف المعالج"),
 ("gpu-start","Start GPU","تشغيل كرت الشاشة"),("gpu-stop","Stop GPU","إيقاف كرت الشاشة"),
 ("stop-all","Stop all miners","إيقاف المعدّنين")
 ]{label(id,tr(en,arabic));}
}
pub(crate) fn markup()->String{
 r#"<div class="bridge-v7-card span2" id="kgw-independent-tn10-panel">
 <strong id="kgw-independent-tn10-title">Manual mining</strong>
 <label><input type="checkbox" id="kgw-independent-tn10-opt"><span id="kgw-independent-tn10-opt-label"> Prepare controls on the next bridge start</span></label>

 <p class="kgw-settings-info" id="kgw-independent-tn10-hint">Select an external node and disable legacy mining. Start CPU or GPU separately in its tab.</p>
 <p id="kgw-independent-tn10-status" role="status" aria-live="polite">No controlled bridge</p>
 <p id="kgw-independent-tn10-total">—</p>
 <button type="button" id="kgw-independent-tn10-stop-all" disabled>Stop all miners</button>
 <p id="kgw-independent-tn10-result" role="status" aria-live="polite"></p>
 </div>"#.into()
}
// The existing settings tab handler owns selection, focus and keyboard input.
// These are views of one rkstratum session. Choosing a tab has no side effects.
pub(crate) fn engine_panel(net: &str, engine: &str, legacy: &str) -> String {
    let id = format!("bridge-{net}-{engine}");
    let label = engine.to_ascii_uppercase();
    let prefs = if net == "testnet10" && engine == "cpu" {
        r#"<div id="tn10-cpu-options" class="tn10-cpu-options">
          <div class="tn10-cpu-options-row">
            <label for="kgw-independent-tn10-cpu-count" data-bridge-label="cpuCount">CPU threads</label>
            <input type="number" id="kgw-independent-tn10-cpu-count" min="1" max="256" step="1" inputmode="numeric" value="1" required dir="ltr" aria-describedby="tn10-cpu-range tn10-cpu-feedback">
            <span id="tn10-cpu-range"></span>
            <button type="button" id="tn10-cpu-save" data-bridge-label="cpuSave">Save CPU settings</button>
            <button type="button" id="tn10-cpu-connection" data-bridge-label="cpuConnection">Connection settings</button>
          </div>
          <div id="tn10-cpu-feedback" role="status" aria-live="polite"></div>
          <p class="kgw-settings-info" data-bridge-label="cpuNext"></p>
        </div>"#
    } else { "" };
    let controls = if net == "testnet14" { r#"<p role="status" data-bridge-label="tn14Miner"></p>"#.to_owned() } else if net == "testnet10" {
        format!(r#"
          <div class="kgw-engine-native">
            <span id="kgw-independent-tn10-{engine}-state" role="status">—</span>
            <button type="button" id="kgw-independent-tn10-{engine}-start" disabled>Start {label}</button>
            <button type="button" id="kgw-independent-tn10-{engine}-stop" disabled>Stop {label}</button>
            <div role="status" id="kgw-independent-tn10-{engine}-receipt"></div>
            <p id="kgw-independent-tn10-{engine}-hint" class="kgw-settings-info" data-bridge-label="manualHint"></p>
          </div>
          <div class="kgw-engine-auth">
            <div id="{id}-devices" class="bridge-engine-grid"></div>
            <p role="status" data-bridge-label="missingDevice"></p>
          </div>"#)
    } else if engine == "cpu" {
        format!(r#"<p data-bridge-label="tn13Cpu"></p><div class="bridge-v7-grid">{legacy}</div>"#)
    } else {
        r#"<p data-bridge-label="tn13Gpu"></p>"#.to_owned()
    };
    let log = if net == "testnet14" { r#"<p data-bridge-label="tn14Log"></p>"#.to_owned() } else if net == "testnet10" {
        format!(r#"<div id="{id}-source" role="status" data-bridge-label="noLogs"></div>
          <pre id="{id}-raw" tabindex="0" dir="ltr" aria-labelledby="{id}-raw-tab"></pre>"#)
    } else {
        r#"<p data-bridge-label="tn13Log"></p>"#.to_owned()
    };
    format!(r#"<div class="kgw-engine" data-bridge-engine="{engine}" data-settings-tab-group>
        <div class="kgw-settings-subtabs" role="tablist" aria-label="{label}">
          <button type="button" role="tab" id="{id}-controls-tab" data-settings-tab="{engine}-controls" aria-controls="{id}-controls-panel" aria-selected="true" tabindex="0" data-bridge-label="settings">Settings</button>
          <button type="button" role="tab" id="{id}-raw-tab" data-settings-tab="{engine}-raw" aria-controls="{id}-raw-panel" aria-selected="false" tabindex="-1" data-bridge-label="rawLog">Live raw log</button>
        </div>
        <section role="tabpanel" id="{id}-controls-panel" data-settings-panel="{engine}-controls" aria-labelledby="{id}-controls-tab">{prefs}{controls}</section>
        <section role="tabpanel" id="{id}-raw-panel" data-settings-panel="{engine}-raw" aria-labelledby="{id}-raw-tab" hidden>{log}</section>
      </div>"#)
}
pub(crate) fn opted_in(net:&str)->bool{net=="testnet10"&&prop(&by_id("opt"),"checked").as_bool()==Some(true)}
// The normal bridge settings owner already persists the reward address.
// The independent session opt-in remains transient and native admission is
// unchanged. A running owner is never reconfigured by edits to this field.
pub(crate) fn reward_address()->String{
    crate::bridge_frontend_helpers::bridge_value("testnet10".to_owned(),"internalCpuMinerAddress".to_owned())
}
fn canonical_epoch(v:&str)->bool{v.parse::<u64>().is_ok_and(|n|n>0&&n.to_string()==v)}
// Use the WebView's monotonic clock, never wall-clock time. If it is
// unavailable, the observation cannot authorize a request.
fn monotonic_now()->f64{
 let clock=prop(&js_sys::global().into(),"performance");
 prop(&clock,"now").dyn_into::<Function>().ok()
  .and_then(|f|f.call0(&clock).ok()).and_then(|v|v.as_f64()).unwrap_or(f64::NAN)
}
fn fresh(now:f64,received:f64)->bool{now.is_finite()&&received.is_finite()&&received>=0.0&&now>=received&&now-received<=FRESH_MS}
pub(crate) fn observation_stamp()->(u64,f64){(UI.with(|c|c.borrow().generation),monotonic_now())}
fn cancel_expiry(){
 let id=EXPIRY_TIMER.with(|t|t.take());
 if let Some(id)=id{
  let win:JsValue=js_sys::global().into();
  if let Ok(f)=prop(&win,"clearTimeout").dyn_into::<Function>(){let _=f.call1(&win,&JsValue::from_f64(id as f64));}
 }
}
fn arm_expiry(received:f64)->bool{
 cancel_expiry();
 let now=monotonic_now();
 if !fresh(now,received){return false;}
 let delay=(FRESH_MS-(now-received)).ceil()+1.0;
 let win:JsValue=js_sys::global().into();
 let Ok(f)=prop(&win,"setTimeout").dyn_into::<Function>()else{return false;};
 let id=EXPIRY_CALLBACK.with(|cb|f.call2(&win,cb.as_ref(),&JsValue::from_f64(delay)).ok().and_then(|v|v.as_f64()));
 let Some(id)=id.filter(|n|n.is_finite()&&*n>=0.0&&*n<=i32::MAX as f64&&n.fract()==0.0)else{return false;};
 EXPIRY_TIMER.with(|t|t.set(Some(id as i32)));true
}
fn invalidate_observation(){
 cancel_expiry();UI.with(|c|c.borrow_mut().forget_observation());
 if exists(&by_id("panel")){unavailable();}
}
fn expire_if_stale()->bool{
 let expired=UI.with(|c|{let s=c.borrow();s.received.is_finite()&&!fresh(monotonic_now(),s.received)});
 if expired{invalidate_observation();}
 expired
}
fn operation(device:&Device,start:bool,gate:bool)->Option<String>{
 if start {return (gate&&!device.requested&&device.last=="stopped").then(||format!("enable {}",device.id));}
 if device.last=="stop_failed"{return Some(format!("retry-stop {}",device.id));}
 (device.requested||matches!(device.last.as_str(),"running"|"starting"|"stop_required")).then(||format!("disable {}",device.id))
}
fn engine_id(id:&str,backend:&str)->Option<String>{
 if id=="cpu"&&backend=="cpu"{return Some(id.into());}
 let gpu=id.strip_prefix("gpu:")?;
 (backend=="gpu"&&gpu.starts_with("GPU-")&&gpu.len()>4&&gpu.len()<=64&&gpu.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-')).then(||gpu.into())
}
fn payload(scope:&Scope)->Object{let p=Object::new();set(p.as_ref(),"workerPid",&JsValue::from_f64(scope.pid as f64));set(p.as_ref(),"bridgeEpoch",&JsValue::from_str(&scope.epoch));p}
fn managed_diagnostic(code:&str)->&'static str{
 match code{
  "safety_closed"=>tr("Mining safety conditions not met; check connection and synchronization. Control session closed.","شروط أمان التعدين غير متحققة؛ تحقق من الاتصال والمزامنة. أُغلقت جلسة التحكم."),
  "invalid_limits"=>tr("Invalid operating limits; check device settings. Control session closed.","حدود التشغيل غير صالحة؛ راجع إعدادات الجهاز. أُغلقت جلسة التحكم."),
  "owner_changed"|"session_closed"|"request_out_of_order"=>tr("Control session not current; refresh bridge status before taking action.","جلسة التحكم غير محدثة؛ حدّث حالة الجسر قبل اتخاذ إجراء."),
  "busy"|"transition_pending"|"fault_ack_required"=>tr("Engine cannot accept this action; verify its status and stop confirmation.","المحرك لا يقبل هذا الإجراء؛ تحقق من حالته وتأكيد الإيقاف."),
  "request_expired"=>tr("Request expired; verify engine status before a new action.","انتهت صلاحية الطلب؛ تحقق من حالة المحرك قبل أي إجراء جديد."),
  "device_unavailable"|"device_unsupported"|"network_unsupported"=>tr("Device or network is not qualified for this action; check settings.","الجهاز أو الشبكة غير مؤهل لهذا الإجراء؛ راجع الإعدادات."),
  "invalid_request"=>tr("Invalid request; review settings and bridge status.","الطلب غير صالح؛ راجع الإعدادات وحالة الجسر."),
  _=>tr("Request not confirmed. Check bridge status and logs before another action.","لم يُؤكد الطلب. تحقق من حالة الجسر والسجل قبل أي إجراء آخر."),
 }
}
fn result_text(s:&str){label("result",s);}
fn thread_limit(max:u16){
 let el=by_id("cpu-count");
 if exists(&el)&&text(&el,"kgwMode")!="scoped"&&text(&el,"max")!=max.to_string(){
  set(&el,"max",&JsValue::from_str(&max.to_string()));
 }
}
fn unavailable(){
 thread_limit(256);
 for engine in ["cpu","gpu"]{
  set(&by_id(&format!("{engine}-hint")),"hidden",&JsValue::FALSE);
  label(&format!("{engine}-receipt"),"");
 }
 for id in ["cpu-start","cpu-stop","gpu-start","gpu-stop","stop-all"]{disabled(id,true);}
 for id in ["cpu-state","gpu-state","total"]{label(id,"—");}
 label("status",tr("No current controlled bridge observation","لا توجد قراءة حديثة من الجسر المتحكم به"));
}
pub(crate) fn clear(){
 cancel_expiry();UI.with(|c|c.borrow_mut().revoke());
 // Keep the last action diagnostic visible when contact is lost. A new
 // owner scope clears it explicitly; an admission is never a live metric.
 if exists(&by_id("panel")){unavailable();}
}
fn rate(v:&JsValue)->String{
 match v.as_f64().filter(|n|n.is_finite()&&*n>=0.0){Some(n) if n>=1_000_000.0=>format!("{:.2} MH/s",n/1_000_000.0),Some(n) if n>=1000.0=>format!("{:.2} kH/s",n/1000.0),Some(n)=>format!("{n:.2} H/s"),None=>tr("Not reported","غير متاح").to_owned()}
}
fn state_name(s:&str)->&str{match s{"stopped"=>tr("Stopped","متوقف"),"starting"=>tr("Starting","جارٍ التشغيل"),"running"=>tr("Running","يعمل"),"stop_required"=>tr("Stop required","يتطلب الإيقاف"),"stopping"=>tr("Stopping","جارٍ الإيقاف"),"faulted"=>tr("Faulted","خلل"),"stop_failed"=>tr("Stop unconfirmed","الإيقاف غير مؤكد"),_=>tr("Unknown","غير معروف")}}
fn apply_view(scope:&Scope,view:JsValue,received:f64,generation:u64)->bool{
 let f=prop(&view,"frame");
 let sequence=text(&f,"sequence").parse::<u64>().ok().filter(|n|*n>0);
 let validated=crate::settings_runtime::checked_runtime_device_status_frame(view.clone(),"testnet10".into(),scope.pid,scope.epoch.clone(),"en".into()).is_some();
 if sequence.is_none()||!validated||prop(&f,"sessionOpen").as_bool()!=Some(true){return false;}
 let devices=prop(&f,"devices");if !Array::is_array(&devices){return false;}
 let mut rows=Vec::new();let mut counts=None;
 for d in Array::from(&devices).iter(){
  let Some(id)=engine_id(&text(&d,"deviceId"),&text(&d,"backend")) else{return false;};
  if id=="cpu"{
   let count=|key:&str|prop(&d,key).as_f64().filter(|v|v.fract()==0.0&&(1.0..=256.0).contains(v)).map(|v|v as u16);
   counts=count("threads").zip(count("maxThreads")).filter(|(n,m)|n<=m);
  }
  let last=text(&d,"lastState");let requested=prop(&d,"requested").as_bool().unwrap_or(false);
  let live=prop(&d,"live");
  let rate_text=if last=="running"&&requested{
   let measured=prop(&live,"hashrateHs");
   if measured.as_f64()==Some(0.0){format!("{} · {}",rate(&measured),tr("No hashes in the measurement window","لا توجد تجزئات في نافذة القياس"))}
   else{rate(&measured)}
  }else{tr("Not reported","غير متاح").to_owned()};
  rows.push((Device{id,last,requested},rate_text));
 }
 if rows.len()>2||rows.iter().filter(|(d,_)|d.id=="cpu").count()!=1||rows.iter().filter(|(d,_)|d.id!="cpu").count()>1{return false;}
 let gate=prop(&f,"measurementsCurrent").as_bool()==Some(true);
 let current=UI.with(|c|{let mut s=c.borrow_mut();let seq=sequence.unwrap_or(0);if !s.accepts_frame(scope,generation,seq){return false;}s.last_sequence=seq;s.gate=gate;s.received=received;s.devices=rows.iter().map(|(d,_)|d.clone()).collect();true});
 if !current{return false;}
 if !arm_expiry(received){invalidate_observation();return false;}
 localize();
 thread_limit(counts.map(|(_,m)|m).unwrap_or(256));
 label("cpu-state",tr("Not reported","غير متاح"));
 label("gpu-state",tr("No supported GPU reported","لم تُبلّغ الجلسة عن بطاقة مدعومة"));
 for id in ["cpu-start","cpu-stop","gpu-start","gpu-stop"]{disabled(id,true);}
 for(d,r)in rows{let kind=if d.id=="cpu"{"cpu"}else{"gpu"};
  let extra=if kind=="cpu"&&d.last=="running"{counts.map(|(n,m)|format!(" | {n}/{m} {}",tr("threads","خيوط"))).unwrap_or_default()}else{String::new()};
  let state=if !d.requested&&matches!(d.last.as_str(),"running"|"starting"){
   tr("Stop requested; exit not confirmed","طُلب الإيقاف؛ لم يتأكد الانتهاء")
  }else{state_name(&d.last)};
  label(&format!("{kind}-state"),&format!("{state} | {r}{extra}"));
  set(&by_id(&format!("{kind}-hint")),"hidden",&JsValue::from_bool(gate));
  if d.last=="running"||d.last=="faulted"{label(&format!("{kind}-receipt"),"");}
  disabled(&format!("{kind}-start"),operation(&d,true,gate).is_none()||(kind=="cpu"&&counts.is_none()));disabled(&format!("{kind}-stop"),operation(&d,false,gate).is_none());}
 disabled("stop-all",false);
 label("total",&format!("{}: {}",tr("Combined hashrate","إجمالي سرعة التعدين"),rate(&prop(&view,"combinedLiveHashrateHs"))));
 label("status",if gate{tr("Owner ready • manual control","المالك جاهز • تحكم يدوي")}else{tr("Start blocked • check connection, synchronization and control session","التشغيل ممنوع • تحقق من الاتصال والمزامنة وجلسة التحكم")});
 true
}
/// Called by the existing bridge status poll. The deadline covers both the
/// owner lookup and device status request. The timer only invalidates UI.
pub(crate) async fn refresh(pid:u32,epoch:String,channel:bool,stamp:(u64,f64)){
 if !exists(&by_id("panel")){clear();return;}
 expire_if_stale();localize();
 if !UI.with(|c|c.borrow().generation==stamp.0){return;}
 if !channel||pid==0||!canonical_epoch(&epoch){clear();return;}
 if !fresh(monotonic_now(),stamp.1){invalidate_observation();return;}
 let scope=Scope{pid,epoch};
 let changed=UI.with(|c|c.borrow_mut().switch_scope(scope.clone()));
 if changed{cancel_expiry();unavailable();result_text("");}
 let generation=UI.with(|c|{let mut s=c.borrow_mut();
  if s.busy||s.polling{return None;}s.polling=true;Some(s.generation)});
 let Some(generation)=generation else{return;};
 let started=stamp.1;
 let raw=crate::bridge_start_trace::bridge_invoke_runtime_command("kgw_independent_miner_status_v1".into(),payload(&scope).into()).await;
 let still_current=UI.with(|c|{let mut s=c.borrow_mut();if s.generation!=generation||s.scope.as_ref()!=Some(&scope){return false;}s.polling=false;true});
 if !still_current{return;}
 let valid=raw.ok().and_then(|v|v.as_string()).and_then(|v|JSON::parse(&v).ok()).filter(|_|fresh(monotonic_now(),started)).is_some_and(|v|apply_view(&scope,v,started,generation));
 if !valid{invalidate_observation();}
}
fn cpu_command(raw:&str,limit:u16)->Option<String>{
 let n=raw.parse::<u16>().ok()?;
 (n>0 && n<=limit.min(256) && n.to_string()==raw).then(||format!("start-cpu {n}"))
}
fn click(kind:&str,start:bool){
 expire_if_stale();
 let receipt=format!("{kind}-receipt");
 let cpu_op=if kind=="cpu" && start {
  let el=by_id("cpu-count");
  let Some(op)=cpu_command(&text(&el,"value"),text(&el,"max").parse().unwrap_or(0)) else{
   label(&receipt,tr("Choose a valid thread count.","اختر عدد خيوط صالحًا."));return;
  };
  Some(op)
 }else{None};
 let request=UI.with(|c|{let mut s=c.borrow_mut();if s.busy||!fresh(monotonic_now(),s.received){return None;}let scope=s.scope.clone()?;
 let op=if kind=="all"{"stop-all".to_owned()}else{let d=s.devices.iter().find(|d|(d.id=="cpu")== (kind=="cpu"))?;let base=operation(d,start,s.gate)?;cpu_op.unwrap_or(base)};
 s.busy=true;s.polling=false;s.generation=s.generation.wrapping_add(1);s.received=f64::NAN;s.devices.clear();s.gate=false;Some((scope,op,s.generation))});
 let Some((scope,op,generation))=request else{label(&receipt,tr("Waiting for a fresh bridge status. Try again.","انتظر تحديث حالة الجسر ثم أعد المحاولة."));return;};
 cancel_expiry();unavailable();
 let pending=tr("Sending request…","جارٍ إرسال الطلب…");result_text(pending);label(&receipt,pending);
 spawn_local(async move{
 let p=payload(&scope);set(p.as_ref(),"operation",&JsValue::from_str(&op));
 let raw=crate::bridge_start_trace::bridge_invoke_runtime_command("kgw_independent_miner_request_v1".into(),p.into()).await;
 let current=UI.with(|c|{let mut s=c.borrow_mut();if s.generation!=generation||s.scope.as_ref()!=Some(&scope){return false;}s.busy=false;true});
 if !current{return;}
 let reply=raw.ok().and_then(|v|v.as_string()).and_then(|v|JSON::parse(&v).ok());
 let admitted=reply.as_ref().is_some_and(|v|prop(v,"admitted").as_bool()==Some(true)&&prop(v,"executionVerified").as_bool()==Some(false));
 let code=reply.as_ref().filter(|v|prop(v,"admitted").as_bool()==Some(false)&&prop(v,"executionVerified").as_bool()==Some(false))
  .map(|v|text(v,"errorCode")).unwrap_or_default();
 let msg=if admitted{tr("Request admitted; awaiting actual device status.","قُبل الطلب؛ بانتظار الحالة الفعلية للجهاز.")}else{managed_diagnostic(&code)};
 result_text(msg);label(&receipt,msg);
 // The next existing owner poll must re-attest scope. An action receipt
 // cannot itself renew an owner observation or start another status request.
 });
}
pub(crate) fn install(){
 if !exists(&by_id("panel")){return;}
 clear();localize();
 // Timers may be delayed while a WebView is hidden. Recheck at visibility
 // change too, without requesting any native work.
 VISIBILITY_BOUND.with(|bound|{
  if bound.get(){return;}
  let doc=document();
  let cb=Closure::wrap(Box::new(||{expire_if_stale();}) as Box<dyn FnMut()>);
  if let Ok(f)=prop(&doc,"addEventListener").dyn_into::<Function>(){
   if f.call2(&doc,&JsValue::from_str("visibilitychange"),cb.as_ref()).is_ok(){bound.set(true);cb.forget();}
  }
 });
 for(id,kind,start)in[("cpu-start","cpu",true),("cpu-stop","cpu",false),("gpu-start","gpu",true),("gpu-stop","gpu",false),("stop-all","all",false)]{
  let el=by_id(id);let cb=Closure::wrap(Box::new(move||click(kind,start)) as Box<dyn FnMut()>);set(&el,"onclick",cb.as_ref());cb.forget();
 }
}
#[cfg(test)]
mod tests{
 use super::*;
 #[test]fn tn10_count_validation(){
  for n in ["0","01","2.0","-1","+1","257","8",""]{assert_eq!(cpu_command(n,7),None);}
  assert_eq!(cpu_command("7",7).as_deref(),Some("start-cpu 7"));
  assert_eq!(cpu_command("257",512),None);
 }
 #[test]fn cpu_preferences_belong_to_tn10_cpu_only(){
  for net in ["testnet10","testnet13","testnet14"]{for kind in ["cpu","gpu"]{
   let panel=engine_panel(net,kind,"");
   assert_eq!(panel.matches("id=\"kgw-independent-tn10-cpu-count\"").count(),usize::from(net=="testnet10"&&kind=="cpu"));
  }}
 }
 #[test]fn explicit_action_policy(){let mut d=Device{id:"cpu".into(),last:"stopped".into(),requested:false};assert_eq!(operation(&d,true,true).as_deref(),Some("enable cpu"));assert!(operation(&d,true,false).is_none());assert!(operation(&d,false,true).is_none());d.last="running".into();d.requested=true;assert!(operation(&d,true,true).is_none());assert_eq!(operation(&d,false,false).as_deref(),Some("disable cpu"));d.last="stop_failed".into();assert_eq!(operation(&d,false,false).as_deref(),Some("retry-stop cpu"));}
 #[test]fn current_identity_and_freshness(){assert!(canonical_epoch("9007199254740993"));assert!(!canonical_epoch("01"));assert!(!canonical_epoch("0"));assert!(fresh(2500.0,0.0));assert!(!fresh(2500.1,0.0));assert!(!fresh(0.0,1.0));assert!(!fresh(f64::NAN,0.0));}
 #[test]fn stale_observation_never_resets_scope_sequence_watermark(){
  let mut s=UiState::default();
  let scope=Scope{pid:42,epoch:"1".into()};
  assert!(s.switch_scope(scope.clone()));
  let generation=s.generation;
  s.last_sequence=9;s.received=100.0;s.gate=true;
  s.forget_observation();
  assert_eq!(s.last_sequence,9);assert!(!s.gate);assert!(s.received.is_nan());
  assert!(!s.accepts_frame(&scope,generation,9));
  assert!(s.accepts_frame(&scope,generation,10));
  s.revoke();
  assert!(!s.accepts_frame(&scope,generation,10));
  assert!(!s.switch_scope(scope.clone()));
  assert!(!s.accepts_frame(&scope,s.generation,9));
  let replacement=Scope{pid:43,epoch:"2".into()};
  assert!(s.switch_scope(replacement.clone()));
  assert!(!s.accepts_frame(&scope,s.generation,10));
  assert!(s.accepts_frame(&replacement,s.generation,1));
 }
 #[test]fn exact_device_names(){assert_eq!(engine_id("cpu","cpu").as_deref(),Some("cpu"));assert_eq!(engine_id("gpu:GPU-abc","gpu").as_deref(),Some("GPU-abc"));assert!(engine_id("gpu:GPU-abc x","gpu").is_none());assert!(engine_id("gpu:GPU-abc","cpu").is_none());}
}
