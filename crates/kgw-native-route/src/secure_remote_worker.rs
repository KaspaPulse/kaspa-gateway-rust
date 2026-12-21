//! Dedicated read-only TLS lane; never blocks the local node/bridge owner actor.
//! No UI credentials, no control commands for a remote node, no bridge permits.
use crate::worker_supervisor::Network;
use kgw_four_network_wire_witness::secure_remote::SecureRemote;
use std::{collections::{HashMap,HashSet},io,sync::{Arc,Mutex,mpsc::{self,SyncSender}},thread,time::{Duration,Instant}};
fn err(s:&str)->io::Error{io::Error::other(s)}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]pub enum SecurePhase{Detached,Pending,Verified,Uncertain}
#[derive(Clone,Debug,PartialEq,Eq)]pub struct SecureView{pub phase:SecurePhase,pub rpc_attached:bool,pub node_running:bool,pub bridge_running:bool,pub synced:bool,pub peers:u64,pub last_error:Option<String>}
#[derive(Clone,Copy)]struct Reading{synced:bool,peers:u64}
trait Source:Send+'static{fn sample(&mut self,n:Network)->io::Result<Reading>;}
struct SecureSource(HashMap<Network,SecureRemote>);
impl Source for SecureSource{
 fn sample(&mut self,n:Network)->io::Result<Reading>{
  let target=self.0.get(&n).ok_or_else(||err("no approved secure remote"))?;
  let wire=match n{Network::Mainnet=>kgw_four_network_wire_witness::Network::Mainnet,Network::Tn10=>kgw_four_network_wire_witness::Network::Tn10,Network::Tn13=>kgw_four_network_wire_witness::Network::Tn13,Network::Tn14=>kgw_four_network_wire_witness::Network::Tn14};
  let rt=tokio::runtime::Builder::new_current_thread().enable_all().build()?;
  let result=rt.block_on(target.observe(wire))?;
  let v=result.status();
  if !v.rpc_attached||v.node_running||v.bridge_running{return Err(err("invalid secure remote observation"))}
  Ok(Reading{synced:v.synced,peers:v.peers})
 }
}
struct Slot{epoch:u64,phase:SecurePhase,reading:Option<(Reading,Instant)>,error:Option<String>}
impl Default for Slot{fn default()->Self{Self{epoch:0,phase:SecurePhase::Detached,reading:None,error:None}}}
impl Slot{
 fn advance(&mut self)->io::Result<u64>{self.epoch=self.epoch.checked_add(1).ok_or_else(||err("remote epoch exhausted"))?;Ok(self.epoch)}
 fn view(&self,now:Instant)->SecureView{
  let fresh=self.reading.filter(|(_,at)|now.checked_duration_since(*at).is_some_and(|d|d<Duration::from_secs(10)));
  let valid=self.phase==SecurePhase::Verified&&fresh.is_some();let stale=self.phase==SecurePhase::Verified&&!valid;
  SecureView{phase:if stale{SecurePhase::Uncertain}else{self.phase},rpc_attached:valid,node_running:false,bridge_running:false,synced:valid&&fresh.is_some_and(|(r,_)|r.synced&&r.peers>0),peers:if valid{fresh.map_or(0,|(r,_)|r.peers)}else{0},last_error:if stale{Some("secure RPC observation expired".into())}else{self.error.clone()}}
 }
}
#[derive(Default)]struct State{closed:bool,slots:HashMap<Network,Slot>}
struct Job{network:Network,epoch:u64}
struct Lane{tx:Option<SyncSender<Job>>,state:Arc<Mutex<State>>,allowed:HashSet<Network>,join:Option<thread::JoinHandle<()>>}
impl Lane{
 fn new(mut source:impl Source,allowed:HashSet<Network>)->io::Result<Self>{
  let state=Arc::new(Mutex::new(State::default()));let inner=state.clone();let(tx,rx)=mpsc::sync_channel::<Job>(4);
  let join=thread::Builder::new().name("kgw-secure-remote-readonly".into()).spawn(move||{
   while let Ok(job)=rx.recv(){
    let active=match inner.lock(){Ok(s)=>!s.closed&&s.slots.get(&job.network).is_some_and(|x|x.epoch==job.epoch&&x.phase==SecurePhase::Pending),Err(_)=>break};
    if !active{continue}
    let result=source.sample(job.network);
    let Ok(mut s)=inner.lock()else{break};if s.closed{break}
    if let Some(slot)=s.slots.get_mut(&job.network).filter(|x|x.epoch==job.epoch&&x.phase==SecurePhase::Pending){
     match result{Ok(v)=>{slot.phase=SecurePhase::Verified;slot.reading=Some((v,Instant::now()));slot.error=None},Err(_)=>{slot.phase=SecurePhase::Uncertain;slot.reading=None;slot.error=Some("secure RPC verification failed".into())}}
    }
   }
  })?;
  Ok(Self{tx:Some(tx),state,allowed,join:Some(join)})
 }
 fn request(&self,n:Network)->io::Result<()>{
  if !self.allowed.contains(&n){return Err(err("secure endpoint not approved"))}
  let mut s=self.state.lock().map_err(|_|err("secure status unavailable"))?;
  if s.closed{return Err(err("secure lane closed"))}
  let slot=s.slots.entry(n).or_default();
  if slot.phase==SecurePhase::Pending{return Err(err("secure observation already pending"))}
  let epoch=slot.advance()?;slot.phase=SecurePhase::Pending;slot.reading=None;slot.error=None;
  if self.tx.as_ref().ok_or_else(||err("secure lane closed"))?.try_send(Job{network:n,epoch}).is_err(){slot.phase=SecurePhase::Uncertain;slot.error=Some("secure lane unavailable or full".into());return Err(err("secure lane unavailable or full"))}
  Ok(())
 }
 fn detach(&self,n:Network)->io::Result<()>{
  let mut s=self.state.lock().map_err(|_|err("secure status unavailable"))?;let slot=s.slots.entry(n).or_default();slot.advance()?;slot.phase=SecurePhase::Detached;slot.reading=None;slot.error=None;Ok(())
 }
 fn view(&self,n:Network)->io::Result<SecureView>{
  let s=self.state.lock().map_err(|_|err("secure status unavailable"))?;Ok(s.slots.get(&n).map_or_else(||Slot::default().view(Instant::now()),|x|x.view(Instant::now())))
 }
 fn close(mut self)->io::Result<()>{
  {let mut s=self.state.lock().map_err(|_|err("secure status unavailable"))?;s.closed=true;s.slots.clear();}
  drop(self.tx.take());self.join.take().ok_or_else(||err("missing secure lane thread"))?.join().map_err(|_|err("secure lane panicked"))
 }
}
impl Drop for Lane{
 fn drop(&mut self){if let Ok(mut s)=self.state.lock(){s.closed=true;s.slots.clear()}drop(self.tx.take());}
}
pub(crate) struct SecureRemoteWorker(Lane);
impl SecureRemoteWorker{
 pub(crate) fn new(catalog:HashMap<Network,SecureRemote>)->io::Result<Self>{let allowed=catalog.keys().copied().collect();Ok(Self(Lane::new(SecureSource(catalog),allowed)?))}
 pub(crate) fn request(&self,n:Network)->io::Result<()>{self.0.request(n)}
 pub(crate) fn detach(&self,n:Network)->io::Result<()>{self.0.detach(n)}
 pub(crate) fn view(&self,n:Network)->io::Result<SecureView>{self.0.view(n)}
 pub(crate) fn close(self)->io::Result<()>{self.0.close()}
}
#[cfg(test)]mod tests{
 use super::*;
 struct Controlled{begin:SyncSender<Network>,finish:mpsc::Receiver<io::Result<Reading>>}
 impl Source for Controlled{fn sample(&mut self,n:Network)->io::Result<Reading>{self.begin.send(n).map_err(|_|err("fixture closed"))?;self.finish.recv().map_err(|_|err("fixture closed"))?}}
 fn lane()->(Lane,mpsc::Receiver<Network>,SyncSender<io::Result<Reading>>){let(b,started)=mpsc::sync_channel(1);let(done,f)=mpsc::sync_channel(1);(Lane::new(Controlled{begin:b,finish:f},[Network::Mainnet,Network::Tn10].into_iter().collect()).unwrap(),started,done)}
 fn await_phase(l:&Lane,n:Network,p:SecurePhase){let deadline=Instant::now()+Duration::from_secs(2);while l.view(n).unwrap().phase!=p{assert!(Instant::now()<deadline,"phase timeout");thread::sleep(Duration::from_millis(2));}}
 #[test]fn pending_and_verified_no_owner_or_bridge(){let(l,b,f)=lane();let n=Network::Mainnet;l.request(n).unwrap();assert_eq!(b.recv_timeout(Duration::from_secs(2)).unwrap(),n);let v=l.view(n).unwrap();assert_eq!(v.phase,SecurePhase::Pending);assert!(!v.rpc_attached&&!v.node_running&&!v.bridge_running);assert!(l.request(n).is_err());f.send(Ok(Reading{synced:true,peers:2})).unwrap();await_phase(&l,n,SecurePhase::Verified);let v=l.view(n).unwrap();assert!(v.rpc_attached&&v.synced&&!v.node_running&&!v.bridge_running);l.close().unwrap();}
 #[test]fn detach_discards_inflight_result(){let(l,b,f)=lane();let n=Network::Mainnet;l.request(n).unwrap();b.recv_timeout(Duration::from_secs(2)).unwrap();l.detach(n).unwrap();l.request(n).unwrap();f.send(Ok(Reading{synced:true,peers:9})).unwrap();b.recv_timeout(Duration::from_secs(2)).unwrap();assert!(!l.view(n).unwrap().rpc_attached);f.send(Err(err("second observation rejected"))).unwrap();await_phase(&l,n,SecurePhase::Uncertain);assert!(!l.view(n).unwrap().rpc_attached);l.close().unwrap();}
 #[test]fn stale_and_future_timestamp_never_ready(){let mut s=Slot{epoch:1,phase:SecurePhase::Verified,reading:Some((Reading{synced:true,peers:1},Instant::now())),error:None};let at=s.reading.unwrap().1;assert!(!s.view(at+Duration::from_secs(10)).rpc_attached);assert!(!s.view(at-Duration::from_secs(1)).rpc_attached);s.reading=Some((Reading{synced:true,peers:0},at));assert!(!s.view(at).synced);}
 #[test]fn failure_revokes_previous_status(){let(l,b,f)=lane();let n=Network::Tn10;l.request(n).unwrap();b.recv_timeout(Duration::from_secs(2)).unwrap();f.send(Ok(Reading{synced:true,peers:2})).unwrap();await_phase(&l,n,SecurePhase::Verified);l.request(n).unwrap();b.recv_timeout(Duration::from_secs(2)).unwrap();assert!(!l.view(n).unwrap().rpc_attached);f.send(Err(err("secret error not exposed"))).unwrap();await_phase(&l,n,SecurePhase::Uncertain);let v=l.view(n).unwrap();assert!(!v.rpc_attached&&!v.synced);assert_eq!(v.last_error.as_deref(),Some("secure RPC verification failed"));l.close().unwrap();}
 #[test]fn no_catalog_no_request(){let lane=SecureRemoteWorker::new(HashMap::new()).unwrap();assert!(lane.request(Network::Tn14).is_err());assert_eq!(lane.view(Network::Tn14).unwrap().phase,SecurePhase::Detached);lane.detach(Network::Tn14).unwrap();lane.close().unwrap();}
}
