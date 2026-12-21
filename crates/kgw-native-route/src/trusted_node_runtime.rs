//! Qualification-only link between the managed owner and real Windows RPC witness.
//! Run on a dedicated synchronous Rust worker thread; no UI or IPC claims enter.
#![cfg(all(windows,feature="official-kaspa-runtime-mainline"))]
use crate::{managed_worker::ManagedRuntime,worker_admission::NodeEpoch,worker_ipc::WorkerManifest,worker_supervisor::Network,windows_rpc_witness_adapter::{PinnedEngine,WindowsRpcWitness}};
use std::{collections::HashMap,io,net::SocketAddr,path::Path};
fn denied(s:&str)->io::Error{io::Error::other(s)}
fn supported(n:Network,rpc:SocketAddr,experimental:bool)->bool{
 (n!=Network::Tn14||experimental)&&rpc.is_ipv4()&&rpc.ip().is_loopback()&&rpc.port()!=0
}
pub(crate) struct TrustedNodeRuntime{
 runtime:ManagedRuntime,
 // Separate prelaunch pin remains held even if attach fails or start is uncertain.
 pins:HashMap<Network,PinnedEngine>,
 witnesses:HashMap<Network,WindowsRpcWitness>,
}
impl TrustedNodeRuntime{
 pub(crate) fn open(art:&Path,data:&Path)->io::Result<Self>{
  Ok(Self{runtime:ManagedRuntime::open(art,data)?,pins:HashMap::new(),witnesses:HashMap::new()})
 }
 pub(crate) fn start_node(&mut self,n:Network,p:&WorkerManifest,d:&Path,rpc:SocketAddr,experimental:bool)->io::Result<NodeEpoch>{
  if !supported(n,rpc,experimental){return Err(denied("unsupported native RPC network or endpoint"))}
  if self.pins.contains_key(&n){return Err(denied("existing or uncertain ownership"))}
  let prelaunch=PinnedEngine::open(&p.engine.path,&p.engine.sha256)?;
  let witness_pin=PinnedEngine::open(prelaunch.path(),prelaunch.digest())?;
  self.pins.insert(n,prelaunch);
  let e=self.runtime.start_node(n,p,d,rpc,experimental)?;
  let result=(||{
   let (pid,observed)=self.runtime.owned_engine(n,e)?;
   if observed!=rpc{return Err(denied("owned RPC endpoint mismatch"))}
   let SocketAddr::V4(endpoint)=observed else{return Err(denied("IPv4 RPC required"))};
   WindowsRpcWitness::bind(witness_pin,pid,e,n,endpoint)
  })();
  match result{
   Ok(w)=>{self.witnesses.insert(n,w);Ok(e)}
   Err(err)=>{self.runtime.stop_node(n)?;self.pins.remove(&n);Err(err)}
  }
 }
 #[cfg(test)] pub(crate) fn poll(&mut self,n:Network)->io::Result<()>{self.poll_observation(n).map(|_|())}
 pub(crate) fn poll_observation(&mut self,n:Network)->io::Result<crate::worker_admission::VerifiedRpc>{
  let result=if tokio::runtime::Handle::try_current().is_ok(){Err(denied("RPC witness requires dedicated synchronous thread"))}else{
   self.witnesses.get(&n).ok_or_else(||denied("missing native witness")).and_then(|w|w.sample())
  };
  match result{
   Ok(e)=>{self.runtime.observe(n,e.clone())?;Ok(e)},
   Err(err)=>{self.runtime.invalidate(n)?;Err(err)}
  }
 }
 pub(crate) fn unsynced_bridge_probe(&mut self,n:Network,p:&WorkerManifest,d:&Path,mode:crate::worker_admission::BridgeMode,x:bool)->io::Result<()>{
  // Refresh the independent witness immediately before the negative-only test.
  // The same actor owns the ledger; no intervening request can change the observation.
  let observation=self.poll_observation(n)?;
  if observation.synced{return Err(denied("negative-only bridge probe requires an unsynced node; launch forbidden"))}
  self.runtime.start_bridge(n,p,d,mode,true,x)
 }
 pub(crate) fn sweep(&mut self)->io::Result<()>{self.runtime.sweep()}
 pub(crate) fn stop_node(&mut self,n:Network)->io::Result<()>{
  self.runtime.stop_node(n)?;
  self.witnesses.remove(&n);self.pins.remove(&n);Ok(())
 }
 pub(crate) fn close(self)->io::Result<()>{
  let Self{runtime,pins,witnesses}=self;
  let result=runtime.close();
  drop(witnesses);drop(pins);result
 }
}
#[cfg(test)]
mod tests{
 use super::*;
 #[test]fn unsupported_networks_and_endpoints_denied(){
  let local="127.0.0.1:39001".parse().unwrap();
  assert!(supported(Network::Mainnet,local,false));assert!(supported(Network::Tn10,local,false));
  assert!(supported(Network::Tn13,local,false));assert!(!supported(Network::Tn14,local,false));assert!(supported(Network::Tn14,local,true));
  assert!(!supported(Network::Mainnet,"0.0.0.0:39001".parse().unwrap(),false));
  assert!(!supported(Network::Mainnet,"127.0.0.1:0".parse().unwrap(),false));
  assert!(!supported(Network::Mainnet,"[::1]:39001".parse().unwrap(),false));
 }
 #[test]fn empty_runtime_closes_without_leaving_lease(){
  let r=std::env::temp_dir().join(format!("kgw-witness-actor-{}",uuid::Uuid::new_v4()));
  let a=r.join("art");let d=r.join("data");
  std::fs::create_dir_all(&a).unwrap();std::fs::create_dir_all(&d).unwrap();
  let mut run=TrustedNodeRuntime::open(&a,&d).unwrap();
  assert!(run.poll(Network::Mainnet).is_err());run.sweep().unwrap();run.close().unwrap();
  TrustedNodeRuntime::open(&a,&d).unwrap().close().unwrap();
  std::fs::remove_dir_all(r).unwrap();
 }
}
