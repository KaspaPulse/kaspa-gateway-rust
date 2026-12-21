//! One-shot Windows worker containment candidate.
//! Call only inside a dedicated worker process, never in the desktop/miner.
//! The worker joins its private job BEFORE creating any engine. Descendants
//! inherit membership; the non-inheritable handle is closed by OS at worker exit.
#![cfg(windows)]
use std::{ffi::c_void,io,ptr};
type Handle=*mut c_void;
#[repr(C)]
#[derive(Default)]
struct BasicLimits{per_process_time:i64,per_job_time:i64,flags:u32,min_working_set:usize,max_working_set:usize,active_process_limit:u32,affinity:usize,priority_class:u32,scheduling_class:u32}
#[repr(C)]
#[derive(Default)]
struct IoCounters{read_ops:u64,write_ops:u64,other_ops:u64,read_bytes:u64,write_bytes:u64,other_bytes:u64}
#[repr(C)]
#[derive(Default)]
struct ExtendedLimits{basic:BasicLimits,io:IoCounters,process_memory:usize,job_memory:usize,peak_process:usize,peak_job:usize}
#[link(name="kernel32")]
unsafe extern "system"{
 fn CreateJobObjectW(attributes:*mut c_void,name:*const u16)->Handle;
 fn SetInformationJobObject(job:Handle,class:i32,info:*const c_void,len:u32)->i32;
 fn AssignProcessToJobObject(job:Handle,process:Handle)->i32;
 fn IsProcessInJob(process:Handle,job:Handle,result:*mut i32)->i32;
 fn GetCurrentProcess()->Handle;
 fn CloseHandle(handle:Handle)->i32;
 fn QueryInformationJobObject(job:Handle,class:i32,info:*mut c_void,len:u32,returned:*mut u32)->i32;
}
const KILL_ON_JOB_CLOSE:u32=0x2000;
const EXTENDED_LIMIT_INFORMATION:i32=9;
struct Unassigned(Handle);
impl Drop for Unassigned{fn drop(&mut self){unsafe{CloseHandle(self.0);}}}
/// A successful call intentionally retains exactly one non-inheritable job
/// handle until OS process teardown. Closing it early would terminate *this*
//// worker too. No engine may launch when this call fails.
#[repr(C)]#[derive(Default)]
struct BasicAccounting{total_user:i64,total_kernel:i64,period_user:i64,period_kernel:i64,page_faults:u32,total_processes:u32,active_processes:u32,terminated_processes:u32}
/// Handle deliberately retained until process exit (not an RAII CloseHandle).
pub(crate) struct WorkerJob{handle:Handle}
impl WorkerJob{
 pub(crate) fn active_processes(&self)->io::Result<u32>{
  let mut out=BasicAccounting::default();let mut n=0;
  if unsafe{QueryInformationJobObject(self.handle,1,(&mut out as *mut BasicAccounting).cast(),std::mem::size_of::<BasicAccounting>() as u32,&mut n)}==0{return Err(io::Error::last_os_error())}
  if n as usize != std::mem::size_of::<BasicAccounting>()||out.active_processes==0{return Err(io::Error::other("invalid private job accounting"))}
  Ok(out.active_processes)
 }
}
#[cfg(test)]pub(crate) fn enter_private_worker_job()->io::Result<()>{enter_private_worker_job_tracked().map(|_|())}
pub(crate) fn enter_private_worker_job_tracked()->io::Result<WorkerJob>{
 static ENTERED:std::sync::atomic::AtomicBool=std::sync::atomic::AtomicBool::new(false);
 if ENTERED.swap(true,std::sync::atomic::Ordering::AcqRel){return Err(io::Error::other("worker job already initialized"))}
 // Unnamed and non-inheritable: other workers cannot open it by name or inherit it.
 let h=unsafe{CreateJobObjectW(ptr::null_mut(),ptr::null())};
 if h.is_null(){return Err(io::Error::last_os_error())}let job=Unassigned(h);
 let mut limits=ExtendedLimits::default();limits.basic.flags=KILL_ON_JOB_CLOSE;
 if unsafe{SetInformationJobObject(h,EXTENDED_LIMIT_INFORMATION,(&limits as *const ExtendedLimits).cast(),std::mem::size_of::<ExtendedLimits>() as u32)}==0{return Err(io::Error::last_os_error())}
 let current=unsafe{GetCurrentProcess()};
 if unsafe{AssignProcessToJobObject(h,current)}==0{return Err(io::Error::last_os_error())}
 // Do not close the job once current process is assigned, even on verification
 // failure. The failed worker exits before spawning children.
 std::mem::forget(job);
 let mut member=0;
 if unsafe{IsProcessInJob(current,h,&mut member)}==0||member!=1{return Err(io::Error::other("private job membership not verified"))}
 let tracked=WorkerJob{handle:h};if tracked.active_processes()?!=1{return Err(io::Error::other("unexpected initial job membership"))}Ok(tracked)
}
#[cfg(test)]
mod tests{
 use super::*;use std::{fs,path::PathBuf,process::{Command,Stdio},thread,time::{Duration,Instant}};
 #[link(name="kernel32")]unsafe extern "system"{
  fn OpenProcess(access:u32,inherit:i32,pid:u32)->Handle;
  fn WaitForSingleObject(h:Handle,ms:u32)->u32;
 }
 const SYNCHRONIZE:u32=0x00100000;
 fn fixture(name:&str)->Command{let mut c=Command::new(std::env::current_exe().unwrap());c.args(["--exact",name,"--ignored","--nocapture"]);c}
 #[test]#[ignore]fn engine_fixture(){thread::sleep(Duration::from_secs(30));}
 #[test]#[ignore]fn wrapper_fixture(){
  let path=PathBuf::from(std::env::var_os("KGW_JOB_FIXTURE_MARKER").unwrap());
  enter_private_worker_job().expect("private job");
  let mut child=fixture("windows_worker_job::tests::engine_fixture").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
  fs::write(path,child.id().to_string()).unwrap();
  let _=child.wait();
 }
 #[test]fn abi_size_x64(){if cfg!(target_pointer_width="64"){assert_eq!(std::mem::size_of::<ExtendedLimits>(),144)}}
 #[test]fn forced_wrapper_exit_reaps_owned_descendant(){
  let path=std::env::temp_dir().join(format!("kgw-job-test-{}-{:?}",std::process::id(),thread::current().id()));
  let mut wrapper=fixture("windows_worker_job::tests::wrapper_fixture").env("KGW_JOB_FIXTURE_MARKER",&path).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
  let deadline=Instant::now()+Duration::from_secs(10);
  let pid=loop{if let Ok(v)=fs::read_to_string(&path){if let Ok(p)=v.parse::<u32>(){break Some(p)}}if wrapper.try_wait().unwrap().is_some()||Instant::now()>=deadline{break None}thread::sleep(Duration::from_millis(30));};
  let handle=pid.map(|p|unsafe{OpenProcess(SYNCHRONIZE,0,p)}).filter(|h|!h.is_null());
  // Only the owned wrapper handle is terminated. No PID-wide termination.
  if wrapper.try_wait().unwrap().is_none(){let _=wrapper.kill();}let _=wrapper.wait();
  let _=fs::remove_file(&path);
  let h=handle.expect("child process handle available before wrapper shutdown");
  let status=unsafe{WaitForSingleObject(h,5000)};unsafe{CloseHandle(h);}
  assert_eq!(status,0,"job must terminate the owned descendant");
 }
}
