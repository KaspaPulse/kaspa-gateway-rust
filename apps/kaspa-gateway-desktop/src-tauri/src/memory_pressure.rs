//! J09-M02/M04: actual Windows system commit and physical memory observation.
//! No memory trimming, pagefile edits, runtime termination, or cached admission.
use std::time::{SystemTime, UNIX_EPOCH};
const MIB:u64=1024*1024;
const GIB:u64=1024*MIB;
pub const WARNING_PHYSICAL_BYTES:u64=4*GIB;
pub const CRITICAL_PHYSICAL_BYTES:u64=2*GIB;
pub const WARNING_COMMIT_HEADROOM_BYTES:u64=8*GIB;
pub const CRITICAL_COMMIT_HEADROOM_BYTES:u64=4*GIB;
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct MemorySample{
 pub physical_total:u64,
 pub physical_available:u64,
 pub commit_charge:u64,
 pub commit_limit:u64,
 pub sampled_ms:u64,
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Pressure{Normal,Warning,Critical}
impl Pressure{
 pub fn label(self)->&'static str{match self{Self::Normal=>"normal",Self::Warning=>"warning",Self::Critical=>"critical"}}
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Workload{Light,Heavy}
impl MemorySample{
 pub fn validate(self)->Result<Self,String>{
  if self.physical_total==0||self.physical_available>self.physical_total||self.commit_limit==0||self.sampled_ms==0{
   return Err("Invalid operating system memory sample".into());
  }
  Ok(self)
 }
 pub fn commit_headroom(self)->u64{self.commit_limit.saturating_sub(self.commit_charge)}
 pub fn commit_permille(self)->u64{
  if self.commit_limit==0{return u64::MAX;}
  ((u128::from(self.commit_charge)*1000/u128::from(self.commit_limit)).min(u128::from(u64::MAX))) as u64
 }
 fn commit_at_least(self,percent:u64)->bool{
  u128::from(self.commit_charge)*100>=u128::from(self.commit_limit)*u128::from(percent)
 }
 pub fn pressure(self)->Result<Pressure,String>{
  let s=self.validate()?;
  if s.commit_at_least(90)||s.commit_headroom()<CRITICAL_COMMIT_HEADROOM_BYTES||s.physical_available<CRITICAL_PHYSICAL_BYTES{return Ok(Pressure::Critical);}
  if s.commit_at_least(80)||s.commit_headroom()<WARNING_COMMIT_HEADROOM_BYTES||s.physical_available<WARNING_PHYSICAL_BYTES{return Ok(Pressure::Warning);}
  Ok(Pressure::Normal)
 }
 pub fn admit(self,workload:Workload)->Result<(),String>{
  let p=self.pressure()?;
  if p==Pressure::Critical||(p==Pressure::Warning&&workload==Workload::Heavy){
   return Err(format!("memory_pressure;pressure={};available_physical_mib={};commit_headroom_mib={};commit_used_permille={}",p.label(),self.physical_available/MIB,self.commit_headroom()/MIB,self.commit_permille()));
  }
  Ok(())
 }
}
#[cfg(windows)]
mod native{
 use super::*;
 #[repr(C)]
 struct PerformanceInformation{
  cb:u32,
  commit_total:usize,commit_limit:usize,commit_peak:usize,
  physical_total:usize,physical_available:usize,system_cache:usize,
  kernel_total:usize,kernel_paged:usize,kernel_nonpaged:usize,
  page_size:usize,handle_count:u32,process_count:u32,thread_count:u32,
 }
 #[link(name="psapi")]
 unsafe extern "system"{fn GetPerformanceInfo(info:*mut PerformanceInformation,size:u32)->i32;}
 pub fn sample()->Result<MemorySample,String>{
  let mut x:PerformanceInformation=unsafe{std::mem::zeroed()};
  let size=std::mem::size_of::<PerformanceInformation>() as u32;x.cb=size;
  if unsafe{GetPerformanceInfo(&mut x,size)}==0{return Err(format!("GetPerformanceInfo failed: {}",std::io::Error::last_os_error()));}
  if x.cb!=size||x.page_size==0{return Err("Invalid GetPerformanceInfo layout".into());}
  let bytes=|pages:usize|->Result<u64,String>{
   u64::try_from(pages).ok().and_then(|n|n.checked_mul(x.page_size as u64)).ok_or_else(||"Operating system memory counter overflow".into())
  };
  let sampled_ms=u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH).map_err(|e|e.to_string())?.as_millis()).map_err(|e|e.to_string())?;
  MemorySample{physical_total:bytes(x.physical_total)?,physical_available:bytes(x.physical_available)?,commit_charge:bytes(x.commit_total)?,commit_limit:bytes(x.commit_limit)?,sampled_ms}.validate()
 }
}
#[cfg(windows)]
pub fn sample()->Result<MemorySample,String>{native::sample()}
#[cfg(not(windows))]
pub fn sample()->Result<MemorySample,String>{Err("Native Windows memory observation unavailable".into())}
#[cfg(windows)]
pub fn admit_now(workload:Workload)->Result<(),String>{sample()?.admit(workload)}
#[cfg(test)]
mod tests{
 use super::*;
 fn fixture(used:u64,limit:u64,available:u64)->MemorySample{MemorySample{physical_total:32*GIB,physical_available:available*GIB,commit_charge:used*GIB,commit_limit:limit*GIB,sampled_ms:1}}
 #[test]fn healthy_allows_new_work(){let s=fixture(20,60,12);assert_eq!(s.pressure().unwrap(),Pressure::Normal);assert!(s.admit(Workload::Heavy).is_ok());assert!(s.admit(Workload::Light).is_ok());}
 #[test]fn warning_holds_heavy_only(){let s=fixture(48,60,12);assert_eq!(s.pressure().unwrap(),Pressure::Warning);assert!(s.admit(Workload::Heavy).is_err());assert!(s.admit(Workload::Light).is_ok());}
 #[test]fn real_small_pc_incident_is_critical_even_with_free_ram(){let s=MemorySample{physical_total:33649541120,physical_available:5958281600,commit_charge:65244053504,commit_limit:65511567360,sampled_ms:1};assert_eq!(s.pressure().unwrap(),Pressure::Critical);assert_eq!(s.commit_headroom(),267513856);assert!(s.admit(Workload::Light).is_err());assert!(s.admit(Workload::Heavy).is_err());}
 #[test]fn physical_and_commit_independent(){assert_eq!(fixture(10,60,1).pressure().unwrap(),Pressure::Critical);assert_eq!(fixture(10,60,3).pressure().unwrap(),Pressure::Warning);assert_eq!(fixture(57,60,12).pressure().unwrap(),Pressure::Critical);}
 #[test]fn small_commit_limit_absolute_reserve(){assert_eq!(fixture(4,7,12).pressure().unwrap(),Pressure::Critical);assert_eq!(fixture(3,10,12).pressure().unwrap(),Pressure::Warning);}
 #[test]fn exact_percentage_boundaries(){assert_eq!(fixture(79,100,10).pressure().unwrap(),Pressure::Normal);assert_eq!(fixture(80,100,10).pressure().unwrap(),Pressure::Warning);assert_eq!(fixture(90,100,10).pressure().unwrap(),Pressure::Critical);}
 #[test]fn invalid_or_unavailable_does_not_admit(){let mut s=fixture(10,60,12);s.commit_limit=0;assert!(s.admit(Workload::Light).is_err());s=fixture(10,60,40);assert!(s.pressure().is_err());s=fixture(10,60,12);s.sampled_ms=0;assert!(s.admit(Workload::Heavy).is_err());}
 #[test]fn limit_shrink_does_not_underflow(){let s=fixture(61,60,12);assert_eq!(s.commit_headroom(),0);assert_eq!(s.pressure().unwrap(),Pressure::Critical);}
 #[test]fn integer_math_no_overflow(){let s=MemorySample{commit_charge:u64::MAX-1,commit_limit:u64::MAX,physical_total:32*GIB,physical_available:16*GIB,sampled_ms:1};assert_eq!(s.commit_permille(),999);assert_eq!(s.pressure().unwrap(),Pressure::Critical);}
 #[cfg(windows)]
 #[test]fn actual_native_memory_snapshot(){let s=sample().unwrap();assert!(s.physical_total>0);assert!(s.commit_limit>0);assert!(s.sampled_ms>0);assert!(s.pressure().is_ok());println!("ACTUAL_MEMORY_SAMPLE {s:?} pressure={:?}",s.pressure().unwrap());}
}

