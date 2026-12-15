//! Read-only liveness of the exact browser process reported by WebView2.
//! A retained OS process handle avoids PID reuse and grants no termination rights.
#![cfg(windows)]
use std::{ffi::c_void,os::windows::io::{OwnedHandle,FromRawHandle,AsRawHandle}};
const SYNCHRONIZE:u32=0x0010_0000;
const WAIT_OBJECT_0:u32=0;
const WAIT_TIMEOUT:u32=258;
#[link(name="kernel32")]
unsafe extern "system"{
 fn OpenProcess(access:u32,inherit:i32,pid:u32)->*mut c_void;
 fn WaitForSingleObject(handle:*mut c_void,millis:u32)->u32;
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Liveness{Running,Exited,Unknown}
pub struct BrowserWatch{handle:OwnedHandle,pub pid:u32,pub generation:u64}
impl BrowserWatch{
 pub fn open(pid:u32,generation:u64)->Result<Self,String>{
  if pid==0||pid==std::process::id()||generation==0{return Err("Invalid WebView2 browser identity".into());}
  Self::open_exact(pid,generation)
 }
 fn open_exact(pid:u32,generation:u64)->Result<Self,String>{
  let raw=unsafe{OpenProcess(SYNCHRONIZE,0,pid)};
  if raw.is_null(){return Err(format!("Browser observation handle unavailable: {}",std::io::Error::last_os_error()));}
  Ok(Self{handle:unsafe{OwnedHandle::from_raw_handle(raw)},pid,generation})
 }
 pub fn observe(&self)->Liveness{
  match unsafe{WaitForSingleObject(self.handle.as_raw_handle(),0)}{
   WAIT_OBJECT_0=>Liveness::Exited,WAIT_TIMEOUT=>Liveness::Running,_=>Liveness::Unknown,
  }
 }
}
#[cfg(test)]
mod tests{
 use super::*;
 #[test]fn rejects_invalid_browser_identity(){assert!(BrowserWatch::open(0,1).is_err());assert!(BrowserWatch::open(std::process::id(),1).is_err());assert!(BrowserWatch::open(1,0).is_err());}
 #[test]fn live_handle_is_not_signaled(){let w=BrowserWatch::open_exact(std::process::id(),1).unwrap();assert_eq!(w.observe(),Liveness::Running);}
 #[test]fn exact_child_exit_is_signaled(){
  // A disposable command waits for input. No other process is signaled.
  use std::io::Write;
  let mut p=std::process::Command::new("cmd.exe").args(["/D","/Q","/C","set /p KGW_WATCH_INPUT="]).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap();
  let w=BrowserWatch::open(p.id(),7).unwrap();assert_eq!(w.observe(),Liveness::Running);
  if let Some(mut input)=p.stdin.take(){input.write_all(b"done\r\n").unwrap();}
  p.wait().unwrap();assert_eq!(w.observe(),Liveness::Exited);assert_eq!(w.generation,7);
 }
}
