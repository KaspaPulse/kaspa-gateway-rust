//! Native UI-only WebView2 recovery. Browser handle and heartbeat supplement events.
#![cfg(windows)]
use std::{sync::{Arc,Mutex,OnceLock,atomic::{AtomicBool,AtomicU64,Ordering},mpsc},thread,time::{Duration,Instant}};
use tauri::{AppHandle,Manager,WebviewWindow,WebviewWindowBuilder};
use webview2_com::{ProcessFailedEventHandler,Microsoft::Web::WebView2::Win32::*};
use crate::{memory_pressure,webview_browser_watch::{BrowserWatch,Liveness},webview_recovery_policy::{Decision,Failure,Policy}};
struct State{
 policy:Mutex<Policy>, browser:Mutex<Option<BrowserWatch>>,
 generation:AtomicU64, window_gap:AtomicBool,
}
static STATE:OnceLock<Arc<State>>=OnceLock::new();
fn info(s:&str){crate::app_logger::log_info("webview_recovery",s);}
fn error(s:&str){crate::app_logger::log_error("webview_recovery",s);}
fn with_policy<T>(s:&State,f:impl FnOnce(&mut Policy)->T)->T{
 let mut p=s.policy.lock().unwrap_or_else(|e|e.into_inner());f(&mut p)
}
pub fn begin_close()->bool{STATE.get().is_none_or(|s|with_policy(s,|p|p.begin_close()))}
pub fn cancel_close(){if let Some(s)=STATE.get(){with_policy(s,|p|p.cancel_close());}}
pub fn prevent_implicit_exit()->bool{
 STATE.get().is_some_and(|s|s.window_gap.load(Ordering::Acquire)||with_policy(s,|p|p.busy()))
}
fn report(s:&State,f:Failure,origin:&str){
 if with_policy(s,|p|p.report(f)){info(&format!("failure queued: {f:?}; source={origin}"));}
}
fn failure(kind:COREWEBVIEW2_PROCESS_FAILED_KIND)->Option<Failure>{
 match kind{
  COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED=>Some(Failure::Browser),
  COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED|COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE=>Some(Failure::Renderer),
  _=>None,
 }
}
fn attach(window:&WebviewWindow,s:Arc<State>,generation:u64)->Result<mpsc::Receiver<Result<(),String>>,String>{
 let(tx,rx)=mpsc::sync_channel(1);
 window.with_webview(move|wv|{
  let outcome=(||->Result<(),String>{
   let core=unsafe{wv.controller().CoreWebView2()}.map_err(|e|e.to_string())?;
   let mut pid=0u32;
   match unsafe{core.BrowserProcessId(&mut pid)}.map_err(|e|e.to_string()).and_then(|_|BrowserWatch::open(pid,generation)){
    Ok(w)=>{if s.generation.load(Ordering::Acquire)==generation{
     *s.browser.lock().unwrap_or_else(|e|e.into_inner())=Some(w);
     info(&format!("browser handle attached: pid={pid}; generation={generation}"));
    }}
    Err(e)=>error(&format!("browser handle unavailable: {e}")),
   }
   let handler=ProcessFailedEventHandler::create(Box::new(move|_,args|{
    if s.generation.load(Ordering::Acquire)!=generation{return Ok(());}
    if let Some(args)=args{
     let mut k=COREWEBVIEW2_PROCESS_FAILED_KIND::default();
     if unsafe{args.ProcessFailedKind(&mut k)}.is_ok(){
      if let Some(f)=failure(k){report(&s,f,"webview2_event");}
     }
    }
    Ok(())
   }));
   let mut token=0i64;
   unsafe{core.add_ProcessFailed(&handler,&mut token)}.map_err(|e|e.to_string())?;
   info(&format!("native event observer installed: generation={generation}"));
   Ok(())
  })();
  if let Err(ref e)=outcome{error(&format!("native observer unavailable: {e}"));}
  let _=tx.try_send(outcome);
 }).map_err(|e|e.to_string())?;
 Ok(rx)
}
fn attach_confirmed(window:&WebviewWindow,s:&Arc<State>,generation:u64){
 match attach(window,Arc::clone(s),generation){
  Ok(rx)=>match rx.recv_timeout(Duration::from_secs(12)){
   Ok(Ok(()))=>info("native observer acknowledged"),
   other=>error(&format!("native event observer not confirmed: {other:?}; watchdog remains active")),
  },
  Err(e)=>error(&format!("observer dispatch failed: {e}; watchdog remains active")),
 }
}
fn check_browser(s:&State){
 let exited={
  let mut b=s.browser.lock().unwrap_or_else(|e|e.into_inner());
  if b.as_ref().is_some_and(|w|w.generation==s.generation.load(Ordering::Acquire)&&w.observe()==Liveness::Exited){
   b.take().map(|w|w.pid)
  }else{None}
 };
 if let Some(pid)=exited{report(s,Failure::Browser,&format!("retained_browser_handle:{pid}"));}
}
fn ready_probe(window:&WebviewWindow)->bool{
 let(tx,rx)=mpsc::sync_channel(1);
 let dispatched=window.eval_with_callback(
  "Boolean(document.readyState==='complete' && document.getElementById('kgwAppVersionTitle')?.textContent?.includes('KaspaGateway V'))",
  move|value|{let _=tx.try_send(value);}
 );
 dispatched.is_ok()&&rx.recv_timeout(Duration::from_secs(2)).is_ok_and(|x|x.trim()=="true")
}
fn wait_ready(window:&WebviewWindow)->Result<(),String>{
 let until=Instant::now()+Duration::from_secs(25);
 while Instant::now()<until{
  if ready_probe(window){return Ok(());}
  thread::sleep(Duration::from_millis(500));
 }
 Err("Recovered UI content not acknowledged".into())
}
fn recreate(app:&AppHandle,s:&Arc<State>)->Result<(),String>{
 memory_pressure::admit_now(memory_pressure::Workload::Light)?;
 let mut config=app.config().app.windows.iter().find(|x|x.label=="main").cloned().ok_or("Original main window config missing")?;
 config.visible=false;
 s.window_gap.store(true,Ordering::Release);
 let generation=s.generation.fetch_add(1,Ordering::AcqRel)+1;
 *s.browser.lock().unwrap_or_else(|e|e.into_inner())=None;
 if let Some(old)=app.get_webview_window("main"){
  // No geometry queries through the failed window; use the approved startup config.
  info("browser recovery: dispatch exact main window destroy");
  old.destroy().map_err(|e|e.to_string())?;
 }
 let until=Instant::now()+Duration::from_secs(10);
 while app.get_webview_window("main").is_some(){
  if Instant::now()>=until{return Err("Old main window still registered".into());}
  thread::sleep(Duration::from_millis(100));
 }
 info("browser recovery: old main label unregistered");
 memory_pressure::admit_now(memory_pressure::Workload::Light)?;
 info("browser recovery: create original main window configuration");
 let w=WebviewWindowBuilder::from_config(app,&config).map_err(|e|e.to_string())?.build().map_err(|e|e.to_string())?;
 info("browser recovery: new main window created");
 w.set_icon(tauri::image::Image::new(include_bytes!("../icons/icon.rgba"),128,128)).map_err(|e|e.to_string())?;
 w.show().map_err(|e|e.to_string())?;
 attach_confirmed(&w,s,generation);
 wait_ready(&w)?;
 s.window_gap.store(false,Ordering::Release);
 Ok(())
}
fn notify(app:&AppHandle,message:&str){
 if let Some(w)=app.get_webview_window("main"){let title=if message.is_empty(){"Kaspa Gateway".to_string()}else{format!("Kaspa Gateway - {message}")};let _=w.set_title(&title);}
}
pub fn start(app:&AppHandle)->Result<(),String>{
 let s=Arc::new(State{policy:Mutex::new(Policy::default()),browser:Mutex::new(None),generation:AtomicU64::new(1),window_gap:AtomicBool::new(false)});
 STATE.set(Arc::clone(&s)).map_err(|_|"WebView recovery already installed".to_string())?;
 let app=app.clone();
 thread::Builder::new().name("kgw-webview-recovery".into()).spawn(move||{
  info("UI-only recovery watchdog started");
  // Register from the native worker after the main event loop is servicing requests.
  thread::sleep(Duration::from_secs(2));
  if let Some(window)=app.get_webview_window("main"){attach_confirmed(&window,&s,1);}
  else{report(&s,Failure::Browser,"main_window_missing_at_setup");}
  let started=Instant::now();
  let mut last_probe=Instant::now();
  let mut misses=0u8;
  loop{
   thread::sleep(Duration::from_secs(1));
   if !with_policy(&s,|p|p.closing()){
    check_browser(&s);
    if started.elapsed()>=Duration::from_secs(30)&&last_probe.elapsed()>=Duration::from_secs(10)&&with_policy(&s,|p|p.probe_allowed()){
     last_probe=Instant::now();
     match app.get_webview_window("main"){
      Some(w) if ready_probe(&w)=>{misses=0;}
      _=>{misses=misses.saturating_add(1);if misses>=3{report(&s,Failure::Renderer,"three_native_content_probe_misses");misses=0;}}
     }
    }
   }
   let sample=with_policy(&s,|p|p.needs_sample());
   let memory_ok=sample&&memory_pressure::admit_now(memory_pressure::Workload::Light).is_ok();
   let decision=with_policy(&s,|p|p.tick(started.elapsed().as_secs(),memory_ok));
   match decision{
    Decision::Wait=>(),
    Decision::MemoryHeld=>{info("UI recovery held for memory pressure");notify(&app,"UI recovery waiting for memory");}
    Decision::Exhausted=>{error("UI recovery attempt budget exhausted; existing runtime owners preserved");notify(&app,"UI recovery exhausted; runtimes preserved");}
    Decision::Recover(f)=>{
     info(&format!("starting UI-only recovery: {f:?}"));
     let result=match f{
      Failure::Renderer=>app.get_webview_window("main").ok_or("Main window missing".to_string()).and_then(|w|{w.reload().map_err(|e|e.to_string())?;wait_ready(&w)}),
      Failure::Browser=>recreate(&app,&s),
     };
     match &result{
      Ok(())=>{notify(&app,"");info(&format!("UI recovery content acknowledged: {f:?}"));misses=0;}
      Err(e)=>{error(&format!("UI recovery incomplete: {f:?}; {e}; no runtime shutdown"));notify(&app,"UI recovery incomplete");}
     }
     if app.get_webview_window("main").is_some(){s.window_gap.store(false,Ordering::Release);}
     with_policy(&s,|p|p.finish(result.is_ok()));
    }
   }
  }
 }).map_err(|e|e.to_string())?;
 Ok(())
}
