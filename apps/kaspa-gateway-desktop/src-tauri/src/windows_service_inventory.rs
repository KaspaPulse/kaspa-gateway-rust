//! RC21 Windows Service Control Manager read-only evidence adapter.
//! Service installation and control require separately validated owner/SCM handoff.
#![cfg(windows)]
use std::{ffi::{c_void,OsStr},io,mem,os::windows::ffi::OsStrExt,ptr};
type Handle=*mut c_void;
const SC_MANAGER_CONNECT:u32=0x0001;
const SERVICE_QUERY_STATUS:u32=0x0004;
const ERROR_SERVICE_DOES_NOT_EXIST:i32=1060;
const SC_STATUS_PROCESS_INFO:u32=0;
#[repr(C)]
#[derive(Default)]
struct RawStatus {service_type:u32,current_state:u32,controls_accepted:u32,
    win32_exit_code:u32,service_specific_exit_code:u32,check_point:u32,wait_hint:u32,process_id:u32,service_flags:u32}
#[link(name="advapi32")]
unsafe extern "system" {
    fn OpenSCManagerW(machine:*const u16,database:*const u16,access:u32)->Handle;
    fn OpenServiceW(manager:Handle,name:*const u16,access:u32)->Handle;
    fn CloseServiceHandle(handle:Handle)->i32;
    fn QueryServiceStatusEx(service:Handle,level:u32,buffer:*mut u8,size:u32,needed:*mut u32)->i32;
}
struct ScHandle(Handle);
impl Drop for ScHandle{fn drop(&mut self){unsafe{CloseServiceHandle(self.0);}}}
fn handle(h:Handle)->io::Result<ScHandle>{if h.is_null(){Err(io::Error::last_os_error())}else{Ok(ScHandle(h))}}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum State{NotInstalled,Stopped,StartPending,StopPending,Running,ContinuePending,PausePending,Paused,Unknown(u32)}
impl State{
    pub fn label(self)->&'static str{match self{
        Self::NotInstalled=>"NOT_INSTALLED",Self::Stopped=>"STOPPED",Self::StartPending=>"START_PENDING",
        Self::StopPending=>"STOP_PENDING",Self::Running=>"RUNNING",Self::ContinuePending=>"CONTINUE_PENDING",
        Self::PausePending=>"PAUSE_PENDING",Self::Paused=>"PAUSED",Self::Unknown(_)=>"UNKNOWN"
    }}
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct ServiceEvidence{pub state:State,pub pid:Option<u32>,pub win32_exit_code:u32}
pub fn inspect(name:&str)->io::Result<ServiceEvidence>{
    if name.is_empty()||name.len()>128||!name.bytes().all(|c|c.is_ascii_alphanumeric()||c==b'-'||c==b'_'||c==b'.'){
        return Err(io::Error::new(io::ErrorKind::InvalidInput,"Invalid exact SCM service name"));
    }
    let manager=handle(unsafe{OpenSCManagerW(ptr::null(),ptr::null(),SC_MANAGER_CONNECT)})?;
    let name:Vec<u16>=OsStr::new(name).encode_wide().chain(Some(0)).collect();
    let raw=unsafe{OpenServiceW(manager.0,name.as_ptr(),SERVICE_QUERY_STATUS)};
    let service=match handle(raw){
        Ok(h)=>h,
        Err(e) if e.raw_os_error()==Some(ERROR_SERVICE_DOES_NOT_EXIST)=>return Ok(ServiceEvidence{state:State::NotInstalled,pid:None,win32_exit_code:0}),
        Err(e)=>return Err(e)
    };
    let mut raw=RawStatus::default();let mut needed=0;
    let ok=unsafe{QueryServiceStatusEx(service.0,SC_STATUS_PROCESS_INFO,(&mut raw as *mut RawStatus).cast(),mem::size_of::<RawStatus>() as u32,&mut needed)};
    if ok==0{return Err(io::Error::last_os_error());}
    let state=match raw.current_state{1=>State::Stopped,2=>State::StartPending,3=>State::StopPending,4=>State::Running,5=>State::ContinuePending,6=>State::PausePending,7=>State::Paused,v=>State::Unknown(v)};
    // SCM does not attest a valid PID in stopped/start-pending/stop-pending states.
    let pid=if matches!(state,State::Running|State::ContinuePending|State::PausePending|State::Paused)&&raw.process_id!=0{Some(raw.process_id)}else{None};
    Ok(ServiceEvidence{state,pid,win32_exit_code:raw.win32_exit_code})
}
#[cfg(any(test, feature = "e2e-test"))]
pub const RC21_SERVICES:[&str;4]=["KaspaGatewayRC21.Mainnet","KaspaGatewayRC21.Testnet10","KaspaGatewayRC21.MainnetBridge","KaspaGatewayRC21.Testnet10Bridge"];
#[cfg(test)]
mod tests{
    use super::*;
    #[test] fn actual_scm_queries_existing_service(){
        let s=inspect("EventLog").unwrap();
        assert_ne!(s.state,State::NotInstalled);
        assert_ne!(s.state,State::Unknown(0));
        if s.state==State::Running{assert!(s.pid.is_some());}
        println!("SCM EventLog state={}",s.state.label());
    }
    #[test] fn actual_scm_reports_missing_service_without_creation(){
        let name=format!("KGW_RC21_NONEXISTENT_{}",std::process::id());
        assert_eq!(inspect(&name).unwrap().state,State::NotInstalled);
    }
    #[test] fn invalid_service_names_rejected(){
        assert!(inspect("invalid/service").is_err());
        assert!(inspect("").is_err());
    }
}
