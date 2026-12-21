//! Private console shutdown candidate for one-shot Windows worker only.
//! Ctrl-C group zero is permissible ONLY in its newly allocated private console
//! after verifying its exact members. Never call from the GUI or miner.
#![cfg(windows)]
use std::{io,ffi::c_void,process::Child,thread,time::{Duration,Instant}};
type Hwnd=*mut c_void;
const CTRL_C_EVENT:u32=0;
#[link(name="kernel32")]unsafe extern "system"{
 fn FreeConsole()->i32;
 fn AllocConsole()->i32;
 fn GetConsoleProcessList(list:*mut u32,count:u32)->u32;
 fn GetConsoleWindow()->Hwnd;
 fn SetConsoleCtrlHandler(handler:Option<unsafe extern "system" fn(u32)->i32>,add:i32)->i32;
 fn GenerateConsoleCtrlEvent(event:u32,group:u32)->i32;
 fn GetStdHandle(kind:u32)->*mut c_void;
 fn SetStdHandle(kind:u32,handle:*mut c_void)->i32;
 fn GetFileType(handle:*mut c_void)->u32;
}
#[link(name="user32")]unsafe extern "system"{fn ShowWindow(window:Hwnd,command:i32)->i32;}
fn bad(s:&str)->io::Error{io::Error::other(s)}
unsafe extern "system" fn protect_worker(event:u32)->i32{if event==CTRL_C_EVENT{1}else{0}}
fn members()->io::Result<Vec<u32>>{
 let mut pids=[0u32;32];let count=unsafe{GetConsoleProcessList(pids.as_mut_ptr(),pids.len() as u32)} as usize;
 if count==0||count>pids.len(){return Err(bad("console process list unavailable or oversized"))}
 let mut v=pids[..count].to_vec();v.sort_unstable();if v.contains(&0)||v.windows(2).any(|w|w[0]==w[1]){return Err(bad("invalid console membership"))}Ok(v)
}
fn require_members(worker:u32,engine:Option<u32>,members:&[u32])->io::Result<()>{
 let mut expected=vec![worker];if let Some(e)=engine{if e==0||e==worker{return Err(bad("invalid engine identity"))}expected.push(e)}expected.sort_unstable();
 if members!=expected{return Err(bad("private console has unexpected members"))}Ok(())
}
/// Allocate before entry into private job; no engine may launch before job assignment.
pub(crate) struct PrivateConsole{worker:u32,issued:bool}
impl PrivateConsole{
 pub(crate) fn allocate_for_worker()->io::Result<Self>{
  // Detach *only ourselves*, then allocate a fresh independent console. Do not
  // attach to any existing console. No GUI/other-process handles are changed.
  // AllocConsole may replace redirected handles. Preserve only valid inherited
  // pipe handles, never a handle to the old console.
  let pipes:Vec<_>=[(-10i32) as u32,(-11i32) as u32,(-12i32) as u32].into_iter().filter_map(|k|{let h=unsafe{GetStdHandle(k)};(unsafe{GetFileType(h)}==3).then_some((k,h))}).collect();
  if unsafe{FreeConsole()}==0{return Err(io::Error::last_os_error())}
  if unsafe{AllocConsole()}==0{return Err(io::Error::last_os_error())}
  for(k,h)in pipes{if unsafe{GetFileType(h)}!=3||unsafe{SetStdHandle(k,h)}==0||unsafe{GetStdHandle(k)}!=h{return Err(bad("inherited control pipe restoration failed"))}}
  let window=unsafe{GetConsoleWindow()};if !window.is_null(){unsafe{ShowWindow(window,0);}}
  // An explicit handler is not inherited. Do NOT use NULL+TRUE: that would
  // cause children to inherit ignore-Ctrl-C and fail graceful shutdown.
  if unsafe{SetConsoleCtrlHandler(None,0)}==0{return Err(io::Error::last_os_error())}
  if unsafe{SetConsoleCtrlHandler(Some(protect_worker),1)}==0{return Err(io::Error::last_os_error())}
  let owner=std::process::id();require_members(owner,None,&members()?)?;
  Ok(Self{worker:owner,issued:false})
 }
 /// CreateProcess may return before the engine attaches to the console.
 /// Only absence of the expected child is retryable; any foreign PID fails closed.
 pub(crate) fn await_engine(&self,child:&mut Child,timeout:Duration)->io::Result<()>{
  let until=Instant::now()+timeout.min(Duration::from_secs(3));
  loop{
   if child.try_wait()?.is_some(){return Err(bad("engine exited before console attachment"))}
   let observed=members()?;let pid=child.id();
   if !observed.contains(&self.worker)||observed.iter().any(|p|*p!=self.worker&&*p!=pid){return Err(bad("foreign or missing worker console member"))}
   if require_members(self.worker,Some(pid),&observed).is_ok(){return Ok(())}
   if Instant::now()>=until{return Err(bad("engine console attachment timeout"))}
   thread::sleep(Duration::from_millis(20));
  }
 }
 pub(crate) fn check_engine(&self,child:&mut Child)->io::Result<()>{
  if child.try_wait()?.is_some(){return Err(bad("engine exited before console validation"))}
  require_members(self.worker,Some(child.id()),&members()?)
 }
 pub(crate) fn shutdown(&mut self,child:&mut Child,timeout:Duration)->io::Result<()>{
  if self.issued||timeout.is_zero(){return Err(bad("shutdown already issued or invalid timeout"))}
  self.check_engine(child)?;self.issued=true;
  // This broadcasts to the verified private console; it is NOT a system-wide
  // signal. Any failure must remain unconfirmed, never report graceful.
  if unsafe{GenerateConsoleCtrlEvent(CTRL_C_EVENT,0)}==0{return Err(io::Error::last_os_error())}
  let until=Instant::now()+timeout.min(Duration::from_secs(45));
  loop{if let Some(exit)=child.try_wait()?{
    if !exit.success(){return Err(bad("engine returned unsuccessful exit"))}
    require_members(self.worker,None,&members()?)?;return Ok(())
   }
   if Instant::now()>=until{return Err(bad("engine graceful shutdown timeout"))}
   thread::sleep(Duration::from_millis(50));
  }
 }
}
#[cfg(test)]mod tests{
 use super::*;
 use crate::windows_worker_job::enter_private_worker_job_tracked;
 use std::{fs,path::PathBuf,process::{Command,Stdio},sync::atomic::{AtomicBool,Ordering}};
 static STOP:AtomicBool=AtomicBool::new(false);
 unsafe extern "system" fn fixture_handler(event:u32)->i32{if event==CTRL_C_EVENT{STOP.store(true,Ordering::SeqCst);1}else{0}}
 #[test]fn membership_requires_exact_private_pair(){assert!(require_members(10,Some(20),&[10,20]).is_ok());assert!(require_members(10,Some(20),&[10,20,30]).is_err());assert!(require_members(10,Some(10),&[10]).is_err());assert!(require_members(10,None,&[10]).is_ok())}
 fn fixture(n:&str)->Command{let mut c=Command::new(std::env::current_exe().unwrap());c.args(["--exact",n,"--ignored","--nocapture"]);c}
 #[test]#[ignore]fn engine_ctrl_fixture(){let path=PathBuf::from(std::env::var_os("KGW_CTRL_MARKER").unwrap());assert_ne!(unsafe{SetConsoleCtrlHandler(Some(fixture_handler),1)},0);fs::write(path,"handler-ready").unwrap();let until=Instant::now()+Duration::from_secs(15);while !STOP.load(Ordering::SeqCst){assert!(Instant::now()<until,"no control signal");thread::sleep(Duration::from_millis(25));}}
 #[test]#[ignore]fn wrapper_ctrl_fixture(){
  use std::io::Write;
  let marker=PathBuf::from(std::env::var_os("KGW_CTRL_MARKER").unwrap());
  let mut log=fs::OpenOptions::new().create_new(true).write(true).open(marker.with_extension("trace")).unwrap();
  let result=(||->io::Result<()>{
   // AllocConsole may start conhost. Allocate first, so the private job owns
   // only the worker and subsequently launched engine, not the OS console host.
   let mut console=PrivateConsole::allocate_for_worker()?;
   writeln!(log,"console-allocated")?;
   let job=enter_private_worker_job_tracked()?;
   writeln!(log,"job-active={}",job.active_processes()?)?;
   let mut c=fixture("windows_private_console::tests::engine_ctrl_fixture").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
   console.await_engine(&mut c,Duration::from_secs(3))?;writeln!(log,"engine-pid={};job-active={}",c.id(),job.active_processes()?)?;
   let deadline=Instant::now()+Duration::from_secs(6);
   while !marker.exists(){if c.try_wait()?.is_some()||Instant::now()>=deadline{return Err(bad("engine fixture readiness failed"))}thread::sleep(Duration::from_millis(25));}
   writeln!(log,"engine-handler-ready;console-members={:?}",members()?)?;
   if job.active_processes()?!=2{return Err(bad("job member count before control"))}
   console.shutdown(&mut c,Duration::from_secs(5))?;
   writeln!(log,"engine-exited;job-active={}",job.active_processes()?)?;
   if job.active_processes()?!=1{return Err(bad("remaining job members"))}Ok(())
  })();
  writeln!(log,"result={result:?}").unwrap();log.flush().unwrap();result.unwrap();
 }
 #[test]fn actual_private_console_ctrl_c_graceful(){
  let marker=std::env::temp_dir().join(format!("kgw-private-ctrl-{}-{:?}",std::process::id(),thread::current().id()));
  let mut c=fixture("windows_private_console::tests::wrapper_ctrl_fixture").env("KGW_CTRL_MARKER",&marker).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
  let until=Instant::now()+Duration::from_secs(18);let exit=loop{if let Some(s)=c.try_wait().unwrap(){break Some(s)}if Instant::now()>=until{let _=c.kill();let _=c.wait();break None}thread::sleep(Duration::from_millis(50))};
  let trace=fs::read_to_string(marker.with_extension("trace")).unwrap_or_else(|e|format!("trace unavailable: {e}"));println!("wrapper exit={exit:?}; trace={trace}");let _=fs::remove_file(marker.with_extension("trace"));let _=fs::remove_file(marker);assert!(exit.is_some_and(|s|s.success()),"private console fixture failed");
 }
}