// J09-M04: serialize admission and startup across cooperating Windows processes.
// The lock is non-blocking, is not a memory cap, and never controls existing workers.
#[cfg(windows)]
mod startup_gate {
 use std::{ffi::c_void, marker::PhantomData, rc::Rc};
 const NAME:&str=r"Global\KaspaGateway.MemoryAdmission.WorkerStartup.v1";
 const WAIT_OBJECT_0:u32=0;
 const WAIT_ABANDONED_0:u32=0x80;
 const WAIT_TIMEOUT:u32=0x102;
 #[link(name="kernel32")]
 unsafe extern "system" {
  fn CreateMutexW(attributes:*const c_void, initial_owner:i32, name:*const u16)->*mut c_void;
  fn WaitForSingleObject(handle:*mut c_void, milliseconds:u32)->u32;
  fn ReleaseMutex(handle:*mut c_void)->i32;
  fn CloseHandle(handle:*mut c_void)->i32;
 }
 struct Handle(*mut c_void);
 impl Handle {
  fn open(name:&str)->Result<Self,String>{
   if name.is_empty()||name.contains('\0'){return Err("startup_reservation_invalid_name".into())}
   let wide:Vec<u16>=name.encode_utf16().chain(std::iter::once(0)).collect();
   // Default OS ACL. If another account cannot access this object, deny the
   // attempt rather than weakening permissions or falling back to a local lock.
   let h=unsafe{CreateMutexW(std::ptr::null(),0,wide.as_ptr())};
   if h.is_null(){return Err(format!("startup_reservation_unavailable;{}",std::io::Error::last_os_error()))}
   Ok(Self(h))
  }
 }
 impl Drop for Handle {fn drop(&mut self){unsafe{CloseHandle(self.0);}}}
 #[must_use = "hold the reservation until the startup transaction is complete"]
 pub struct StartupReservation{handle:Handle,_same_thread:PhantomData<Rc<()>>}
 impl Drop for StartupReservation {
  fn drop(&mut self){unsafe{ReleaseMutex(self.handle.0);}}
 }
 fn try_named(name:&str)->Result<StartupReservation,String>{
  let handle=Handle::open(name)?;
  match unsafe{WaitForSingleObject(handle.0,0)}{
   WAIT_OBJECT_0=>Ok(StartupReservation{handle,_same_thread:PhantomData}),
   WAIT_TIMEOUT=>Err("startup_reservation_busy;retry after the other startup completes".into()),
   WAIT_ABANDONED_0=>{
    // Windows transfers ownership on WAIT_ABANDONED. Release it explicitly
    // and refuse this attempt. A subsequent explicit retry must resample.
    let released=unsafe{ReleaseMutex(handle.0)};
    if released==0{return Err("startup_reservation_abandoned_release_failed".into())}
    Err("startup_reservation_abandoned;retry with fresh memory evidence".into())
   }
   _=>Err(format!("startup_reservation_wait_failed;{}",std::io::Error::last_os_error())),
  }
 }
 pub fn reserve_startup()->Result<StartupReservation,String>{try_named(NAME)}
 #[cfg(test)]
 mod tests {
  use super::*;
  use std::process::Command;
  fn fixture_name(label:&str)->String{
   let ns=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
   format!(r"Global\KaspaGateway.QA.MemoryAdmission.{}.{}.{}",std::process::id(),ns,label)
  }
  fn run_child(name:&str,mode:&str){
   let module=module_path!().split_once("::").expect("module name").1;
   let test=format!("{module}::child_reservation_fixture");
   let output=Command::new(std::env::current_exe().unwrap())
    .args(["--exact",&test,"--nocapture","--test-threads=1"])
    .env("KGW_QA_START_RESERVATION_NAME",name)
    .env("KGW_QA_START_RESERVATION_MODE",mode)
    .output().expect("launch isolated test child");
   assert!(output.status.success(),"child {mode}: {} {}",String::from_utf8_lossy(&output.stdout),String::from_utf8_lossy(&output.stderr));
   assert!(String::from_utf8_lossy(&output.stdout).contains(&format!("QA_RESERVATION_CHILD_{mode}")),"fixture did not run");
  }
  #[test]
  fn child_reservation_fixture(){
   let Ok(name)=std::env::var("KGW_QA_START_RESERVATION_NAME") else{return};
   let mode=std::env::var("KGW_QA_START_RESERVATION_MODE").unwrap();
   match mode.as_str(){
    "busy"=>{let e=try_named(&name).err().expect("contended lock must deny");assert!(e.contains("startup_reservation_busy"));println!("QA_RESERVATION_CHILD_busy");}
    "free"=>{let _guard=try_named(&name).expect("released lock must be available");println!("QA_RESERVATION_CHILD_free");}
    "abandon"=>{
     let _guard=try_named(&name).expect("isolated fixture acquires");
     println!("QA_RESERVATION_CHILD_abandon");
     use std::io::Write;
     std::io::stdout().flush().unwrap();
     // Deliberate test-child exit without unwinding, never an application owner.
     std::process::exit(0);
    }
    _=>panic!("unexpected fixture mode"),
   }
  }
  #[test]
  fn cross_process_contended_start_denied_then_released(){
   let name=fixture_name("contended");
   let guard=try_named(&name).unwrap();
   run_child(&name,"busy");
   drop(guard);
   run_child(&name,"free");
   println!("QA_CROSS_PROCESS_CONTENTION_PASS");
  }
  #[test]
  fn abandoned_reservation_denies_once_and_allows_fresh_retry(){
   let name=fixture_name("abandoned");
   let _pin=Handle::open(&name).unwrap();
   run_child(&name,"abandon");
   let e=try_named(&name).err().expect("abandoned attempt must be refused");
   assert!(e.contains("startup_reservation_abandoned;"));
   let _retry=try_named(&name).expect("fresh explicit retry after abandonment");
   println!("QA_ABANDONED_RECOVERY_PASS");
  }
 }
}
#[cfg(windows)]
pub use startup_gate::reserve_startup;
