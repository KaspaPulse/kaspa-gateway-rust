//! J09-M02: read-only memory counters for exact, already-owned process handles.
//! No process enumeration, user-supplied PIDs, new privileges, or lifecycle actions.
#![cfg(windows)]
use std::{ffi::c_void,os::windows::io::AsRawHandle,process::Child};
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct Counters{pub working_set_bytes:u64,pub private_bytes:u64,pub peak_working_set_bytes:u64}
#[repr(C)]
struct ProcessMemoryCountersEx{
 cb:u32,page_fault_count:u32,peak_working_set_size:usize,working_set_size:usize,
 quota_peak_paged_pool_usage:usize,quota_paged_pool_usage:usize,
 quota_peak_non_paged_pool_usage:usize,quota_non_paged_pool_usage:usize,
 pagefile_usage:usize,peak_pagefile_usage:usize,private_usage:usize,
}
#[link(name="psapi")]
unsafe extern "system"{fn GetProcessMemoryInfo(process:*mut c_void,counters:*mut ProcessMemoryCountersEx,cb:u32)->i32;}
#[link(name="kernel32")]
unsafe extern "system"{
 fn GetCurrentProcess()->*mut c_void;
 fn GetProcessId(process:*mut c_void)->u32;
 fn WaitForSingleObject(process:*mut c_void,millis:u32)->u32;
}
const WAIT_TIMEOUT:u32=258;
fn sample_handle(handle:*mut c_void,expected_pid:u32)->Result<Counters,&'static str>{
 if handle.is_null()||expected_pid==0{return Err("identity_unavailable");}
 if unsafe{GetProcessId(handle)}!=expected_pid{return Err("identity_mismatch");}
 if unsafe{WaitForSingleObject(handle,0)}!=WAIT_TIMEOUT{return Err("not_running");}
 let mut x:ProcessMemoryCountersEx=unsafe{std::mem::zeroed()};
 let size=std::mem::size_of::<ProcessMemoryCountersEx>() as u32;x.cb=size;
 if unsafe{GetProcessMemoryInfo(handle,&mut x,size)}==0||x.cb!=size{return Err("counters_unavailable");}
 if unsafe{GetProcessId(handle)}!=expected_pid||unsafe{WaitForSingleObject(handle,0)}!=WAIT_TIMEOUT{return Err("not_running");}
 let r=Counters{working_set_bytes:x.working_set_size as u64,private_bytes:x.private_usage as u64,peak_working_set_bytes:x.peak_working_set_size as u64};
 if r.working_set_bytes>r.peak_working_set_bytes{return Err("invalid_counters");}
 Ok(r)
}
pub fn desktop()->Result<Counters,&'static str>{sample_handle(unsafe{GetCurrentProcess()},std::process::id())}
pub fn owned_child(child:&Child,expected_pid:u32)->Result<Counters,&'static str>{
 if child.id()!=expected_pid{return Err("identity_mismatch");}
 sample_handle(child.as_raw_handle(),expected_pid)
}
#[cfg(test)]
mod tests{
 use super::*;
 use std::{io::Write,process::{Command,Stdio}};
 #[test]fn current_process_actual_counters(){
  let c=desktop().unwrap();assert!(c.private_bytes>0);assert!(c.working_set_bytes>0);assert!(c.peak_working_set_bytes>=c.working_set_bytes);println!("SELF {c:?}");
 }
 #[test]fn invalid_identity_never_samples(){
  assert_eq!(sample_handle(std::ptr::null_mut(),1),Err("identity_unavailable"));
  assert_eq!(sample_handle(unsafe{GetCurrentProcess()},0),Err("identity_unavailable"));
 }
 #[test]fn owned_child_exact_handle_and_exit(){
  let mut p=Command::new("cmd.exe").args(["/D","/Q","/C","set /p KGW_MEMORY_TEST="]).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
  let id=p.id();let wrong=owned_child(&p,id.wrapping_add(1));let live=owned_child(&p,id);
  if let Some(mut input)=p.stdin.take(){input.write_all(b"done\r\n").unwrap();}
  p.wait().unwrap();let exited=owned_child(&p,id);
  assert_eq!(wrong,Err("identity_mismatch"));let c=live.unwrap();assert!(c.private_bytes>0);println!("CHILD {c:?}");assert_eq!(exited,Err("not_running"));
 }
}
