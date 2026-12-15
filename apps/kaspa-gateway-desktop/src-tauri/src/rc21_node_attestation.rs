//! QA-only cooperative readiness evidence. No foreign process handles, control commands,
 //! external listener, credentials, privilege or ACL changes. Kernel TCP ownership and SCM
 //! identify the server; the node verifies its own worker before publishing a short-lived proof.
#![cfg(windows)]
use crate::rc21_tcp_owner;
use std::{io::{Read,Write},net::{SocketAddr,SocketAddrV4,TcpListener,TcpStream},sync::{Arc,Mutex,atomic::{AtomicBool,Ordering}},thread::{self,JoinHandle},time::{Duration,Instant}};
const MAGIC:[u8;4]=*b"KGA1";
const SIZE:usize=25;
const IO_TIMEOUT:Duration=Duration::from_millis(700);
const FRESH:Duration=Duration::from_secs(8);
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Proof {pub network:u8,pub parent:u32,pub worker:u32,pub parent_start:u64,pub worker_start:u64}
// 4-byte magic, 1-byte network, two u32 and two u64 (29 bytes).
const WIRE_SIZE:usize=SIZE+4;
fn err(e:impl std::fmt::Display)->String{e.to_string()}
impl Proof{
 fn valid(self)->bool{matches!(self.network,1|10)&&self.parent>0&&self.worker>0&&self.worker!=self.parent&&self.parent_start>0&&self.worker_start>=self.parent_start}
 fn encode(self)->[u8;WIRE_SIZE]{
  let mut b=[0;WIRE_SIZE];b[..4].copy_from_slice(&MAGIC);b[4]=self.network;
  b[5..9].copy_from_slice(&self.parent.to_le_bytes());b[9..13].copy_from_slice(&self.worker.to_le_bytes());
  b[13..21].copy_from_slice(&self.parent_start.to_le_bytes());b[21..29].copy_from_slice(&self.worker_start.to_le_bytes());b
 }
 fn decode(b:[u8;WIRE_SIZE])->Result<Self,String>{
  if b[..4]!=MAGIC{return Err("Invalid node readiness protocol".into());}
  let p=Self{network:b[4],parent:u32::from_le_bytes(b[5..9].try_into().unwrap()),worker:u32::from_le_bytes(b[9..13].try_into().unwrap()),parent_start:u64::from_le_bytes(b[13..21].try_into().unwrap()),worker_start:u64::from_le_bytes(b[21..29].try_into().unwrap())};
  if !p.valid(){return Err("Invalid node readiness identity".into());}Ok(p)
 }
}
fn v4(addr:SocketAddr)->Result<SocketAddrV4,String>{match addr{SocketAddr::V4(v) if v.ip().is_loopback()=>Ok(v),_=>Err("Readiness transport requires IPv4 loopback".into())}}
fn verify_listener(endpoint:SocketAddrV4,parent:u32)->Result<(),String>{
 if !endpoint.ip().is_loopback()||parent==0||rc21_tcp_owner::unique_listener_pid(endpoint).map_err(err)?!=parent{return Err("Node readiness listener is not the SCM owner".into());}Ok(())
}
fn verify_connection(server:SocketAddrV4,client:SocketAddrV4,parent:u32)->Result<(),String>{
 if rc21_tcp_owner::unique_established_pid(server,client).map_err(err)?!=parent{return Err("Node readiness connection is not the SCM owner".into());}Ok(())
}
type Snapshot=Arc<Mutex<Option<(Proof,Instant)>>>;
pub struct Publisher{snapshot:Snapshot,stop:Arc<AtomicBool>,thread:Option<JoinHandle<()>>,endpoint:SocketAddrV4}
impl Publisher{
 pub fn start(endpoint:SocketAddrV4,p:Proof)->Result<Self,String>{
  if !endpoint.ip().is_loopback()||!p.valid()||p.parent!=std::process::id(){return Err("Unqualified local readiness publisher".into());}
  let listener=TcpListener::bind(endpoint).map_err(err)?;
  let endpoint=v4(listener.local_addr().map_err(err)?)?;
  verify_listener(endpoint,p.parent)?;
  listener.set_nonblocking(true).map_err(err)?;
  let snapshot=Arc::new(Mutex::new(Some((p,Instant::now()))));
  let stop=Arc::new(AtomicBool::new(false));
  let state=Arc::clone(&snapshot);let done=Arc::clone(&stop);
  let thread=thread::Builder::new().name("kgw-node-readiness-qa".into()).spawn(move||{
   while !done.load(Ordering::Acquire){
    match listener.accept(){
     Ok((mut socket,peer))=>{
      if v4(peer).is_err(){continue;}
      if socket.set_nonblocking(false).is_err()||socket.set_write_timeout(Some(IO_TIMEOUT)).is_err()||socket.set_read_timeout(Some(IO_TIMEOUT)).is_err(){continue;}
      // A client gets one fixed-size, recent public status record, never a command channel.
      let current=state.lock().ok().and_then(|g|*g).filter(|(_,t)|t.elapsed()<=FRESH);
      if done.load(Ordering::Acquire){break;}
      if let Some((p,_))=current{if socket.write_all(&p.encode()).is_ok(){let mut ack=[0u8;1];let _=socket.read_exact(&mut ack);}}
     }
     Err(e) if e.kind()==std::io::ErrorKind::WouldBlock=>thread::sleep(Duration::from_millis(25)),
     Err(_)=>break,
    }
   }
  }).map_err(err)?;
  Ok(Self{snapshot,stop,thread:Some(thread),endpoint})
 }
 pub fn refresh(&self,p:Proof)->Result<(),String>{
  if !p.valid()||p.parent!=std::process::id()||self.thread.as_ref().is_none_or(|t|t.is_finished()){return Err("Node readiness publisher unavailable".into());}
  verify_listener(self.endpoint,p.parent)?;
  let mut s=self.snapshot.lock().map_err(|_|"Node readiness state unavailable")?;
  *s=Some((p,Instant::now()));Ok(())
 }
}
impl Drop for Publisher{
 fn drop(&mut self){
  self.stop.store(true,Ordering::Release);
  if let Ok(mut s)=self.snapshot.lock(){*s=None;}
  if let Some(t)=self.thread.take(){let _=t.join();}
 }
}
/// Exact established TCP tuple must belong to the verified SCM parent before AND
/// after the proof is read. Listener-only matches or cached receipts are insufficient.
pub fn query(endpoint:SocketAddrV4,expected_parent:u32,expected_network:u8)->Result<Proof,String>{
 verify_listener(endpoint,expected_parent)?;
 let mut socket=TcpStream::connect_timeout(&endpoint.into(),IO_TIMEOUT).map_err(err)?;
 socket.set_read_timeout(Some(IO_TIMEOUT)).map_err(err)?;
 socket.set_write_timeout(Some(IO_TIMEOUT)).map_err(err)?;
 let local=v4(socket.local_addr().map_err(err)?)?;
 verify_connection(endpoint,local,expected_parent)?;
 let mut b=[0;WIRE_SIZE];socket.read_exact(&mut b).map_err(err)?;
 let p=Proof::decode(b)?;
 if p.parent!=expected_parent||p.network!=expected_network{return Err("Node readiness proof does not match SCM network owner".into());}
 verify_connection(endpoint,local,expected_parent)?;
 verify_listener(endpoint,expected_parent)?;
 socket.write_all(&[1]).map_err(err)?;
 Ok(p)
}
#[cfg(test)]
mod tests{
 use super::*;
 fn sample()->Proof{let pid=std::process::id();Proof{network:1,parent:pid,worker:if pid==u32::MAX{1}else{pid+1},parent_start:100,worker_start:101}}
 #[test]fn wire_contract(){
  let p=sample();assert_eq!(Proof::decode(p.encode()).unwrap(),p);
  let mut b=p.encode();b[0]=0;assert!(Proof::decode(b).is_err());
  let mut p=sample();p.worker=p.parent;assert!(Proof::decode(p.encode()).is_err());
 }
 #[test]fn actual_loopback_peer_and_fresh_proof(){
  let p=sample();let s=Publisher::start("127.0.0.1:0".parse().unwrap(),p).unwrap();
  assert_eq!(query(s.endpoint,p.parent,1).unwrap(),p);
  assert!(query(s.endpoint,p.parent,10).is_err());
  assert!(query(s.endpoint,p.worker,1).is_err());
  s.refresh(p).unwrap();assert_eq!(query(s.endpoint,p.parent,1).unwrap(),p);
 }
 #[test]fn no_stale_or_stopped_proof(){
  let p=sample();let s=Publisher::start("127.0.0.1:0".parse().unwrap(),p).unwrap();
  *s.snapshot.lock().unwrap()=Some((p,Instant::now()-Duration::from_secs(9)));
  assert!(query(s.endpoint,p.parent,1).is_err());let addr=s.endpoint;drop(s);
  assert!(query(addr,p.parent,1).is_err());
 }
 #[test]fn non_loopback_rejected(){assert!(Publisher::start("0.0.0.0:0".parse().unwrap(),sample()).is_err());}
}
