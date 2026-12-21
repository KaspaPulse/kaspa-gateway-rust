//! Candidate desktop routing: only verified, owned RPC may set the existing UI booleans.
//! This module is NOT wired to the desktop or permitted to start production bridges.
use crate::{runtime_actor::RuntimeActor,worker_ipc::WorkerManifest,worker_supervisor::Network};
use std::{collections::HashMap,io,net::SocketAddr,path::PathBuf,time::{Duration,Instant}};

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Mode { InProc, Daemon, PassiveSync, Remote }
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Phase { Stopped, Starting, Verified, Uncertain }
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct View { pub verified_pid:Option<u32>,pub phase:Phase,pub node_running:bool,pub rpc_attached:bool,pub bridge_running:bool,pub synced:bool,pub peers:u64,pub last_error:Option<String> }
#[derive(Clone)]
pub struct Launch { pub manifest:WorkerManifest,pub data:PathBuf,pub rpc:SocketAddr,pub experimental:bool }
#[derive(Clone,Copy)]
struct Sample { pid:u32,synced:bool,peers:u64 }
trait Owner {
 fn start(&self,n:Network,p:&Launch)->io::Result<()>;
 fn poll(&self,n:Network)->io::Result<Sample>;
 fn stop(&self,n:Network)->io::Result<()>;
}
impl Owner for RuntimeActor {
 fn start(&self,n:Network,p:&Launch)->io::Result<()> { self.start_node(n,p.manifest.clone(),p.data.clone(),p.rpc,p.experimental) }
 fn poll(&self,n:Network)->io::Result<Sample> { let o=RuntimeActor::poll(self,n)?; Ok(Sample{pid:o.socket_owner_pid,synced:o.synced,peers:o.connected_peers}) }
 fn stop(&self,n:Network)->io::Result<()> {self.stop_node(n)}
}
struct Slot { phase:Phase,sample:Option<(Sample,Instant)>,error:Option<String> }
impl Default for Slot {fn default()->Self{Self{phase:Phase::Stopped,sample:None,error:None}}}
impl Slot {
 fn invalidate(&mut self,e:&str){self.phase=Phase::Uncertain;self.sample=None;self.error=Some(e.into())}
 fn view(&self,now:Instant)->View{
  let sample=self.sample.filter(|(_,t)|now.checked_duration_since(*t).is_some_and(|age|age<Duration::from_secs(10)));
  let verified=self.phase==Phase::Verified&&sample.is_some();
  let stale=self.phase==Phase::Verified&&!verified;
  View{verified_pid:sample.filter(|s|verified && s.0.pid>0).map(|s|s.0.pid),phase:if stale{Phase::Uncertain}else{self.phase},node_running:verified,rpc_attached:verified,bridge_running:false,synced:verified&&sample.is_some_and(|(s,_)|s.synced&&s.peers>0),peers:if verified{sample.map_or(0,|(s,_)|s.peers)}else{0},last_error:if stale{Some("RPC evidence expired; ownership retained".into())}else{self.error.clone()}}
 }
}
struct Router<O>{owner:O,catalog:HashMap<Network,Launch>,passive:HashMap<Network,Launch>,slots:HashMap<Network,Slot>}
fn denied(s:&str)->io::Error{io::Error::other(s)}
impl<O:Owner> Router<O>{
 fn new(owner:O,catalog:HashMap<Network,Launch>)->Self{Self{owner,catalog,passive:HashMap::new(),slots:HashMap::new()}}
 // Only the trusted host may register a separate approved passive wrapper.
 fn register_passive(&mut self,n:Network,p:Launch,approved_digest:&str)->io::Result<()>{
  if !matches!(n,Network::Mainnet|Network::Tn10)||p.experimental||p.manifest.family!="mainline"||p.manifest.role!="node"||p.manifest.platform!="windows"||p.manifest.wrapper.path.file_name().and_then(|v|v.to_str())!=Some("windows-passive-sync-host.exe")||!p.manifest.wrapper.path.is_absolute()||p.manifest.wrapper.sha256!=approved_digest||crate::worker_ipc::sha256_file(&p.manifest.wrapper.path)?!=approved_digest{return Err(denied("unqualified passive catalog entry"))}
  if self.slots.get(&n).is_some_and(|s|s.phase!=Phase::Stopped)||self.passive.contains_key(&n){return Err(denied("passive entry or owner already exists"))}
  self.passive.insert(n,p);Ok(())
 }
 fn start(&mut self,n:Network,mode:Mode,bridge_requested:bool)->io::Result<View>{
  // Passive uses its separately pinned wrapper; Remote never starts a node.
  if bridge_requested{return Err(denied("real bridge not qualified; no launch"))}
  let pin=match mode{
   Mode::InProc|Mode::Daemon=>self.catalog.get(&n),
   Mode::PassiveSync if matches!(n,Network::Mainnet|Network::Tn10)=>self.passive.get(&n),
   _=>return Err(denied("mode requires separate qualification; no fallback")),
  }.ok_or_else(||denied("trusted catalog entry missing"))?;
  if n==Network::Tn14&&!pin.experimental{return Err(denied("explicit TN14 experimental consent required"))}
  let slot=self.slots.entry(n).or_default();
  if slot.phase!=Phase::Stopped{return Err(denied("existing or uncertain owner; reconcile first"))}
  slot.phase=Phase::Starting;slot.sample=None;slot.error=None;
  if let Err(e)=self.owner.start(n,pin){slot.invalidate(&format!("start outcome uncertain: {e}"));return Err(e)}
  // A successful start acknowledges only the owned control channel, never RPC.
  self.refresh(n)
 }
 fn refresh(&mut self,n:Network)->io::Result<View>{
  let slot=self.slots.entry(n).or_default();
  if slot.phase==Phase::Stopped{return Err(denied("node has no active ownership"))}
  match self.owner.poll(n){
   Ok(sample)=>{slot.phase=Phase::Verified;slot.sample=Some((sample,Instant::now()));slot.error=None;Ok(slot.view(Instant::now()))}
   Err(e)=>{slot.invalidate(&format!("RPC unverified; ownership retained: {e}"));Err(e)}
  }
 }
 fn stop(&mut self,n:Network)->io::Result<View>{
  let slot=self.slots.entry(n).or_default();
  if slot.phase==Phase::Stopped{return Err(denied("no owned session to stop"))}
  slot.invalidate("stop pending; ownership retained");
  match self.owner.stop(n){
   Ok(())=>{*slot=Slot::default();Ok(slot.view(Instant::now()))}
   Err(e)=>{slot.invalidate(&format!("stop unconfirmed; ownership retained: {e}"));Err(e)}
  }
 }
 fn view(&self,n:Network)->View{self.slots.get(&n).map_or_else(||Slot::default().view(Instant::now()),|s|s.view(Instant::now()))}
}
fn guard_local_start(remote:Option<crate::secure_remote_worker::SecurePhase>)->io::Result<()>{
 use crate::secure_remote_worker::SecurePhase;
 match remote{None|Some(SecurePhase::Detached)=>Ok(()),_=>Err(denied("detach remote route before selecting a local owner"))}
}
fn guard_remote_attach(local:Phase)->io::Result<()>{
 if local==Phase::Stopped{Ok(())}else{Err(denied("reconcile local ownership before selecting a remote route"))}
}
/// Dedicated synchronous controller-side adapter. Catalog is supplied once by the trusted host,
/// not the UI; only the owner may validate artifact hashes and process identity.
pub struct DesktopRuntimeAdapter(Router<RuntimeActor>,Option<crate::secure_remote_worker::SecureRemoteWorker>);
impl DesktopRuntimeAdapter{
 pub fn verify_unsynced_denial(&self,n:Network,p:WorkerManifest,d:PathBuf,listener:Option<SocketAddr>,x:bool)->io::Result<()>{
 use crate::worker_admission::BridgeMode;
 let mode=match(n,listener){(Network::Tn10|Network::Tn13,None)=>BridgeMode::CpuOnly,(Network::Mainnet|Network::Tn14,Some(a)) if a.ip().is_loopback()&&a.port()!=0=>BridgeMode::LocalStratum(a),_=>return Err(denied("invalid bridge probe mode"))};
 match self.0.owner.unsynced_bridge_probe(n,p,d,mode,x){Err(e) if e.to_string()=="bridge admission denied"=>Ok(()),Err(e)=>Err(e),Ok(())=>Err(denied("unexpected bridge admission"))}
 }
 pub fn open(art:PathBuf,data:PathBuf,catalog:HashMap<Network,Launch>)->io::Result<Self>{Ok(Self::new(RuntimeActor::open(art,data)?,catalog))}
 pub(crate) fn new(owner:RuntimeActor,catalog:HashMap<Network,Launch>)->Self{Self(Router::new(owner,catalog),None)}
 pub fn register_passive(&mut self,n:Network,p:Launch,approved_digest:&str)->io::Result<()>{self.0.register_passive(n,p,approved_digest)}
 pub fn start(&mut self,n:Network,mode:Mode,bridge_requested:bool)->io::Result<View>{let remote=self.1.as_ref().map(|lane|lane.view(n)).transpose()?;guard_local_start(remote.as_ref().map(|v|v.phase))?;self.0.start(n,mode,bridge_requested)}
 pub fn refresh(&mut self,n:Network)->io::Result<View>{self.0.refresh(n)}
 pub fn stop(&mut self,n:Network)->io::Result<View>{self.0.stop(n)}
 pub fn view(&self,n:Network)->View{self.0.view(n)}
 #[cfg(test)]
 pub(crate) fn qualification_witness(&self,n:Network)->io::Result<crate::worker_admission::VerifiedRpc>{self.0.owner.poll(n)}
 #[cfg(test)]
 pub(crate) fn qualification_negative_bridge(&self,n:Network,p:WorkerManifest,d:PathBuf,mode:crate::worker_admission::BridgeMode,x:bool)->io::Result<()>{self.0.owner.unsynced_bridge_probe(n,p,d,mode,x)}
 #[cfg(test)] pub(crate) fn attach_remote(&self,target:crate::remote_attachment::RemoteTarget)->io::Result<crate::remote_attachment::RemoteObservation>{self.0.owner.remote_read(target)}
 // A separate trusted TLS catalog, never supplied by UI settings. Requests are
 // non-blocking and projections never assert local ownership or bridge readiness.
 pub fn configure_secure(&mut self,catalog:HashMap<Network,kgw_four_network_wire_witness::secure_remote::SecureRemote>)->io::Result<()>{
  if self.1.is_some(){return Err(denied("secure catalog already configured"))}
  self.1=Some(crate::secure_remote_worker::SecureRemoteWorker::new(catalog)?);Ok(())
 }
 pub fn secure_attach(&self,n:Network)->io::Result<()>{guard_remote_attach(self.0.view(n).phase)?;self.1.as_ref().ok_or_else(||denied("secure catalog unavailable"))?.request(n)}
 pub fn secure_status(&self,n:Network)->io::Result<crate::secure_remote_worker::SecureView>{self.1.as_ref().ok_or_else(||denied("secure catalog unavailable"))?.view(n)}
 pub fn secure_detach(&self,n:Network)->io::Result<()>{self.1.as_ref().ok_or_else(||denied("secure catalog unavailable"))?.detach(n)}
 pub fn close(mut self)->io::Result<()>{
  // Always attempt owned shutdown, even if the independent TLS reader fails.
  let owner=self.0.owner.close();
  let remote=self.1.take().map(|w|w.close()).transpose();
  owner?;remote?;Ok(())
 }
}
#[cfg(test)]
mod tests{
 use super::*;
 use crate::worker_ipc::ArtifactPin;
 use std::cell::Cell;
 #[derive(Default)]struct Fake{starts:Cell<u32>,stops:Cell<u32>,start_fail:Cell<bool>,poll_fail:Cell<bool>,stop_fail:Cell<bool>,synced:Cell<bool>,peers:Cell<u64>}
 impl Owner for Fake{
  fn start(&self,_:Network,_:&Launch)->io::Result<()>{self.starts.set(self.starts.get()+1);if self.start_fail.get(){Err(denied("start uncertain"))}else{Ok(())}}
  fn poll(&self,_:Network)->io::Result<Sample>{if self.poll_fail.get(){Err(denied("no RPC"))}else{Ok(Sample{pid:123,synced:self.synced.get(),peers:self.peers.get()})}}
  fn stop(&self,_:Network)->io::Result<()>{self.stops.set(self.stops.get()+1);if self.stop_fail.get(){Err(denied("stop uncertain"))}else{Ok(())}}
 }
 fn catalog()->HashMap<Network,Launch>{[Network::Mainnet,Network::Tn10,Network::Tn13,Network::Tn14].into_iter().map(|n|{
  let pin=ArtifactPin{path:PathBuf::from("fixture-never-launched"),sha256:"0".repeat(64)};
  (n,Launch{manifest:WorkerManifest{family:"test".into(),revision:"test".into(),role:"node".into(),platform:"windows".into(),wrapper:pin.clone(),engine:pin},data:PathBuf::from("fixture"),rpc:"127.0.0.1:39001".parse().unwrap(),experimental:n==Network::Tn14})
 }).collect()}
 fn router()->Router<Fake>{Router::new(Fake::default(),catalog())}
 #[test]fn all_networks_route_to_single_owner(){for n in [Network::Mainnet,Network::Tn10,Network::Tn13,Network::Tn14]{for mode in [Mode::InProc,Mode::Daemon]{let mut r=router();let v=r.start(n,mode,false).unwrap();assert!(v.rpc_attached&&v.node_running);assert!(!v.bridge_running&&!v.synced);assert_eq!(r.owner.starts.get(),1);assert!(r.start(n,mode,false).is_err());assert_eq!(r.owner.starts.get(),1);}}}
 #[test]fn unsupported_routes_no_fallback(){let mut r=router();for mode in [Mode::PassiveSync,Mode::Remote]{assert!(r.start(Network::Mainnet,mode,false).is_err());}assert!(r.start(Network::Mainnet,Mode::Daemon,true).is_err());assert_eq!(r.owner.starts.get(),0);}
 #[test]fn missing_catalog_and_tn14_consent_fail_closed(){let mut r=router();r.catalog.remove(&Network::Tn10);assert!(r.start(Network::Tn10,Mode::Daemon,false).is_err());r.catalog.get_mut(&Network::Tn14).unwrap().experimental=false;assert!(r.start(Network::Tn14,Mode::Daemon,false).is_err());assert_eq!(r.owner.starts.get(),0);}
 #[test]fn handshake_without_rpc_never_green(){let mut r=router();let n=Network::Mainnet;r.owner.poll_fail.set(true);assert!(r.start(n,Mode::Daemon,false).is_err());let v=r.view(n);assert_eq!(v.phase,Phase::Uncertain);assert!(!v.node_running&&!v.rpc_attached&&!v.bridge_running);assert!(r.start(n,Mode::InProc,false).is_err());assert_eq!(r.owner.starts.get(),1);}
 #[test]fn failed_start_never_retries_implicitly(){let mut r=router();let n=Network::Tn14;r.owner.start_fail.set(true);assert!(r.start(n,Mode::Daemon,false).is_err());assert_eq!(r.view(n).phase,Phase::Uncertain);assert!(r.start(n,Mode::Daemon,false).is_err());assert_eq!(r.owner.starts.get(),1);}
 #[test]fn stop_failure_preserves_fence_and_error(){let mut r=router();let n=Network::Tn13;r.start(n,Mode::InProc,false).unwrap();r.owner.stop_fail.set(true);assert!(r.stop(n).is_err());let v=r.view(n);assert_eq!(v.phase,Phase::Uncertain);assert!(v.last_error.unwrap().contains("stop unconfirmed"));assert!(r.start(n,Mode::Daemon,false).is_err());r.owner.stop_fail.set(false);assert_eq!(r.stop(n).unwrap().phase,Phase::Stopped);assert!(r.start(n,Mode::Daemon,false).is_ok());}
 #[test]fn stale_rpc_is_not_ready_and_keeps_owner(){let mut r=router();let n=Network::Mainnet;r.start(n,Mode::Daemon,false).unwrap();r.slots.get_mut(&n).unwrap().sample.as_mut().unwrap().1=Instant::now()-Duration::from_secs(11);let v=r.view(n);assert_eq!(v.phase,Phase::Uncertain);assert!(!v.rpc_attached);assert!(r.start(n,Mode::Daemon,false).is_err());assert!(r.refresh(n).unwrap().rpc_attached);}
 #[test]fn sync_requires_peers_and_fresh_rpc(){let mut r=router();let n=Network::Tn10;r.owner.synced.set(true);assert!(!r.start(n,Mode::Daemon,false).unwrap().synced);r.owner.peers.set(2);assert!(r.refresh(n).unwrap().synced);r.owner.poll_fail.set(true);assert!(r.refresh(n).is_err());assert!(!r.view(n).synced);}
 #[test]fn passive_requires_distinct_pinned_wrapper_and_authorized_network(){
  let root=std::env::temp_dir().join(format!("kgw-passive-routing-{}",uuid::Uuid::new_v4()));std::fs::create_dir_all(&root).unwrap();
  let path=root.join("windows-passive-sync-host.exe");std::fs::write(&path,b"routing fixture never executed").unwrap();let digest=crate::worker_ipc::sha256_file(&path).unwrap();
  let mut r=router();let mut p=catalog().remove(&Network::Mainnet).unwrap();p.manifest.family="mainline".into();p.manifest.wrapper=ArtifactPin{path,sha256:digest.clone()};
  for n in [Network::Tn13,Network::Tn14]{assert!(r.register_passive(n,p.clone(),&digest).is_err())}
  assert!(r.register_passive(Network::Mainnet,p.clone(),&"0".repeat(64)).is_err());
  r.register_passive(Network::Mainnet,p.clone(),&digest).unwrap();assert!(r.register_passive(Network::Mainnet,p,&digest).is_err());
  assert!(r.start(Network::Tn10,Mode::PassiveSync,false).is_err());assert!(r.start(Network::Mainnet,Mode::PassiveSync,true).is_err());
  assert!(r.start(Network::Mainnet,Mode::PassiveSync,false).unwrap().rpc_attached);assert_eq!(r.owner.starts.get(),1);assert!(r.start(Network::Mainnet,Mode::Daemon,false).is_err());assert!(r.stop(Network::Mainnet).is_ok());std::fs::remove_dir_all(root).unwrap();
 }
 #[test]fn local_route_requires_explicit_remote_detach(){
  use crate::secure_remote_worker::SecurePhase::*;
  assert!(guard_local_start(None).is_ok());assert!(guard_local_start(Some(Detached)).is_ok());
  for phase in [Pending,Verified,Uncertain]{assert!(guard_local_start(Some(phase)).is_err())}
 }
 #[test]fn remote_route_requires_confirmed_local_stop(){
  assert!(guard_remote_attach(Phase::Stopped).is_ok());
  for phase in [Phase::Starting,Phase::Verified,Phase::Uncertain]{assert!(guard_remote_attach(phase).is_err())}
  let mut r=router();let n=Network::Mainnet;r.start(n,Mode::Daemon,false).unwrap();
  r.owner.stop_fail.set(true);assert!(r.stop(n).is_err());assert!(guard_remote_attach(r.view(n).phase).is_err());
  r.owner.stop_fail.set(false);r.stop(n).unwrap();assert!(guard_remote_attach(r.view(n).phase).is_ok());
 }
 #[test]fn future_local_observation_never_ready(){
  let t=Instant::now();let s=Slot{phase:Phase::Verified,sample:Some((Sample{pid:123,synced:true,peers:1},t+Duration::from_secs(1))),error:None};
  let v=s.view(t);assert_eq!(v.phase,Phase::Uncertain);assert!(!v.node_running&&!v.rpc_attached&&!v.synced);
 }
 #[test]fn actual_actor_adapter_no_catalog_and_close(){let root=std::env::temp_dir().join(format!("kgw-desktop-route-{}",uuid::Uuid::new_v4()));let a=root.join("art");let d=root.join("data");std::fs::create_dir_all(&a).unwrap();std::fs::create_dir_all(&d).unwrap();let actor=RuntimeActor::open(a.clone(),d.clone()).unwrap();let mut route=DesktopRuntimeAdapter::new(actor,HashMap::new());let n=Network::Mainnet;assert_eq!(route.view(n).phase,Phase::Stopped);assert!(route.start(n,Mode::Daemon,false).is_err());assert!(route.register_passive(n,catalog().remove(&n).unwrap(),"unapproved").is_err());assert!(route.refresh(n).is_err());assert!(route.stop(n).is_err());assert!(route.secure_attach(n).is_err());route.configure_secure(HashMap::new()).unwrap();assert!(route.configure_secure(HashMap::new()).is_err());assert!(route.secure_attach(n).is_err());assert_eq!(route.secure_status(n).unwrap().phase,crate::secure_remote_worker::SecurePhase::Detached);route.secure_detach(n).unwrap();route.close().unwrap();RuntimeActor::open(a,d).unwrap().close().unwrap();std::fs::remove_dir_all(root).unwrap();}
}
