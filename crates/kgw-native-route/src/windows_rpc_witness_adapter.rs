//! Candidate trusted Rust gRPC witness for four pinned networks.
//! The same exact Windows TCP connection must be owned by the pinned
//! process before and after read-only RPC calls. No UI/IPC evidence input.
#![cfg(all(windows,feature="official-kaspa-runtime-mainline"))]
use crate::{worker_admission::{NodeEpoch,VerifiedRpc},worker_supervisor::Network,windows_rpc_owner::ProcessWitness,worker_ipc::sha256_file};

use std::{fs::{File,OpenOptions},io,net::SocketAddrV4,os::windows::fs::OpenOptionsExt,path::{Path,PathBuf}};
fn denied(s:&str)->io::Error{io::Error::other(s)}
/// Must be acquired before child launch, retained until confirmed process exit.
/// Pin path is a trusted manifest path, never an arbitrary UI value.
pub(crate) struct PinnedEngine{path:PathBuf,sha256:String,_lock:File}
impl PinnedEngine{
 pub(crate) fn open(path:&Path,expected:&str)->io::Result<Self>{
  if expected.len()!=64||!expected.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)){return Err(denied("invalid SHA256 pin"))}
  let path=path.canonicalize()?;let lock=OpenOptions::new().read(true).share_mode(1).open(&path)?;
  let observed=sha256_file(&path)?;if observed!=expected{return Err(denied("engine SHA256 mismatch"))}
  Ok(Self{path,sha256:observed,_lock:lock})
 }
 pub(crate) fn path(&self)->&Path{&self.path}
 pub(crate) fn digest(&self)->&str{&self.sha256}
}
pub(crate) struct WindowsRpcWitness{engine:ProcessWitness,pin:PinnedEngine,epoch:NodeEpoch,network:Network,endpoint:SocketAddrV4}
impl WindowsRpcWitness{
 pub(crate) fn bind(pin:PinnedEngine,pid:u32,epoch:NodeEpoch,network:Network,endpoint:SocketAddrV4)->io::Result<Self>{
  if !endpoint.ip().is_loopback()||endpoint.port()==0{return Err(denied("unsupported native RPC witness network or endpoint"))}
  let engine=ProcessWitness::attach(pid,pin.path())?;Ok(Self{engine,pin,epoch,network,endpoint})
 }
 /// Must execute in trusted background actor, not desktop UI thread.
 /// A mismatch/disconnect/timeout must revoke any existing bridge permit.
 pub(crate) fn sample(&self)->io::Result<VerifiedRpc>{
  self.engine.ensure_live()?;
  if self.engine.image()!=self.pin.path(){return Err(denied("engine pin identity mismatch"))}
  let rt=tokio::runtime::Builder::new_current_thread().enable_all().build()?;
  let network=match self.network{Network::Mainnet=>kgw_four_network_wire_witness::Network::Mainnet,Network::Tn10=>kgw_four_network_wire_witness::Network::Tn10,Network::Tn13=>kgw_four_network_wire_witness::Network::Tn13,Network::Tn14=>kgw_four_network_wire_witness::Network::Tn14};
  let mut observed_pair=None;
  let info=rt.block_on(kgw_four_network_wire_witness::observe(self.endpoint,network,||{
   let now=self.engine.pair(self.endpoint)?;
   if let Some(old)=observed_pair{if now!=old{return Err(denied("RPC connection changed"))}}else{observed_pair=Some(now)}
   Ok(())
  }))?;
  self.engine.ensure_live()?;
  if observed_pair.is_none(){return Err(denied("missing OS connection witness"))}
  Ok(VerifiedRpc{epoch:self.epoch,socket_owner_pid:self.engine.pid(),endpoint:self.endpoint.into(),network_id:info.network_id,server_version:info.server_version,synced:info.synced,connected_peers:info.connected_peers})
 }
}
