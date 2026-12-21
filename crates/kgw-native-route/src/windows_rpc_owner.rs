//! Windows read-only kernel witness for an exact process instance and RPC TCP tuple.
//! Candidate only: must be invoked by the trusted Rust RPC adapter, not UI data.
#![cfg(windows)]
use std::{ffi::{c_void,OsString},fs::{File,OpenOptions},io,net::{Ipv4Addr,SocketAddrV4},os::windows::{ffi::OsStringExt,fs::OpenOptionsExt},path::{Path,PathBuf},ptr};
type Handle=*mut c_void;
const QUERY_LIMITED:u32=0x1000;const SYNCHRONIZE:u32=0x00100000;const WAIT_TIMEOUT:u32=258;
#[repr(C)]#[derive(Default)]struct FileTime{low:u32,high:u32}
impl FileTime{fn raw(&self)->u64{(u64::from(self.high)<<32)|u64::from(self.low)}}
#[link(name="kernel32")]unsafe extern "system"{
 fn OpenProcess(access:u32,inherit:i32,pid:u32)->Handle;
 fn CloseHandle(h:Handle)->i32;
 fn GetProcessId(h:Handle)->u32;
 fn GetProcessTimes(h:Handle,creation:*mut FileTime,exit:*mut FileTime,kernel:*mut FileTime,user:*mut FileTime)->i32;
 fn QueryFullProcessImageNameW(h:Handle,flags:u32,image:*mut u16,len:*mut u32)->i32;
 fn WaitForSingleObject(h:Handle,ms:u32)->u32;
}
#[link(name="iphlpapi")]unsafe extern "system"{
 fn GetExtendedTcpTable(table:*mut c_void,size:*mut u32,order:i32,family:u32,class:u32,reserved:u32)->u32;
}
fn bad(s:&str)->io::Error{io::Error::other(s)}
struct Owned(Handle);impl Drop for Owned{fn drop(&mut self){unsafe{CloseHandle(self.0);}}}
pub(crate) struct ProcessWitness{h:Owned,pid:u32,creation:u64,image:PathBuf,_pin_read_lock:File}
fn creation(h:Handle)->io::Result<u64>{let (mut c,mut e,mut k,mut u)=(FileTime::default(),FileTime::default(),FileTime::default(),FileTime::default());if unsafe{GetProcessTimes(h,&mut c,&mut e,&mut k,&mut u)}==0{return Err(io::Error::last_os_error())}let t=c.raw();if t==0{return Err(bad("zero creation time"))}Ok(t)}
impl ProcessWitness{
 pub(crate) fn attach(pid:u32,expected:&Path)->io::Result<Self>{
  if pid==0||pid==std::process::id(){return Err(bad("invalid separate engine pid"))}
  let expected=expected.canonicalize()?;
  // Retain read sharing only; prevents new write/delete handles while witnessed.
  // Full prelaunch pin locking must also be performed by the host.
  let lock=OpenOptions::new().read(true).share_mode(1).open(&expected)?;
  let h=unsafe{OpenProcess(QUERY_LIMITED|SYNCHRONIZE,0,pid)};
  if h.is_null(){return Err(io::Error::last_os_error())}let owned=Owned(h);
  let mut buf=vec![0u16;32768];let mut len=buf.len() as u32;
  if unsafe{QueryFullProcessImageNameW(h,0,buf.as_mut_ptr(),&mut len)}==0{return Err(io::Error::last_os_error())}
  if len==0||len as usize>=buf.len(){return Err(bad("invalid image path"))}
  let image=PathBuf::from(OsString::from_wide(&buf[..len as usize])).canonicalize()?;
  if image!=expected{return Err(bad("process image is not pinned engine path"))}
  let result=Self{h:owned,pid,creation:creation(h)?,image,_pin_read_lock:lock};result.ensure_live()?;Ok(result)
 }
 pub(crate) fn pid(&self)->u32{self.pid}
 pub(crate) fn image(&self)->&Path{&self.image}
 pub(crate) fn ensure_live(&self)->io::Result<()>{
  if unsafe{GetProcessId(self.h.0)}!=self.pid||creation(self.h.0)?!=self.creation||unsafe{WaitForSingleObject(self.h.0,0)}!=WAIT_TIMEOUT{return Err(bad("engine object exited or identity changed"))}Ok(())
 }
 pub(crate) fn pair(&self,endpoint:SocketAddrV4)->io::Result<RpcPair>{
  self.ensure_live()?;let pair=verify_rows(&snapshot()?,endpoint,self.pid,std::process::id())?;self.ensure_live()?;Ok(pair)
 }
}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]pub(crate) struct RpcPair{server:SocketAddrV4,client:SocketAddrV4,engine:u32,caller:u32}
#[derive(Clone,Copy,Debug)]struct Row{state:u32,local:SocketAddrV4,remote:SocketAddrV4,pid:u32}
fn addr(ip:u32,port:u32)->SocketAddrV4{let b=port.to_ne_bytes();SocketAddrV4::new(Ipv4Addr::from(ip.to_ne_bytes()),u16::from_be_bytes([b[0],b[1]]))}
fn parse(words:&[u32],size:usize)->io::Result<Vec<Row>>{
 if size<4||size>words.len().saturating_mul(4){return Err(bad("bad TCP table length"))}
 let count=words[0] as usize;let end=count.checked_mul(6).and_then(|v|v.checked_add(1)).ok_or_else(||bad("TCP row overflow"))?;
 if end>words.len()||end.saturating_mul(4)>size{return Err(bad("truncated TCP rows"))}
 Ok(words[1..end].chunks_exact(6).map(|w|Row{state:w[0],local:addr(w[1],w[2]),remote:addr(w[3],w[4]),pid:w[5]}).collect())
}
fn snapshot()->io::Result<Vec<Row>>{
 let mut size=0u32;let rc=unsafe{GetExtendedTcpTable(ptr::null_mut(),&mut size,0,2,5,0)};
 if rc!=122{return Err(io::Error::from_raw_os_error(rc as i32))}
 for _ in 0..3{if !(4..=16*1024*1024).contains(&size){return Err(bad("TCP table outside bound"))}let mut w=vec![0u32;(size as usize).div_ceil(4)];let mut actual=(w.len()*4) as u32;let rc=unsafe{GetExtendedTcpTable(w.as_mut_ptr().cast(),&mut actual,0,2,5,0)};if rc==122{size=actual;continue}if rc!=0{return Err(io::Error::from_raw_os_error(rc as i32))}return parse(&w,actual as usize)}
 Err(bad("TCP table changed repeatedly"))
}
fn verify_rows(rows:&[Row],server:SocketAddrV4,engine:u32,caller:u32)->io::Result<RpcPair>{
 if !server.ip().is_loopback()||server.port()==0||engine==0||caller==0||engine==caller{return Err(bad("invalid RPC evidence tuple"))}
 let listeners:Vec<_>=rows.iter().filter(|r|r.state==2&&r.local.port()==server.port()).collect();
 if listeners.len()!=1||listeners[0].pid!=engine||listeners[0].local!=server{return Err(bad("listener absent, wildcard, conflicting or wrong owner"))}
 let clients:Vec<_>=rows.iter().filter(|r|r.state==5&&r.pid==caller&&r.remote==server&&r.local.ip().is_loopback()).collect();
 if clients.len()!=1{return Err(bad("exactly one established caller connection required"))}
 let client=clients[0].local;
 let matches:Vec<_>=rows.iter().filter(|r|r.state==5&&r.local==server&&r.remote==client).collect();
 if matches.len()!=1||matches[0].pid!=engine{return Err(bad("server-side established tuple owner mismatch"))}
 Ok(RpcPair{server,client,engine,caller})
}
#[cfg(test)]mod tests{
 use super::*;use std::{fs,io::{Read,Write},net::{TcpListener,TcpStream},process::{Child,Command,Stdio},thread,time::{Duration,Instant}};
 fn fixture_rows()->(Vec<Row>,SocketAddrV4){let server="127.0.0.1:39001".parse().unwrap();let client="127.0.0.1:39002".parse().unwrap();let other="0.0.0.0:0".parse().unwrap();(vec![Row{state:2,local:server,remote:other,pid:10},Row{state:5,local:client,remote:server,pid:20},Row{state:5,local:server,remote:client,pid:10}],server)}
 #[test]fn exact_pair(){let(r,s)=fixture_rows();assert!(verify_rows(&r,s,10,20).is_ok())}
 #[test]fn reject_wrong_owner_or_conflicts(){let(r,s)=fixture_rows();assert!(verify_rows(&r,s,11,20).is_err());assert!(verify_rows(&r,s,10,21).is_err());let mut x=r.clone();x[2].pid=99;assert!(verify_rows(&x,s,10,20).is_err());let mut x=r.clone();x.push(x[1]);assert!(verify_rows(&x,s,10,20).is_err());let mut x=r;x[0].local=SocketAddrV4::new(Ipv4Addr::UNSPECIFIED,s.port());assert!(verify_rows(&x,s,10,20).is_err())}
 #[test]fn malformed_table(){assert!(parse(&[u32::MAX],4).is_err());assert!(parse(&[0],0).is_err());assert!(parse(&[0],4).unwrap().is_empty())}
 #[test]#[ignore]fn server_fixture(){let path=PathBuf::from(std::env::var_os("KGW_RPC_WITNESS_MARKER").unwrap());let l=TcpListener::bind("127.0.0.1:0").unwrap();fs::write(path,l.local_addr().unwrap().to_string()).unwrap();let (mut s,_)=l.accept().unwrap();s.write_all(b"x").unwrap();let mut b=[0u8;1];let _=s.read_exact(&mut b);}
 struct ChildGuard(Child);impl Drop for ChildGuard{fn drop(&mut self){if self.0.try_wait().ok().flatten().is_none(){let _=self.0.kill();let _=self.0.wait();}}}
 #[test]fn actual_kernel_pair_and_exit(){
  let file=std::env::temp_dir().join(format!("kgw-rpc-witness-{}-{:?}",std::process::id(),thread::current().id()));
  let exe=std::env::current_exe().unwrap();let mut child=ChildGuard(Command::new(&exe).args(["--exact","windows_rpc_owner::tests::server_fixture","--ignored"]).env("KGW_RPC_WITNESS_MARKER",&file).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
  let deadline=Instant::now()+Duration::from_secs(5);let endpoint=loop{if let Ok(v)=fs::read_to_string(&file){if let Ok(a)=v.parse::<SocketAddrV4>(){break a}}assert!(Instant::now()<deadline);thread::sleep(Duration::from_millis(20));};
  let w=ProcessWitness::attach(child.0.id(),&exe).unwrap();assert_eq!(w.pid(),child.0.id());assert_eq!(w.image(),exe.canonicalize().unwrap());assert!(w.pair(endpoint).is_err());
  let mut c=TcpStream::connect(endpoint).unwrap();c.set_read_timeout(Some(Duration::from_secs(3))).unwrap();let mut b=[0u8;1];c.read_exact(&mut b).unwrap();assert_eq!(b,b"x"[..]);
  let pair=w.pair(endpoint).unwrap();assert_eq!(w.pair(endpoint).unwrap(),pair);c.write_all(b"x").unwrap();drop(c);child.0.wait().unwrap();assert!(w.ensure_live().is_err());let _=fs::remove_file(file);
 }
}
