//! Read-only attachment to an explicitly approved local external RPC process.
//! Not process ownership, not bridge admission, not an off-machine plaintext RPC client.
use crate::{worker_supervisor::Network,worker_ipc::ArtifactPin,windows_rpc_owner::ProcessWitness,windows_rpc_witness_adapter::PinnedEngine};
use std::{io,net::SocketAddrV4,time::{Instant,Duration}};
fn denied(s:&str)->io::Error{io::Error::other(s)}
#[derive(Clone,Debug)]
pub(crate) struct RemoteTarget{network:Network,endpoint:SocketAddrV4,pid:u32,pin:ArtifactPin}
impl RemoteTarget{
 pub(crate) fn new(network:Network,endpoint:SocketAddrV4,pid:u32,pin:ArtifactPin)->io::Result<Self>{
  if !endpoint.ip().is_loopback()||endpoint.port()==0||pid==0||pid==std::process::id()||!pin.path.is_absolute()||pin.sha256.len()!=64||!pin.sha256.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)){return Err(denied("approved local remote target required"))}
  Ok(Self{network,endpoint,pid,pin})
 }
}
#[derive(Debug)]
pub(crate) struct RemoteObservation{at:Instant,pub network_id:String,pub server_version:String,pub synced:bool,pub peers:u64}
#[derive(Debug,PartialEq,Eq)]
pub(crate) struct RemoteView{pub rpc_attached:bool,pub node_running:bool,pub bridge_running:bool,pub synced:bool,pub peers:u64}
impl RemoteObservation{
 pub(crate) fn view(&self)->RemoteView{self.view_at(Instant::now())}
 fn view_at(&self,now:Instant)->RemoteView{
  let fresh=now.checked_duration_since(self.at).is_some_and(|age|age<Duration::from_secs(10));
  RemoteView{rpc_attached:fresh,node_running:false,bridge_running:false,synced:fresh&&self.synced&&self.peers>0,peers:if fresh{self.peers}else{0}}
 }
}
/// Serialized on the dedicated actor thread. There is no lifecycle or admission ledger mutation.
/// The file and process handles are read-only; dropping them never stops the external process.
pub(crate) fn observe(target:RemoteTarget)->io::Result<RemoteObservation>{
 if tokio::runtime::Handle::try_current().is_ok(){return Err(denied("remote witness requires dedicated synchronous owner"))}
 let pin=PinnedEngine::open(&target.pin.path,&target.pin.sha256)?;
 let process=ProcessWitness::attach(target.pid,pin.path())?;
 let rt=tokio::runtime::Builder::new_current_thread().enable_all().build()?;
 let network=match target.network{Network::Mainnet=>kgw_four_network_wire_witness::Network::Mainnet,Network::Tn10=>kgw_four_network_wire_witness::Network::Tn10,Network::Tn13=>kgw_four_network_wire_witness::Network::Tn13,Network::Tn14=>kgw_four_network_wire_witness::Network::Tn14};
 let mut pair=None;
 let o=rt.block_on(kgw_four_network_wire_witness::observe(target.endpoint,network,||{
  let now=process.pair(target.endpoint)?;
  if pair.is_some_and(|old|old!=now){return Err(denied("remote RPC connection changed"))}
  pair=Some(now);Ok(())
 }))?;
 process.ensure_live()?;
 if pair.is_none()||process.image()!=pin.path(){return Err(denied("unverified remote process identity"))}
 Ok(RemoteObservation{at:Instant::now(),network_id:o.network_id,server_version:o.server_version,synced:o.synced,peers:o.connected_peers})
}
#[cfg(test)]mod tests{
 use super::*;use std::path::PathBuf;
 fn pin()->ArtifactPin{ArtifactPin{path:PathBuf::from(r"C:\qualified\kaspad.exe"),sha256:"a".repeat(64)}}
 #[test]fn deny_nonlocal_zero_and_self_target(){for endpoint in ["0.0.0.0:39101","192.0.2.1:39101","127.0.0.1:0"]{assert!(RemoteTarget::new(Network::Mainnet,endpoint.parse().unwrap(),1,pin()).is_err())}for pid in [0,std::process::id()]{assert!(RemoteTarget::new(Network::Mainnet,"127.0.0.1:39101".parse().unwrap(),pid,pin()).is_err())}}
 #[test]fn deny_untrusted_pin(){let mut p=pin();p.sha256="bad".into();assert!(RemoteTarget::new(Network::Mainnet,"127.0.0.1:39101".parse().unwrap(),1,p).is_err());let mut p=pin();p.path=PathBuf::from("relative");assert!(RemoteTarget::new(Network::Mainnet,"127.0.0.1:39101".parse().unwrap(),1,p).is_err())}
 #[test]fn owned_and_bridge_flags_never_claimed(){let o=RemoteObservation{at:Instant::now(),network_id:"mainnet".into(),server_version:"2.3.0".into(),synced:true,peers:2};let v=o.view();assert!(v.rpc_attached&&v.synced);assert!(!v.node_running&&!v.bridge_running);assert_eq!(v.peers,2);assert_eq!(o.network_id,"mainnet");assert_eq!(o.server_version,"2.3.0")}
 #[test]fn stale_observation_never_attached(){let o=RemoteObservation{at:Instant::now(),network_id:"mainnet".into(),server_version:"2.3.0".into(),synced:true,peers:2};let v=o.view_at(o.at+Duration::from_secs(10));assert!(!v.rpc_attached&&!v.node_running&&!v.bridge_running&&!v.synced);assert_eq!(v.peers,0);assert!(!o.view_at(o.at-Duration::from_millis(1)).rpc_attached)}
 #[test]fn missing_file_fails_before_any_rpc(){let mut p=pin();p.path=std::env::temp_dir().join(format!("kgw-absent-{}.exe",uuid::Uuid::new_v4()));let t=RemoteTarget::new(Network::Mainnet,"127.0.0.1:39101".parse().unwrap(),1,p).unwrap();assert!(observe(t).is_err())}
}
