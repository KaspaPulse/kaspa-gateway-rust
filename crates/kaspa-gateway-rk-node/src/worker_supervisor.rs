//! Candidate-only process ownership. No process is launched by the desktop yet.
//! Caller must attest executable digest, family/revision and IPC before production integration.
use std::{collections::HashMap,io,net::SocketAddr,path::{Path,PathBuf},process::{Child,Command,ExitStatus,Stdio}};
#[derive(Clone,Copy,Debug,Eq,PartialEq,Hash)] pub enum Network { Mainnet,Tn10,Tn13,Tn14 }
#[derive(Clone,Copy,Debug,Eq,PartialEq,Hash)] pub enum Role { Node,Bridge }
#[derive(Clone,Copy,Debug,Eq,PartialEq,Hash)] pub struct Slot {pub network:Network,pub role:Role}
struct OwnedWorker {child:Child,data:PathBuf,listener:Option<SocketAddr>}
#[derive(Default)] pub struct WorkerSupervisor {owned:HashMap<Slot,OwnedWorker>}
impl WorkerSupervisor {
 pub fn new()->Self{Self::default()}
 /// Internal qualification primitive. Only pass a locally verified command, never arbitrary UI input.
 /// The caller owns artifact and RPC attestation; no readiness is inferred from the child PID.
 pub fn spawn(&mut self,slot:Slot,data:&Path,listener:Option<SocketAddr>,command:&mut Command)->io::Result<u32>{
  self.spawn_inner(slot,data,listener,command,false).map(|x|x.0)
 }
 pub(crate) fn spawn_piped(&mut self,slot:Slot,data:&Path,listener:Option<SocketAddr>,command:&mut Command)->io::Result<(u32,std::process::ChildStdin,std::process::ChildStdout)>{
  let (pid,stdin,stdout)=self.spawn_inner(slot,data,listener,command,true)?;
  match (stdin,stdout) { (Some(i),Some(o))=>Ok((pid,i,o)), _=>{let _=self.stop(slot);Err(io::Error::other("missing private pipes"))} }
 }
 fn spawn_inner(&mut self,slot:Slot,data:&Path,listener:Option<SocketAddr>,command:&mut Command,piped:bool)->io::Result<(u32,Option<std::process::ChildStdin>,Option<std::process::ChildStdout>)>{
  let data=data.canonicalize()?;
  if !data.is_dir() || listener.is_some_and(|a|!a.ip().is_loopback()||a.port()==0) {
   return Err(io::Error::new(io::ErrorKind::InvalidInput,"invalid data directory or listener"));
  }
  // Windows canonicalize resolves junctions; comparing case-insensitively is necessary on Windows.
  fn overlaps(a:&Path,b:&Path)->bool{
   #[cfg(windows)] {let a=PathBuf::from(a.to_string_lossy().to_lowercase());let b=PathBuf::from(b.to_string_lossy().to_lowercase());a.starts_with(&b)||b.starts_with(&a)}
   #[cfg(not(windows))] {a.starts_with(b)||b.starts_with(a)}
  }
  if self.owned.contains_key(&slot) || self.owned.values().any(|w|overlaps(&w.data,&data)||listener.is_some()&&w.listener==listener){
   return Err(io::Error::new(io::ErrorKind::AlreadyExists,"worker slot, storage or listener already reserved"));
  }
  if !Path::new(command.get_program()).is_absolute(){return Err(io::Error::new(io::ErrorKind::InvalidInput,"absolute worker executable required"))}
  let mut child=command.stdin(if piped {Stdio::piped()} else {Stdio::null()}).stdout(if piped {Stdio::piped()} else {Stdio::null()}).stderr(Stdio::null()).spawn()?;
  let pid=child.id();let stdin=child.stdin.take();let stdout=child.stdout.take();
  self.owned.insert(slot,OwnedWorker{child,data,listener});Ok((pid,stdin,stdout))
 }
 pub fn poll(&mut self,slot:Slot)->io::Result<Option<ExitStatus>>{
  let Some(w)=self.owned.get_mut(&slot) else{return Err(io::Error::new(io::ErrorKind::NotFound,"slot not owned"))};
  let result=w.child.try_wait()?;
  if result.is_some(){self.owned.remove(&slot);}
  Ok(result)
 }
 /// Never stop by PID, port or executable name. Only use a Child handle owned by this supervisor.
 /// This is forced cleanup for qualification; graceful worker shutdown protocol is still required.
 pub fn stop(&mut self,slot:Slot)->io::Result<ExitStatus>{
  let Some(w)=self.owned.get_mut(&slot) else{return Err(io::Error::new(io::ErrorKind::NotFound,"slot not owned"))};
  let status=match w.child.try_wait()? {Some(s)=>s,None=>{
    if let Err(e)=w.child.kill(){if let Some(s)=w.child.try_wait()?{self.owned.remove(&slot);return Ok(s)}else{return Err(e)}}
    w.child.wait()?
  }};
  self.owned.remove(&slot);Ok(status)
 }
}
impl Drop for WorkerSupervisor {fn drop(&mut self){let slots:Vec<_>=self.owned.keys().copied().collect();for slot in slots{let _=self.stop(slot);}}}
#[cfg(test)] mod tests{
 use super::*;use std::{fs,time::Duration};
 fn slot(network:Network,role:Role)->Slot{Slot{network,role}}
 struct Temp(PathBuf);
 impl Temp {fn new()->Self{let p=std::env::temp_dir().join(format!("kgw-worker-qual-{}-{:?}",std::process::id(),std::thread::current().id()));fs::create_dir_all(&p).unwrap();Self(p)}fn dir(&self,n:&str)->PathBuf{let p=self.0.join(n);fs::create_dir_all(&p).unwrap();p}}
 impl Drop for Temp{fn drop(&mut self){let _=fs::remove_dir_all(&self.0);}}
 fn fixture()->Command{let mut c=Command::new(std::env::current_exe().unwrap());c.args(["--exact","tests::fixture_process","--ignored"]);c}
 #[test] #[ignore] fn fixture_process(){std::thread::sleep(Duration::from_secs(20));}
 #[test] fn actual_child_lifecycle(){let t=Temp::new();let mut s=WorkerSupervisor::new();let k=slot(Network::Mainnet,Role::Node);let p=s.spawn(k,&t.dir("a"),None,&mut fixture()).unwrap();assert!(p>0&&p!=std::process::id());assert!(s.poll(k).unwrap().is_none());s.stop(k).unwrap();assert!(s.poll(k).is_err());}
 #[test] fn independent_children_and_no_foreign_stop(){let t=Temp::new();let mut s=WorkerSupervisor::new();let a=slot(Network::Tn10,Role::Node);let b=slot(Network::Tn13,Role::Bridge);let pa=s.spawn(a,&t.dir("a"),None,&mut fixture()).unwrap();let pb=s.spawn(b,&t.dir("b"),None,&mut fixture()).unwrap();assert_ne!(pa,pb);assert!(s.stop(slot(Network::Tn14,Role::Node)).is_err());s.stop(a).unwrap();assert!(s.poll(b).unwrap().is_none());s.stop(b).unwrap();}
 #[test] fn rejects_conflicting_ownership(){let t=Temp::new();let mut s=WorkerSupervisor::new();let a=slot(Network::Mainnet,Role::Node);let b=slot(Network::Tn14,Role::Node);let path=t.dir("a");let endpoint=Some("127.0.0.1:39191".parse().unwrap());s.spawn(a,&path,endpoint,&mut fixture()).unwrap();assert!(s.spawn(a,&t.dir("b"),None,&mut fixture()).is_err());assert!(s.spawn(b,&t.dir("a/child"),None,&mut fixture()).is_err());assert!(s.spawn(b,&t.dir("b"),endpoint,&mut fixture()).is_err());s.stop(a).unwrap();s.spawn(b,&t.dir("b"),endpoint,&mut fixture()).unwrap();s.stop(b).unwrap();}
 #[test] fn rejects_nonlocal_and_relative_executable(){let t=Temp::new();let mut s=WorkerSupervisor::new();let a=slot(Network::Mainnet,Role::Node);assert!(s.spawn(a,&t.dir("a"),Some("0.0.0.0:39191".parse().unwrap()),&mut fixture()).is_err());assert!(s.spawn(a,&t.dir("a"),None,&mut Command::new("not-absolute")).is_err());}
}
