//! Native Windows SCM lifecycle adapter. Runtime implementations must attest
//! their own worker readiness and graceful stop. This module creates no services.
#![cfg(windows)]
use std::{ffi::{c_void,OsStr},io,os::windows::ffi::OsStrExt,ptr,sync::{OnceLock,atomic::{AtomicBool,AtomicU8,Ordering},mpsc},time::Duration};
type Handle=*mut c_void;
const STOPPED:u32=1;
const START_PENDING:u32=2;
const STOP_PENDING:u32=3;
const RUNNING:u32=4;
const ACCEPT_STOP:u32=1;
const ACCEPT_SHUTDOWN:u32=4;
const SERVICE_WIN32_OWN_PROCESS:u32=0x10;
const SERVICE_SPECIFIC_ERROR:u32=1066;
#[repr(C)]
struct Status{service_type:u32,current_state:u32,controls_accepted:u32,win32_exit_code:u32,service_specific_exit_code:u32,check_point:u32,wait_hint:u32}
#[repr(C)]
struct TableEntry{name:*mut u16,main:Option<unsafe extern "system" fn(u32,*mut *mut u16)>}
#[link(name="advapi32")]
unsafe extern "system"{
    fn StartServiceCtrlDispatcherW(table:*const TableEntry)->i32;
    fn RegisterServiceCtrlHandlerExW(name:*const u16,handler:Option<unsafe extern "system" fn(u32,u32,*mut c_void,*mut c_void)->u32>,context:*mut c_void)->Handle;
    fn SetServiceStatus(handle:Handle,status:*const Status)->i32;
}
/// Runs in a single dedicated worker thread. No GUI, registry or SCM writes.
pub trait OwnedRuntime:Send+'static{
    fn start(&mut self)->Result<(),String>;
    fn healthy(&mut self)->Result<(),String>;
    fn stop_gracefully(&mut self)->Result<(),String>;
}
struct Plan{name:String,create:fn()->Box<dyn OwnedRuntime>}
static PLAN:OnceLock<Plan>=OnceLock::new();
static STOP:AtomicBool=AtomicBool::new(false);
static STOP_REASON:AtomicU8=AtomicU8::new(0);
pub fn stop_reason()->crate::rc21_boot_policy::StopReason{
    use crate::rc21_boot_policy::StopReason;
    match STOP_REASON.load(Ordering::Acquire){1=>StopReason::Manual,2=>StopReason::Shutdown,_=>StopReason::Internal}
}
pub(crate) fn stop_requested()->bool{STOP.load(Ordering::Acquire)}
static SUCCESS:AtomicBool=AtomicBool::new(false);
fn wide(s:&str)->Vec<u16>{OsStr::new(s).encode_wide().chain(Some(0)).collect()}
fn report(h:Handle,state:u32,checkpoint:u32,error:u32)->io::Result<()>{
    let status=Status{
        service_type:SERVICE_WIN32_OWN_PROCESS,current_state:state,
        controls_accepted:if state==RUNNING{ACCEPT_STOP|ACCEPT_SHUTDOWN}else{0},
        win32_exit_code:if error==0{0}else{SERVICE_SPECIFIC_ERROR},service_specific_exit_code:error,
        check_point:if matches!(state,START_PENDING|STOP_PENDING){checkpoint}else{0},
        wait_hint:if matches!(state,START_PENDING|STOP_PENDING){15000}else{0}
    };
    if unsafe{SetServiceStatus(h,&status)}==0{Err(io::Error::last_os_error())}else{Ok(())}
}
unsafe extern "system" fn control(code:u32,_event:u32,_data:*mut c_void,_ctx:*mut c_void)->u32{
    match code{
        1=>{STOP_REASON.store(1,Ordering::Release);STOP.store(true,Ordering::Release);0},
        5=>{let _=STOP_REASON.compare_exchange(0,2,Ordering::AcqRel,Ordering::Acquire);STOP.store(true,Ordering::Release);0},
        4=>0,_=>120
    }
}
enum Event{Started,Finished(Result<(),String>)}
fn worker(create:fn()->Box<dyn OwnedRuntime>,send:mpsc::Sender<Event>){
    let outcome=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||->Result<(),String>{
        let mut rt=create();
        if STOP.load(Ordering::Acquire){return Ok(());}
        if let Err(e)=rt.start(){
            // Startup may have partially acquired an owner; attempt only its own cleanup.
            return match rt.stop_gracefully(){Ok(())=>Err(e),Err(stop)=>Err(format!("{e}; cleanup: {stop}"))};
        }
        if send.send(Event::Started).is_err(){
            return rt.stop_gracefully();
        }
        loop{
            if STOP.load(Ordering::Acquire){return rt.stop_gracefully();}
            if let Err(e)=rt.healthy(){
                return match rt.stop_gracefully(){Ok(())=>Err(e),Err(stop)=>Err(format!("{e}; stop: {stop}"))};
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    })).unwrap_or_else(|_|Err("Native runtime panicked".into()));
    let _=send.send(Event::Finished(outcome));
}
fn service_main_impl(){
    let Some(plan)=PLAN.get()else{return;};
    let name=wide(&plan.name);
    let handle=unsafe{RegisterServiceCtrlHandlerExW(name.as_ptr(),Some(control),ptr::null_mut())};
    if handle.is_null(){return;}
    if report(handle,START_PENDING,1,0).is_err(){return;}
    let (tx,rx)=mpsc::channel();
    let create=plan.create;
    let thread=match std::thread::Builder::new().name("kgw-scm-owned-runtime".into()).spawn(move||worker(create,tx)){
        Ok(t)=>t,Err(_)=>{let _=report(handle,STOPPED,0,1);return;}
    };
    let mut state=START_PENDING;
    let mut checkpoint=1u32;
    let outcome=loop{
        match rx.recv_timeout(Duration::from_secs(1)){
            Ok(Event::Started)=>{
                state=if STOP.load(Ordering::Acquire){STOP_PENDING}else{RUNNING};
                checkpoint=1;
                if report(handle,state,checkpoint,0).is_err(){STOP.store(true,Ordering::Release);}
            }
            Ok(Event::Finished(result))=>break result,
            Err(mpsc::RecvTimeoutError::Disconnected)=>break Err("Runtime owner channel disconnected".into()),
            Err(mpsc::RecvTimeoutError::Timeout)=>{
                if state==RUNNING&&STOP.load(Ordering::Acquire){state=STOP_PENDING;checkpoint=1;}
                if matches!(state,START_PENDING|STOP_PENDING){
                    checkpoint=checkpoint.saturating_add(1);
                    if report(handle,state,checkpoint,0).is_err(){STOP.store(true,Ordering::Release);}
                }
            }
        }
    };
    let joined=thread.join().is_ok();
    let success=outcome.is_ok()&&joined;
    if let Err(e)=outcome{eprintln!("SCM owned runtime stopped with error: {e}");}
    SUCCESS.store(success,Ordering::Release);
    let _=report(handle,STOPPED,0,if success{0}else{2});
}
unsafe extern "system" fn service_main(_argc:u32,_argv:*mut *mut u16){
    let _=std::panic::catch_unwind(service_main_impl);
}
/// Must be called from an SCM-started process; direct launch fails with Windows 1063.
/// A registered exact service name and trusted factory are supplied by the native caller.
pub fn dispatch(name:&str,create:fn()->Box<dyn OwnedRuntime>)->io::Result<()>{
    if name.is_empty()||name.len()>128||!name.bytes().all(|c|c.is_ascii_alphanumeric()||matches!(c,b'.'|b'-'|b'_')){
        return Err(io::Error::new(io::ErrorKind::InvalidInput,"Invalid service name"));
    }
    PLAN.set(Plan{name:name.into(),create}).map_err(|_|io::Error::other("SCM dispatcher already configured"))?;
    let mut name=wide(name);
    let table=[TableEntry{name:name.as_mut_ptr(),main:Some(service_main)},TableEntry{name:ptr::null_mut(),main:None}];
    if unsafe{StartServiceCtrlDispatcherW(table.as_ptr())}==0{return Err(io::Error::last_os_error());}
    if SUCCESS.load(Ordering::Acquire){Ok(())}else{Err(io::Error::other("SCM runtime did not attest clean shutdown"))}
}
