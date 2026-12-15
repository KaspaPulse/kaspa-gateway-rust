//! RC21 SCM exact-identity binding. Only explicitly approved QA service names
//! may be controlled; no arbitrary names, production dispatch or elevation.
#![cfg(windows)]
use std::{ffi::{c_void,OsStr},io,mem,os::windows::ffi::OsStrExt,ptr};
type Handle=*mut c_void;
const SC_MANAGER_CONNECT:u32=1;
const SERVICE_QUERY_CONFIG:u32=1;
const SERVICE_QUERY_STATUS:u32=4;
const SERVICE_START:u32=0x10;
const SERVICE_WIN32_OWN_PROCESS:u32=0x10;
const ERROR_INSUFFICIENT_BUFFER:i32=122;
const MAX_CONFIG:u32=32768;
#[repr(C)]
struct RawConfig{service_type:u32,start_type:u32,error_control:u32,binary_path:*const u16,load_order_group:*const u16,tag_id:u32,dependencies:*const u16,start_name:*const u16,display_name:*const u16}
#[repr(C)]
#[derive(Default)]
struct RawStatus{service_type:u32,current_state:u32,controls_accepted:u32,win32_exit_code:u32,service_specific_exit_code:u32,check_point:u32,wait_hint:u32,process_id:u32,service_flags:u32}
#[link(name="advapi32")]
unsafe extern "system"{
    fn OpenSCManagerW(machine:*const u16,database:*const u16,access:u32)->Handle;
    fn OpenServiceW(manager:Handle,name:*const u16,access:u32)->Handle;
    fn CloseServiceHandle(handle:Handle)->i32;
    fn QueryServiceConfigW(service:Handle,buffer:*mut RawConfig,size:u32,needed:*mut u32)->i32;
    fn QueryServiceStatusEx(service:Handle,level:u32,buffer:*mut u8,size:u32,needed:*mut u32)->i32;
    fn StartServiceW(service:Handle,argc:u32,argv:*const *const u16)->i32;
}
struct ScHandle(Handle);
impl Drop for ScHandle{fn drop(&mut self){unsafe{CloseServiceHandle(self.0);}}}
fn handle(h:Handle)->io::Result<ScHandle>{if h.is_null(){Err(io::Error::last_os_error())}else{Ok(ScHandle(h))}}
fn invalid(s:&str)->io::Error{io::Error::new(io::ErrorKind::InvalidData,s)}
fn wide(s:&str)->Vec<u16>{OsStr::new(s).encode_wide().chain(Some(0)).collect()}
fn valid_name(name:&str)->bool{!name.is_empty()&&name.len()<=128&&name.bytes().all(|c|c.is_ascii_alphanumeric()||matches!(c,b'-'|b'_'|b'.'))}
fn open(name:&str,rights:u32)->io::Result<ScHandle>{
    if !valid_name(name){return Err(invalid("Invalid SCM service name"));}
    let manager=handle(unsafe{OpenSCManagerW(ptr::null(),ptr::null(),SC_MANAGER_CONNECT)})?;
    handle(unsafe{OpenServiceW(manager.0,wide(name).as_ptr(),rights)})
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Config{pub service_type:u32,pub start_type:u32,pub image_path:String,pub account:String,pub dependencies:Vec<String>}
fn strings(buffer:&[usize],p:*const u16,multi:bool)->io::Result<Vec<String>>{
    if p.is_null(){return if multi{Ok(Vec::new())}else{Err(invalid("SCM string missing"))};}
    let base=buffer.as_ptr() as usize;
    let end=base+mem::size_of_val(buffer);
    let address=p as usize;
    if address<base||address>=end||address%mem::align_of::<u16>()!=0{return Err(invalid("SCM string outside response"));}
    // All buffer words are zero-initialized before SCM fills the response.
    let data=unsafe{std::slice::from_raw_parts(p,(end-address)/2)};
    let mut result=Vec::new();let mut offset=0;
    loop{
        let rest=data.get(offset..).ok_or_else(||invalid("Unterminated SCM string"))?;
        let len=rest.iter().position(|x|*x==0).ok_or_else(||invalid("Unterminated SCM string"))?;
        if multi&&len==0{return Ok(result);}
        result.push(String::from_utf16(&rest[..len]).map_err(|_|invalid("Malformed SCM UTF16"))?);
        if !multi{return Ok(result);}
        offset=offset.checked_add(len+1).ok_or_else(||invalid("SCM string overflow"))?;
    }
}
fn config(service:&ScHandle)->io::Result<Config>{
    let mut needed=0;
    let rc=unsafe{QueryServiceConfigW(service.0,ptr::null_mut(),0,&mut needed)};
    if rc!=0||io::Error::last_os_error().raw_os_error()!=Some(ERROR_INSUFFICIENT_BUFFER)||needed<mem::size_of::<RawConfig>() as u32||needed>MAX_CONFIG{return Err(invalid("SCM configuration size unavailable"));}
    let mut buf=vec![0usize;(needed as usize).div_ceil(mem::size_of::<usize>())];
    let size=mem::size_of_val(buf.as_slice()) as u32;
    let mut after=0;
    if unsafe{QueryServiceConfigW(service.0,buf.as_mut_ptr().cast(),size,&mut after)}==0{return Err(io::Error::last_os_error());}
    let raw=unsafe{&*buf.as_ptr().cast::<RawConfig>()};
    let image_path=strings(&buf,raw.binary_path,false)?.remove(0);
    let account=strings(&buf,raw.start_name,false)?.remove(0);
    let dependencies=strings(&buf,raw.dependencies,true)?;
    Ok(Config{service_type:raw.service_type,start_type:raw.start_type,image_path,account,dependencies})
}
pub fn inspect_config(name:&str)->io::Result<Config>{config(&open(name,SERVICE_QUERY_CONFIG)?)}
fn matches_binding(actual:&Config,expected:&Config)->bool{
    expected.service_type==SERVICE_WIN32_OWN_PROCESS&&matches!(expected.start_type,2|3)
        && !expected.image_path.is_empty()&&!expected.account.is_empty()
        && actual==expected
}
fn current_state(service:&ScHandle)->io::Result<u32>{
    let mut raw=RawStatus::default();let mut needed=0;
    if unsafe{QueryServiceStatusEx(service.0,0,(&mut raw as *mut RawStatus).cast(),mem::size_of::<RawStatus>() as u32,&mut needed)}==0{return Err(io::Error::last_os_error());}
    if raw.service_type!=SERVICE_WIN32_OWN_PROCESS{return Err(invalid("SCM service type changed"));}
    Ok(raw.current_state)
}
#[cfg(test)]
mod tests{
    use super::*;
    fn fixture()->Config{Config{service_type:0x10,start_type:3,image_path:r#""C:\KGW\service.exe" --owned-mainnet"#.into(),account:r"NT AUTHORITY\LocalService".into(),dependencies:vec![]}}
    #[test]fn real_scm_config_query_is_read_only(){
        let c=inspect_config("EventLog").unwrap();
        assert!(!c.image_path.is_empty());assert!(!c.account.is_empty());
        assert_ne!(c.service_type,0);println!("Windows EventLog configuration read successfully");
    }
    #[test]fn missing_service_and_invalid_name_not_created(){
        assert_eq!(inspect_config(&format!("KGW_RC21_MISSING_{}",std::process::id())).unwrap_err().raw_os_error(),Some(1060));
        assert!(inspect_config("bad/name").is_err());
    }
    #[test]fn exact_config_and_account_dependencies_are_required(){
        let f=fixture();assert!(matches_binding(&f,&f));
        for other in [Config{account:"LocalSystem".into(),..f.clone()},Config{image_path:"different.exe".into(),..f.clone()},Config{dependencies:vec!["OtherService".into()],..f.clone()},Config{start_type:2,..f.clone()}]{assert!(!matches_binding(&other,&f));}
        let invalid=Config{service_type:0x20,..f};
        assert!(!matches_binding(&invalid,&invalid));
    }
}


