//! Production admission candidate: no bridge or mining action without a fresh,
//! independently observed, owned node. The RPC evidence producer is trusted
//! internal code, never a deserialized UI/IPC claim. Not yet wired to desktop.
use crate::worker_supervisor::Network;
use std::{collections::HashMap,net::SocketAddr,time::{Duration,Instant}};
const RPC_MAX_AGE:Duration=Duration::from_secs(10);
const PERMIT_MAX_AGE:Duration=Duration::from_secs(3);
#[derive(Clone,Copy,Debug,PartialEq,Eq)] pub(crate) enum BridgeMode{CpuOnly,LocalStratum(SocketAddr)}
#[derive(Clone,Copy,Debug,PartialEq,Eq)] pub(crate) enum GateError{InvalidOwner,DuplicateOwner,WrongSession,WrongNetwork,WrongEndpoint,WrongVersion,InvalidEvidence,NotSynced,Stale,NoConsent,WrongListener,AlreadyIssued,UnknownPermit,Exhausted}
#[derive(Clone,Copy,Debug,PartialEq,Eq)] pub(crate) struct NodeEpoch{network:Network,generation:u64}
#[derive(Clone,Debug)] pub(crate) struct OwnedNode{pub network:Network,pub wrapper_pid:u32,pub engine_pid:u32,pub rpc:SocketAddr,pub artifact_sha256:String}
#[derive(Clone,Debug)] pub(crate) struct VerifiedRpc{pub epoch:NodeEpoch,pub socket_owner_pid:u32,pub endpoint:SocketAddr,pub network_id:String,pub server_version:String,pub synced:bool,pub connected_peers:u64}
#[derive(Clone,Copy,Debug,PartialEq,Eq)] pub(crate) struct BridgePermit{epoch:NodeEpoch,serial:u64,mode:BridgeMode}
struct NodeState{owner:OwnedNode,epoch:NodeEpoch,observation:Option<(Instant,bool,u64)>,pending:Option<(BridgePermit,Instant)>,active_bridge:Option<BridgePermit>,stopping:bool}
#[derive(Default)] pub(crate) struct AdmissionLedger{nodes:HashMap<Network,NodeState>,serial:u64}
fn net_identity(n:Network)->(&'static str,&'static str){match n{Network::Mainnet=>("mainnet","2.3.0"),Network::Tn10=>("testnet-10","2.3.0"),Network::Tn13=>("testnet-13","2.0.1"),Network::Tn14=>("testnet-14","2.3.0")}}
fn valid_hash(s:&str)->bool{s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))}
fn valid_rpc(a:SocketAddr)->bool{a.ip().is_loopback()&&a.port()!=0}
impl AdmissionLedger{
 fn next(&mut self)->Result<u64,GateError>{self.serial=self.serial.checked_add(1).ok_or(GateError::Exhausted)?;Ok(self.serial)}
 pub(crate) fn register(&mut self,owner:OwnedNode)->Result<NodeEpoch,GateError>{
  if owner.wrapper_pid==0||owner.engine_pid==0||owner.wrapper_pid==owner.engine_pid||!valid_rpc(owner.rpc)||!valid_hash(&owner.artifact_sha256){return Err(GateError::InvalidOwner)}
  if self.nodes.contains_key(&owner.network)||self.nodes.values().any(|n|n.owner.rpc==owner.rpc||n.active_bridge.is_some_and(|p|p.mode==BridgeMode::LocalStratum(owner.rpc))||n.pending.is_some_and(|(p,_)|p.mode==BridgeMode::LocalStratum(owner.rpc))||[owner.wrapper_pid,owner.engine_pid].iter().any(|p|*p==n.owner.wrapper_pid||*p==n.owner.engine_pid)){return Err(GateError::DuplicateOwner)}
  let epoch=NodeEpoch{network:owner.network,generation:self.next()?};
  self.nodes.insert(owner.network,NodeState{owner,epoch,observation:None,pending:None,active_bridge:None,stopping:false});Ok(epoch)
 }
 /// Deny all new admits before stopping the active bridge and then its node.
 pub(crate) fn begin_stop(&mut self,epoch:NodeEpoch)->Result<Option<BridgePermit>,GateError>{
  let state=self.nodes.get_mut(&epoch.network).ok_or(GateError::WrongSession)?;if state.epoch!=epoch{return Err(GateError::WrongSession)}
  state.stopping=true;state.pending=None;state.observation=None;Ok(state.active_bridge)
 }
 pub(crate) fn unregister(&mut self,epoch:NodeEpoch)->Result<bool,GateError>{
  if self.nodes.get(&epoch.network).is_none_or(|s|s.epoch!=epoch){return Err(GateError::WrongSession)}
  if self.nodes.get(&epoch.network).unwrap().active_bridge.is_some(){return Err(GateError::AlreadyIssued)} self.nodes.remove(&epoch.network);Ok(false)
 }
 /// Explicit observation loss clears both the permit and freshness immediately.
 pub(crate) fn invalidate(&mut self,epoch:NodeEpoch)->Result<(),GateError>{
  let s=self.nodes.get_mut(&epoch.network).ok_or(GateError::WrongSession)?;
  if s.epoch!=epoch{return Err(GateError::WrongSession)}
  s.observation=None;s.pending=None;Ok(())
 }
 pub(crate) fn observe(&mut self,e:VerifiedRpc)->Result<(),GateError>{self.observe_at(e,Instant::now())}
 fn observe_at(&mut self,e:VerifiedRpc,now:Instant)->Result<(),GateError>{
  let s=self.nodes.get_mut(&e.epoch.network).ok_or(GateError::WrongSession)?;if s.epoch!=e.epoch||s.stopping{return Err(GateError::WrongSession)}
  // Invalid or changed evidence revokes pending permits, never refreshes readiness.
  s.pending=None;s.observation=None;
  if e.socket_owner_pid!=s.owner.engine_pid{return Err(GateError::InvalidEvidence)}
  if e.endpoint!=s.owner.rpc{return Err(GateError::WrongEndpoint)}
  let (id,version)=net_identity(s.owner.network);
  if e.network_id!=id{return Err(GateError::WrongNetwork)}
  if e.server_version!=version&&!e.server_version.starts_with(&format!("{version}-")){return Err(GateError::WrongVersion)}
  s.observation=Some((now,e.synced,e.connected_peers));Ok(())
 }
 fn ready(s:&NodeState,now:Instant)->Result<(),GateError>{
  if s.stopping{return Err(GateError::WrongSession)}let (at,synced,peers)=s.observation.ok_or(GateError::InvalidEvidence)?;
  if now.checked_duration_since(at).is_none_or(|age|age>RPC_MAX_AGE){return Err(GateError::Stale)}
  if !synced||peers==0{return Err(GateError::NotSynced)}Ok(())
 }
 pub(crate) fn permit(&mut self,epoch:NodeEpoch,mode:BridgeMode,manual:bool,experimental:bool)->Result<BridgePermit,GateError>{self.permit_at(epoch,mode,manual,experimental,Instant::now())}
 fn permit_at(&mut self,epoch:NodeEpoch,mode:BridgeMode,manual:bool,experimental:bool,now:Instant)->Result<BridgePermit,GateError>{
  if !manual||epoch.network==Network::Tn14&&!experimental{return Err(GateError::NoConsent)}
  let s=self.nodes.get(&epoch.network).ok_or(GateError::WrongSession)?;if s.epoch!=epoch{return Err(GateError::WrongSession)}
  Self::ready(s,now)?;
  if s.active_bridge.is_some()||s.pending.is_some_and(|(_,at)|now.checked_duration_since(at).is_some_and(|age|age<=PERMIT_MAX_AGE)){return Err(GateError::AlreadyIssued)}
  match (epoch.network,mode){
   (Network::Tn10|Network::Tn13,BridgeMode::CpuOnly)=>(),
   (Network::Mainnet|Network::Tn14,BridgeMode::LocalStratum(a)) if valid_rpc(a)&&self.nodes.values().all(|n|n.owner.rpc!=a&&n.active_bridge.is_none_or(|p|p.mode!=BridgeMode::LocalStratum(a))&&n.pending.is_none_or(|(p,at)|now.checked_duration_since(at).is_some_and(|age|age>PERMIT_MAX_AGE)||p.mode!=BridgeMode::LocalStratum(a)))=>(),
   _=>return Err(GateError::WrongListener)
  }
  let permit=BridgePermit{epoch,serial:self.next()?,mode};
  self.nodes.get_mut(&epoch.network).unwrap().pending=Some((permit,now));Ok(permit)
 }
 pub(crate) fn consume(&mut self,p:BridgePermit)->Result<BridgeMode,GateError>{self.consume_at(p,Instant::now())}
 fn consume_at(&mut self,p:BridgePermit,now:Instant)->Result<BridgeMode,GateError>{
  let s=self.nodes.get_mut(&p.epoch.network).ok_or(GateError::WrongSession)?;if s.epoch!=p.epoch{return Err(GateError::WrongSession)}
  let (issued,at)=s.pending.ok_or(GateError::UnknownPermit)?;if issued!=p{return Err(GateError::UnknownPermit)}s.pending=None;
  if now.checked_duration_since(at).is_none_or(|age|age>PERMIT_MAX_AGE){return Err(GateError::Stale)}
  Self::ready(s,now)?;if s.active_bridge.is_some(){return Err(GateError::AlreadyIssued)}
  s.active_bridge=Some(p);Ok(p.mode)
 }
 pub(crate) fn finish_bridge(&mut self,p:BridgePermit)->Result<(),GateError>{
  let s=self.nodes.get_mut(&p.epoch.network).ok_or(GateError::WrongSession)?;if s.epoch!=p.epoch||s.active_bridge!=Some(p){return Err(GateError::UnknownPermit)}s.active_bridge=None;Ok(())
 }
 /// Active bridges whose parent node evidence is stale/invalid/unsynced MUST
 /// be stopped using their owned process handles; this function never kills by PID.
 pub(crate) fn bridges_to_stop(&self)->Vec<BridgePermit>{self.bridges_to_stop_at(Instant::now())}
 fn bridges_to_stop_at(&self,now:Instant)->Vec<BridgePermit>{self.nodes.values().filter_map(|s|s.active_bridge.filter(|_|Self::ready(s,now).is_err())).collect()}
}
#[cfg(test)]mod tests{
 use super::*;
 fn owner(n:Network,id:u32,port:u16)->OwnedNode{OwnedNode{network:n,wrapper_pid:id,engine_pid:id+1,rpc:SocketAddr::from(([127,0,0,1],port)),artifact_sha256:"a".repeat(64)}}
 fn setup(n:Network)->(AdmissionLedger,NodeEpoch,VerifiedRpc,Instant){let mut l=AdmissionLedger::default();let o=owner(n,10,39001);let (id,v)=net_identity(n);let e=l.register(o.clone()).unwrap();let rpc=VerifiedRpc{epoch:e,socket_owner_pid:o.engine_pid,endpoint:o.rpc,network_id:id.into(),server_version:v.into(),synced:true,connected_peers:1};(l,e,rpc,Instant::now())}
 fn stratum()->BridgeMode{BridgeMode::LocalStratum("127.0.0.1:39002".parse().unwrap())}
 #[test]fn handshake_without_rpc_denied(){let(mut l,e,_,t)=setup(Network::Mainnet);assert_eq!(l.permit_at(e,stratum(),true,false,t),Err(GateError::InvalidEvidence));}
 #[test]fn unsynced_or_zero_peer_denied(){let(mut l,e,mut r,t)=setup(Network::Mainnet);r.synced=false;l.observe_at(r.clone(),t).unwrap();assert_eq!(l.permit_at(e,stratum(),true,false,t),Err(GateError::NotSynced));r.synced=true;r.connected_peers=0;l.observe_at(r,t).unwrap();assert_eq!(l.permit_at(e,stratum(),true,false,t),Err(GateError::NotSynced));}
 #[test]fn wrong_network_version_pid_endpoint_fail_closed(){let(mut l,e,r,t)=setup(Network::Mainnet);for k in 0..4{l.observe_at(r.clone(),t).unwrap();let mut bad=r.clone();match k{0=>bad.network_id="testnet-14".into(),1=>bad.server_version="2.0.1".into(),2=>bad.socket_owner_pid=100,_=>bad.endpoint="127.0.0.1:40000".parse().unwrap()};assert!(l.observe_at(bad,t).is_err());assert_eq!(l.permit_at(e,stratum(),true,false,t),Err(GateError::InvalidEvidence));}}
 #[test]fn stale_observation_denied(){let(mut l,e,r,t)=setup(Network::Mainnet);l.observe_at(r,t).unwrap();assert_eq!(l.permit_at(e,stratum(),true,false,t+Duration::from_secs(11)),Err(GateError::Stale));}
 #[test]fn single_use_and_no_second_bridge(){let(mut l,e,r,t)=setup(Network::Mainnet);l.observe_at(r,t).unwrap();let p=l.permit_at(e,stratum(),true,false,t).unwrap();assert_eq!(l.permit_at(e,stratum(),true,false,t),Err(GateError::AlreadyIssued));assert_eq!(l.consume_at(p,t),Ok(stratum()));assert_eq!(l.consume_at(p,t),Err(GateError::UnknownPermit));assert_eq!(l.permit_at(e,stratum(),true,false,t),Err(GateError::AlreadyIssued));l.finish_bridge(p).unwrap();assert!(l.permit_at(e,stratum(),true,false,t).is_ok());}
 #[test]fn permit_expiry_and_fresh_evidence_revokes(){let(mut l,e,r,t)=setup(Network::Mainnet);l.observe_at(r.clone(),t).unwrap();let p=l.permit_at(e,stratum(),true,false,t).unwrap();assert_eq!(l.consume_at(p,t+Duration::from_secs(4)),Err(GateError::Stale));let p=l.permit_at(e,stratum(),true,false,t).unwrap();l.observe_at(r,t).unwrap();assert_eq!(l.consume_at(p,t),Err(GateError::UnknownPermit));}
 #[test]fn owner_restart_invalidates_previous_generation(){let(mut l,e,r,t)=setup(Network::Mainnet);l.observe_at(r,t).unwrap();let p=l.permit_at(e,stratum(),true,false,t).unwrap();assert_eq!(l.unregister(e),Ok(false));let next=l.register(owner(Network::Mainnet,20,39001)).unwrap();assert_ne!(next,e);assert_eq!(l.consume_at(p,t),Err(GateError::WrongSession));}
 #[test]fn cpu_only_networks_never_stratum(){for n in [Network::Tn10,Network::Tn13]{let(mut l,e,r,t)=setup(n);l.observe_at(r,t).unwrap();assert_eq!(l.permit_at(e,stratum(),true,false,t),Err(GateError::WrongListener));assert!(l.permit_at(e,BridgeMode::CpuOnly,true,false,t).is_ok());}}
 #[test]fn consent_and_pq_opt_in(){let(mut l,e,r,t)=setup(Network::Tn14);l.observe_at(r,t).unwrap();assert_eq!(l.permit_at(e,stratum(),false,true,t),Err(GateError::NoConsent));assert_eq!(l.permit_at(e,stratum(),true,false,t),Err(GateError::NoConsent));assert!(l.permit_at(e,stratum(),true,true,t).is_ok());}
 #[test]fn duplicate_pid_or_rpc_rejected(){let(mut l,_,_,_)=setup(Network::Mainnet);assert_eq!(l.register(owner(Network::Tn10,11,39003)),Err(GateError::DuplicateOwner));assert_eq!(l.register(owner(Network::Tn10,33,39001)),Err(GateError::DuplicateOwner));}
 #[test]fn bridge_listener_conflicts_with_other_rpc_and_pending(){let(mut l,e,r,t)=setup(Network::Mainnet);l.observe_at(r,t).unwrap();let o=owner(Network::Tn14,30,39003);let other=l.register(o.clone()).unwrap();l.observe_at(VerifiedRpc{epoch:other,socket_owner_pid:o.engine_pid,endpoint:o.rpc,network_id:"testnet-14".into(),server_version:"2.3.0".into(),synced:true,connected_peers:1},t).unwrap();assert_eq!(l.permit_at(e,BridgeMode::LocalStratum(o.rpc),true,false,t),Err(GateError::WrongListener));l.permit_at(e,stratum(),true,false,t).unwrap();assert_eq!(l.permit_at(other,stratum(),true,true,t),Err(GateError::WrongListener));}
 #[test]fn active_bridge_revoked_on_bad_evidence_or_staleness(){let(mut l,e,mut r,t)=setup(Network::Mainnet);l.observe_at(r.clone(),t).unwrap();let p=l.permit_at(e,stratum(),true,false,t).unwrap();l.consume_at(p,t).unwrap();assert!(l.bridges_to_stop_at(t).is_empty());assert_eq!(l.register(owner(Network::Tn10,60,39002)),Err(GateError::DuplicateOwner));assert_eq!(l.bridges_to_stop_at(t+Duration::from_secs(11)),vec![p]);r.synced=false;l.observe_at(r,t).unwrap();assert_eq!(l.bridges_to_stop_at(t),vec![p]);assert_eq!(l.unregister(e),Err(GateError::AlreadyIssued));l.finish_bridge(p).unwrap();assert_eq!(l.unregister(e),Ok(false));}
 #[test]fn stopping_node_revokes_pending_and_active_bridge_before_node_release(){let(mut l,e,r,t)=setup(Network::Mainnet);l.observe_at(r.clone(),t).unwrap();let p=l.permit_at(e,stratum(),true,false,t).unwrap();l.consume_at(p,t).unwrap();assert_eq!(l.begin_stop(e),Ok(Some(p)));assert_eq!(l.bridges_to_stop_at(t),vec![p]);assert_eq!(l.observe_at(r,t),Err(GateError::WrongSession));assert_eq!(l.unregister(e),Err(GateError::AlreadyIssued));l.finish_bridge(p).unwrap();assert_eq!(l.permit_at(e,stratum(),true,false,t),Err(GateError::WrongSession));assert_eq!(l.unregister(e),Ok(false));}}
