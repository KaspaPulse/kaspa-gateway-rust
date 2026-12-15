//! RC21 service-to-service identity: exact read-only Windows process queries.
#![cfg(windows)]
use std::{ffi::{c_void,OsString},io,os::windows::ffi::OsStringExt,path::PathBuf};
type Handle=*mut c_void;
#[repr(C)]
#[derive(Default)]
struct FileTime{low:u32,high:u32}
impl FileTime{fn ticks(&self)->u64{(u64::from(self.high)<<32)|u64::from(self.low)}}
#[link(name="kernel32")]
unsafe extern "system"{
 fn OpenProcess(access:u32,inherit:i32,pid:u32)->Handle;
 fn CloseHandle(h:Handle)->i32;
 fn GetProcessId(h:Handle)->u32;
 fn GetProcessTimes(h:Handle,creation:*mut FileTime,exit:*mut FileTime,kernel:*mut FileTime,user:*mut FileTime)->i32;
 fn QueryFullProcessImageNameW(h:Handle,flags:u32,image:*mut u16,len:*mut u32)->i32;
 fn GetExitCodeProcess(h:Handle,code:*mut u32)->i32;
}
const QUERY_LIMITED:u32=0x1000;
const STILL_ACTIVE:u32=259;
const WINDOWS_EPOCH_SECONDS:u64=11_644_473_600;
fn epoch_seconds(ticks:u64)->Option<u64>{(ticks/10_000_000).checked_sub(WINDOWS_EPOCH_SECONDS).filter(|v|*v>0)}
fn fail(op:&str,pid:u32)->String{format!("{op};pid={pid};{}",io::Error::last_os_error())}
struct OwnedHandle(Handle);
impl Drop for OwnedHandle{fn drop(&mut self){unsafe{CloseHandle(self.0);}}}
/// Hold the process object open throughout the caller's TCP and lease checks.
/// No debug privilege, process-memory read, write, termination or ACL change.
pub struct ProcessIdentity{handle:OwnedHandle,pub pid:u32,pub start_time:u64,pub executable:String}
impl ProcessIdentity{
 pub fn ensure_live(&self)->Result<(),String>{
  if unsafe{GetProcessId(self.handle.0)}!=self.pid{return Err("Process ID changed".into());}
  let mut code=0;
  if unsafe{GetExitCodeProcess(self.handle.0,&mut code)}==0{return Err(fail("GetExitCodeProcess failed",self.pid));}
  if code!=STILL_ACTIVE{return Err(format!("Process exited;pid={}",self.pid));}
  Ok(())
 }
}
pub fn inspect(pid:u32)->Result<ProcessIdentity,String>{
 if pid==0{return Err("Invalid zero process ID".into());}
 let h=unsafe{OpenProcess(QUERY_LIMITED,0,pid)};
 if h.is_null(){return Err(fail("OpenProcess QUERY_LIMITED_INFORMATION failed",pid));}
 let handle=OwnedHandle(h);
 if unsafe{GetProcessId(h)}!=pid{return Err("Process ID mismatch".into());}
 let(mut creation,mut exit,mut kernel,mut user)=(FileTime::default(),FileTime::default(),FileTime::default(),FileTime::default());
 if unsafe{GetProcessTimes(h,&mut creation,&mut exit,&mut kernel,&mut user)}==0{return Err(fail("GetProcessTimes failed",pid));}
 let start_time=epoch_seconds(creation.ticks()).ok_or("Invalid process creation time")?;
 let mut image=vec![0u16;32768];let mut len=image.len() as u32;
 if unsafe{QueryFullProcessImageNameW(h,0,image.as_mut_ptr(),&mut len)}==0{return Err(fail("QueryFullProcessImageNameW failed",pid));}
 if len==0||len as usize>=image.len(){return Err("Invalid process image path length".into());}
 let path=PathBuf::from(OsString::from_wide(&image[..len as usize]));
 if !path.is_absolute(){return Err("Process image path not absolute".into());}
 let canonical=path.canonicalize().map_err(|e|format!("Process image canonicalization failed;pid={pid};{e}"))?;
 let result=ProcessIdentity{handle,pid,start_time,executable:canonical.to_string_lossy().into_owned()};
 result.ensure_live()?;Ok(result)
}
#[cfg(test)]
mod tests{
 use super::*;
 #[test]fn exact_windows_epoch(){assert_eq!(epoch_seconds((WINDOWS_EPOCH_SECONDS+1795894551)*10_000_000+9_999_999),Some(1795894551));assert_eq!(epoch_seconds(0),None);}
 #[test]fn own_identity_exact(){let id=inspect(std::process::id()).unwrap();assert_eq!(id.pid,std::process::id());assert_eq!(id.executable,std::env::current_exe().unwrap().canonicalize().unwrap().to_string_lossy());assert!(id.ensure_live().is_ok());}
 #[test]fn zero_rejected(){assert!(inspect(0).is_err());}
 #[test]fn exact_child_and_exit(){let mut c=std::process::Command::new("cmd.exe").args(["/d","/q"]).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap();let id=inspect(c.id()).unwrap();assert!(id.executable.to_ascii_lowercase().ends_with("cmd.exe"));assert!(id.ensure_live().is_ok());drop(c.stdin.take());let _=c.wait().unwrap();assert!(id.ensure_live().is_err());}
}