// V9 exact QA-only SCM action adapter; the caller verifies the host-bound approval.
const SERVICE_STOP:u32=0x20;
#[repr(C)]
struct ControlStatus{service_type:u32,current_state:u32,controls_accepted:u32,win32_exit_code:u32,service_specific_exit_code:u32,check_point:u32,wait_hint:u32}
#[link(name="advapi32")]
unsafe extern "system" {
    fn ControlService(service:Handle,control:u32,status:*mut ControlStatus)->i32;
}
fn qa_name(name:&str)->bool{
    matches!(name,"KaspaGatewayRC21.QA.Mainnet"|"KaspaGatewayRC21.QA.Testnet10"|"KaspaGatewayRC21.QA.MainnetBridge"|"KaspaGatewayRC21.QA.Testnet10Bridge")
}
fn qa_checked_handle(name:&str,expected:&Config,start:bool)->io::Result<ScHandle>{
    if !qa_name(name)||expected.start_type!=3||expected.service_type!=SERVICE_WIN32_OWN_PROCESS{
        return Err(invalid("Only exact manual QA service bindings may be controlled"));
    }
    let svc=open(name,SERVICE_QUERY_CONFIG|SERVICE_QUERY_STATUS|if start{SERVICE_START}else{SERVICE_STOP})?;
    if !matches_binding(&config(&svc)?,expected){return Err(invalid("QA SCM identity changed"));}
    Ok(svc)
}
pub(crate) fn qa_control_permission(name:&str,expected:&Config,start:bool)->io::Result<()>{
    let svc=qa_checked_handle(name,expected,start)?;
    if current_state(&svc)?!=if start{1}else{4}{return Err(invalid("Service state changed; refresh first"));}
    Ok(())
}
pub(crate) fn qa_request_control(name:&str,expected:&Config,start:bool,expected_pid:Option<u32>)->io::Result<()>{
    let svc=qa_checked_handle(name,expected,start)?;
    let mut status=RawStatus::default();
    let mut needed=0;
    if unsafe{QueryServiceStatusEx(svc.0,0,(&mut status as *mut RawStatus).cast(),mem::size_of::<RawStatus>() as u32,&mut needed)}==0{
        return Err(io::Error::last_os_error());
    }
    if status.service_type!=SERVICE_WIN32_OWN_PROCESS{return Err(invalid("SCM service type changed"));}
    if start{
        if status.current_state!=1||status.process_id!=0||expected_pid.is_some(){return Err(invalid("QA start requires verified stopped state"));}
        if unsafe{StartServiceW(svc.0,0,ptr::null())}==0{return Err(io::Error::last_os_error());}
    }else{
        if status.current_state!=4||status.process_id==0||Some(status.process_id)!=expected_pid||status.controls_accepted&1==0{
            return Err(invalid("QA stop requires the same running stoppable parent"));
        }
        let mut control=ControlStatus{service_type:0,current_state:0,controls_accepted:0,win32_exit_code:0,service_specific_exit_code:0,check_point:0,wait_hint:0};
        if unsafe{ControlService(svc.0,1,&mut control)}==0{return Err(io::Error::last_os_error());}
    }
    Ok(())
}
#[cfg(test)]
mod qa_action_tests{
    use super::*;
    #[test]fn production_and_arbitrary_service_names_are_refused_before_scm_open(){
        let cfg=Config{service_type:16,start_type:3,image_path:"unused".into(),account:"unused".into(),dependencies:vec![]};
        for n in ["EventLog","KaspaGatewayRC21.Mainnet","KaspaGatewayRC21.Testnet10",
                  "KaspaGatewayRC21.MainnetBridge","KaspaGatewayRC21.Testnet10Bridge",
                  "KaspaGatewayRC21.QA.unknown","../service"]{
            assert!(qa_control_permission(n,&cfg,true).is_err());
            assert!(qa_control_permission(n,&cfg,false).is_err());
            assert!(qa_request_control(n,&cfg,true,None).is_err());
            assert!(qa_request_control(n,&cfg,false,Some(1)).is_err());
        }
        assert!(qa_name("KaspaGatewayRC21.QA.Mainnet"));
        assert!(qa_name("KaspaGatewayRC21.QA.Testnet10Bridge"));
    }
}

