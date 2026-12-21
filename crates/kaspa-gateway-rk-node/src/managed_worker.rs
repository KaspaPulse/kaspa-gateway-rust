//! Process orchestration candidate. No UI command or background task starts it yet.
//! A failed/uncertain shutdown permanently fences this instance. Never kill by PID.
use crate::{worker_admission::{AdmissionLedger,BridgeMode,BridgePermit,NodeEpoch,OwnedNode,VerifiedRpc},worker_ipc::{AttestedSupervisor,ControlSession,StopOutcome,WorkerManifest},worker_supervisor::{Network,Role,Slot}};
use std::{collections::HashMap,io,net::SocketAddr,path::Path,time::Duration};
fn denied(msg:&str)->io::Error{io::Error::other(msg)}
trait Backend{
 fn start(&mut self,slot:Slot,pin:&WorkerManifest,data:&Path,rpc:SocketAddr,listener:Option<SocketAddr>,experimental:bool)->io::Result<ControlSession>;
 fn stop(&mut self,slot:Slot)->io::Result<StopOutcome>;
}
impl Backend for AttestedSupervisor{
 fn start(&mut self,s:Slot,p:&WorkerManifest,d:&Path,r:SocketAddr,l:Option<SocketAddr>,x:bool)->io::Result<ControlSession>{self.start_with_listener(s,p,d,r,l,x,Duration::from_secs(30))}
 fn stop(&mut self,s:Slot)->io::Result<StopOutcome>{self.stop(s,Duration::from_secs(60))}
}
#[derive(Clone,Copy)] struct Node{epoch:NodeEpoch,rpc:SocketAddr}
struct Managed<B:Backend>{backend:B,ledger:AdmissionLedger,nodes:HashMap<Network,Node>,bridges:HashMap<Network,BridgePermit>,fenced:bool}
impl<B:Backend> Managed<B>{
 fn new(backend:B)->Self{Self{backend,ledger:AdmissionLedger::default(),nodes:HashMap::new(),bridges:HashMap::new(),fenced:false}}
 fn ensure_open(&self)->io::Result<()>{if self.fenced{Err(denied("instance fenced after uncertain process outcome"))}else{Ok(())}}
 fn abort_start(&mut self,s:Slot)->io::Result<()>{
  match self.backend.stop(s){Ok(StopOutcome::Graceful)=>Ok(()),_=>{self.fenced=true;Err(denied("unconfirmed cleanup; instance fenced"))}}
 }
 fn start_node(&mut self,n:Network,p:&WorkerManifest,d:&Path,rpc:SocketAddr,x:bool)->io::Result<NodeEpoch>{
  self.ensure_open()?;if self.nodes.contains_key(&n){return Err(denied("node already owned"))}
  let slot=Slot{network:n,role:Role::Node};
  let c=match self.backend.start(slot,p,d,rpc,Some(rpc),x){Ok(c)=>c,Err(e)=>{self.fenced=true;return Err(e)}};
  let Some(pid)=c.engine_pid else{self.abort_start(slot)?;return Err(denied("missing engine identity"))};
  let epoch=match self.ledger.register(OwnedNode{network:n,wrapper_pid:c.pid,engine_pid:pid,rpc,artifact_sha256:p.engine.sha256.clone()}){Ok(e)=>e,Err(_)=>{self.abort_start(slot)?;return Err(denied("node owner rejected"))}};
  self.nodes.insert(n,Node{epoch,rpc});Ok(epoch)
 }
 // Evidence is supplied only by a trusted internal RPC/OS owner observer;
 // UI/IPC callers must never be allowed to synthesize VerifiedRpc.
 fn observe(&mut self,n:Network,e:VerifiedRpc)->io::Result<()>{
  self.ensure_open()?;let expected=self.nodes.get(&n).ok_or_else(||denied("unknown node"))?.epoch;
  if e.epoch!=expected{return Err(denied("wrong node epoch"))}
  let result=self.ledger.observe(e);
  self.sweep()?;
  result.map_err(|_|denied("RPC evidence rejected"))
 }
 fn start_bridge(&mut self,n:Network,p:&WorkerManifest,d:&Path,mode:BridgeMode,manual:bool,x:bool)->io::Result<()>{
  self.ensure_open()?;self.sweep()?;
  let node=*self.nodes.get(&n).ok_or_else(||denied("node required"))?;
  let permit=self.ledger.permit(node.epoch,mode,manual,x).map_err(|_|denied("bridge admission denied"))?;
  let mode=self.ledger.consume(permit).map_err(|_|denied("bridge permit expired or invalid"))?;
  self.bridges.insert(n,permit);
  let listener=match mode{BridgeMode::CpuOnly=>None,BridgeMode::LocalStratum(a)=>Some(a)};
  let slot=Slot{network:n,role:Role::Bridge};
  match self.backend.start(slot,p,d,node.rpc,listener,x){
    Ok(c) if c.engine_pid.is_some() => Ok(()),
    Ok(_)=>{self.stop_bridge(n)?;Err(denied("missing bridge engine identity"))},
    Err(e)=>{self.fenced=true;Err(e)}
  }
 }
 fn stop_bridge(&mut self,n:Network)->io::Result<()>{
  let Some(p)=self.bridges.get(&n).copied() else{return Ok(())};
  match self.backend.stop(Slot{network:n,role:Role::Bridge}){
   Ok(StopOutcome::Graceful)=>{if self.ledger.finish_bridge(p).is_err(){self.fenced=true;return Err(denied("ledger mismatch"))}self.bridges.remove(&n);Ok(())},
   _=>{self.fenced=true;Err(denied("bridge shutdown unconfirmed; node retained"))}
  }
 }
 fn sweep(&mut self)->io::Result<()>{
  self.ensure_open()?;let due=self.ledger.bridges_to_stop();
  let ns:Vec<_>=self.bridges.iter().filter_map(|(n,p)|due.contains(p).then_some(*n)).collect();
  for n in ns{self.stop_bridge(n)?}Ok(())
 }
 fn stop_node(&mut self,n:Network)->io::Result<()>{
  self.ensure_open()?;let node=*self.nodes.get(&n).ok_or_else(||denied("node not owned"))?;
  self.ledger.begin_stop(node.epoch).map_err(|_|denied("node ledger mismatch"))?;
  self.stop_bridge(n)?;
  match self.backend.stop(Slot{network:n,role:Role::Node}){
   Ok(StopOutcome::Graceful)=>{if self.ledger.unregister(node.epoch).is_err(){self.fenced=true;return Err(denied("node ledger mismatch"))}self.nodes.remove(&n);Ok(())},
   _=>{self.fenced=true;Err(denied("node shutdown unconfirmed; instance fenced"))}
  }
 }
}
#[cfg(test)]mod tests{
 use super::*;use crate::worker_ipc::ArtifactPin;use std::path::PathBuf;
 #[derive(Default)]struct Fake{events:Vec<(bool,Slot)>,bad_stop:Option<Role>,bad_start:Option<Role>,missing_pid:bool}
 impl Backend for Fake{
  fn start(&mut self,s:Slot,_:&WorkerManifest,_:&Path,_:SocketAddr,_:Option<SocketAddr>,_:bool)->io::Result<ControlSession>{
   self.events.push((true,s));if self.bad_start==Some(s.role){return Err(denied("start failure"))}
   let p=100+self.events.len() as u32*2;Ok(ControlSession{pid:p,engine_pid:(!self.missing_pid).then_some(p+1),rpc_verified:false,mining_authorized:false})
  }
  fn stop(&mut self,s:Slot)->io::Result<StopOutcome>{self.events.push((false,s));Ok(if self.bad_stop==Some(s.role){StopOutcome::ForcedOrUnconfirmed}else{StopOutcome::Graceful})}
 }
 fn pin()->WorkerManifest{let a=ArtifactPin{path:PathBuf::from("fixture"),sha256:"a".repeat(64)};WorkerManifest{family:"fixture".into(),revision:"fixture".into(),role:"fixture".into(),platform:"fixture".into(),wrapper:a.clone(),engine:a}}
 fn setup()->(Managed<Fake>,NodeEpoch,VerifiedRpc){let mut m=Managed::new(Fake::default());let rpc="127.0.0.1:39001".parse().unwrap();let e=m.start_node(Network::Mainnet,&pin(),Path::new("."),rpc,false).unwrap();let obs=VerifiedRpc{epoch:e,socket_owner_pid:103,endpoint:rpc,network_id:"mainnet".into(),server_version:"2.3.0".into(),synced:true,connected_peers:1};(m,e,obs)}
 fn bridge(m:&mut Managed<Fake>)->io::Result<()>{m.start_bridge(Network::Mainnet,&pin(),Path::new("."),BridgeMode::LocalStratum("127.0.0.1:39002".parse().unwrap()),true,false)}
 #[test]
 fn fenced_runtime_rejects_operations_before_backend_access() {
     let root = std::env::temp_dir().join(format!("kgw-fence-{}", uuid::Uuid::new_v4()));
     let art = root.join("art");
     let data = root.join("data");
     std::fs::create_dir_all(&art).unwrap();
     std::fs::create_dir_all(&data).unwrap();
     let mut runtime = ManagedRuntime::open(&art, &data).unwrap();
     let (_, _, observation) = setup();
     runtime.inner.fenced = true;
     let network = Network::Mainnet;
     let address = "127.0.0.1:39001".parse().unwrap();
     assert!(runtime.start_node(network, &pin(), &data, address, false).is_err());
     assert!(runtime.observe(network, observation).is_err());
     assert!(runtime.start_bridge(network, &pin(), &data, BridgeMode::LocalStratum(address), true, false).is_err());
     assert!(runtime.sweep().is_err());
     assert!(runtime.stop_node(network).is_err());
     assert!(runtime.close().is_err());
     assert!(ManagedRuntime::open(&art, &data).is_err());
     std::fs::remove_dir_all(root).unwrap();
 }
 #[test]fn no_bridge_on_ipc_alone(){let(mut m,_,_)=setup();assert!(bridge(&mut m).is_err());assert_eq!(m.backend.events.len(),1)}
 #[test]fn stop_order_bridge_first(){let(mut m,_,o)=setup();m.observe(Network::Mainnet,o).unwrap();bridge(&mut m).unwrap();m.stop_node(Network::Mainnet).unwrap();assert_eq!(m.backend.events[2].1.role,Role::Bridge);assert_eq!(m.backend.events[3].1.role,Role::Node);assert!(m.nodes.is_empty())}
 #[test]fn unconfirmed_bridge_stop_fences_and_preserves_node(){let(mut m,_,o)=setup();m.observe(Network::Mainnet,o).unwrap();bridge(&mut m).unwrap();m.backend.bad_stop=Some(Role::Bridge);assert!(m.stop_node(Network::Mainnet).is_err());assert!(m.fenced&&m.nodes.contains_key(&Network::Mainnet));assert_eq!(m.backend.events.len(),3);assert!(bridge(&mut m).is_err())}
 #[test]fn unconfirmed_node_stop_blocks_reuse(){let(mut m,_,_)=setup();m.backend.bad_stop=Some(Role::Node);assert!(m.stop_node(Network::Mainnet).is_err());assert!(m.fenced&&m.nodes.contains_key(&Network::Mainnet))}
 #[test]fn lost_sync_stops_bridge(){let(mut m,_,mut o)=setup();m.observe(Network::Mainnet,o.clone()).unwrap();bridge(&mut m).unwrap();o.synced=false;m.observe(Network::Mainnet,o).unwrap();assert!(m.bridges.is_empty());assert!(!m.fenced)}
 #[test]fn invalid_evidence_revokes_bridge(){let(mut m,_,mut o)=setup();m.observe(Network::Mainnet,o.clone()).unwrap();bridge(&mut m).unwrap();o.socket_owner_pid=999;assert!(m.observe(Network::Mainnet,o).is_err());assert!(m.bridges.is_empty())}
 #[test]fn uncertain_start_fences(){let(mut m,_,o)=setup();m.observe(Network::Mainnet,o).unwrap();m.backend.bad_start=Some(Role::Bridge);assert!(bridge(&mut m).is_err());assert!(m.fenced);assert!(m.stop_node(Network::Mainnet).is_err())}
 #[test]fn missing_engine_identity_rejected_and_cleaned(){let mut m=Managed::new(Fake{missing_pid:true,..Default::default()});assert!(m.start_node(Network::Mainnet,&pin(),Path::new("."),"127.0.0.1:39001".parse().unwrap(),false).is_err());assert_eq!(m.backend.events.len(),2);assert!(m.nodes.is_empty());}
}