// Existing fixed QA services only. SCM authorizes the caller's actual token.
// ChangeServiceConfigW changes only dwStartType; it never grants rights or starts a service.
const SERVICE_CHANGE_CONFIG:u32=2;
#[link(name="advapi32")]
unsafe extern "system"{
 fn ChangeServiceConfigW(s:Handle,ty:u32,start:u32,error:u32,path:*const u16,group:*const u16,tag:*mut u32,deps:*const u16,account:*const u16,password:*const u16,display:*const u16)->i32;
}
fn boot_handle(name:&str,expected:&Config)->io::Result<ScHandle>{
 if !qa_name(name)||!matches!(expected.start_type,2|3)||expected.service_type!=SERVICE_WIN32_OWN_PROCESS{return Err(invalid("Only qualified exact QA boot settings are supported"));}
 let s=open(name,SERVICE_QUERY_CONFIG|SERVICE_QUERY_STATUS|SERVICE_CHANGE_CONFIG)?;
 if !matches_binding(&config(&s)?,expected)||current_state(&s)?!=1{return Err(invalid("Boot config or stopped state changed"));}
 Ok(s)
}
pub(crate) fn qa_boot_change_permission(name:&str,expected:&Config)->io::Result<()>{let _s=boot_handle(name,expected)?;Ok(())}
pub(crate) fn qa_change_boot_start_type(name:&str,expected:&Config,start:u32)->io::Result<()>{
 if !matches!(start,2|3){return Err(invalid("Invalid QA start type"));}
 let s=boot_handle(name,expected)?;
 if unsafe{ChangeServiceConfigW(s.0,u32::MAX,start,u32::MAX,ptr::null(),ptr::null(),ptr::null_mut(),ptr::null(),ptr::null(),ptr::null(),ptr::null())}==0{return Err(io::Error::last_os_error());}
 let mut after=expected.clone();after.start_type=start;
 if config(&s)?!=after{return Err(invalid("SCM boot setting readback differs"));}Ok(())
}
#[cfg(test)]
mod boot_change_tests{
 use super::*;
 #[test]fn no_production_or_other_slots(){
  let c=Config{service_type:16,start_type:3,image_path:"unused".into(),account:"unused".into(),dependencies:vec![]};
  for n in ["EventLog","KaspaGatewayRC21.Mainnet","KaspaGatewayRC21.QA.Testnet13","KaspaGatewayRC21.QA.Unknown","../test"]{
   assert!(qa_boot_change_permission(n,&c).is_err());assert!(qa_change_boot_start_type(n,&c,2).is_err());
  }
  assert!(qa_change_boot_start_type("KaspaGatewayRC21.QA.Testnet10",&c,4).is_err());
 }
}