/// Concrete adapter for the separated engine backend. This does not expose
/// synthetic evidence across the desktop boundary. A lease survives crash/Drop.
pub(crate) struct ManagedRuntime{inner:Managed<AttestedSupervisor>,lease:crate::runtime_lease::RuntimeLease}
impl ManagedRuntime{
 pub(crate) fn open(art:&Path,data:&Path)->io::Result<Self>{
  let backend=AttestedSupervisor::new(art,data)?;
  let lease=crate::runtime_lease::RuntimeLease::acquire(data)?;
  Ok(Self{inner:Managed::new(backend),lease})
 }
 pub(crate) fn start_node(&mut self,n:Network,p:&WorkerManifest,d:&Path,rpc:SocketAddr,x:bool)->io::Result<NodeEpoch>{self.inner.start_node(n,p,d,rpc,x)}
 pub(crate) fn observe(&mut self,n:Network,e:VerifiedRpc)->io::Result<()>{self.inner.observe(n,e)}
 pub(crate) fn start_bridge(&mut self,n:Network,p:&WorkerManifest,d:&Path,mode:BridgeMode,manual:bool,x:bool)->io::Result<()>{self.inner.start_bridge(n,p,d,mode,manual,x)}
 pub(crate) fn sweep(&mut self)->io::Result<()>{self.inner.sweep()}
 pub(crate) fn stop_node(&mut self,n:Network)->io::Result<()>{self.inner.stop_node(n)}
 pub(crate) fn close(mut self)->io::Result<()>{
  self.inner.ensure_open()?;
  let nodes:Vec<_>=self.inner.nodes.keys().copied().collect();
  for n in nodes{self.inner.stop_node(n)?}
  if !self.inner.bridges.is_empty(){return Err(denied("remaining bridge ownership"))}
  // Drop the empty IPC supervisor before releasing the on-disk lease.
  drop(self.inner);self.lease.release()
 }
}
#[cfg(test)]mod lease_integration_tests{
 use super::*;
 #[test]fn clean_empty_runtime_releases_lease(){
  let root=std::env::temp_dir().join(format!("kgw-managed-runtime-{}",uuid::Uuid::new_v4()));let art=root.join("art");let data=root.join("data");
  std::fs::create_dir_all(&art).unwrap();std::fs::create_dir_all(&data).unwrap();
  let a=ManagedRuntime::open(&art,&data).unwrap();assert!(ManagedRuntime::open(&art,&data).is_err());a.close().unwrap();
  let b=ManagedRuntime::open(&art,&data).unwrap();drop(b);assert!(ManagedRuntime::open(&art,&data).is_err());
  std::fs::remove_dir_all(root).unwrap();
 }
}
