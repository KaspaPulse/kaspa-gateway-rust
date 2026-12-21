//! Dedicated synchronous owner thread candidate. No UI claim can construct RPC evidence.
//! No production bridge start API is exposed before real-engine qualification.
use crate::{trusted_node_runtime::TrustedNodeRuntime,worker_supervisor::Network,worker_ipc::WorkerManifest,worker_admission::VerifiedRpc};
use std::{collections::VecDeque,io,net::SocketAddr,path::PathBuf,sync::mpsc::{self,SyncSender,RecvTimeoutError},thread,time::{Duration,Instant}};
fn err(s:&str)->io::Error{io::Error::other(s)}
enum Command{
 Start{network:Network,pin:WorkerManifest,data:PathBuf,rpc:SocketAddr,experimental:bool},
 Poll(Network),Stop(Network),Close, #[cfg(test)] Remote(crate::remote_attachment::RemoteTarget),
 Probe{network:Network,pin:WorkerManifest,data:PathBuf,mode:crate::worker_admission::BridgeMode,experimental:bool},
}
enum Reply{Done,Observation(VerifiedRpc),#[cfg(test)] Remote(crate::remote_attachment::RemoteObservation)}
struct Request{command:Command,deadline:Instant,reply:SyncSender<io::Result<Reply>>}
pub(crate) struct RuntimeActor{tx:SyncSender<Request>,join:Option<thread::JoinHandle<io::Result<()>>>}
impl RuntimeActor{
 pub(crate) fn open(art:PathBuf,data:PathBuf)->io::Result<Self>{
  let (tx,rx)=mpsc::sync_channel::<Request>(8);let (ready,answer)=mpsc::sync_channel(1);
  let join=thread::Builder::new().name("kgw-runtime-owner-candidate".into()).spawn(move||{
   let mut rt=match TrustedNodeRuntime::open(&art,&data){Ok(rt)=>rt,Err(e)=>{let _=ready.send(Err(err(&e.to_string())));return Err(e)}};
   if ready.send(Ok(())).is_err(){return rt.close()}
   let mut active=VecDeque::new();let mut next_poll=Instant::now()+Duration::from_secs(2);
   loop{
    // Poll one owned node at a time. Sweep revokes any expired permit.
    if Instant::now()>=next_poll{
     if let Some(n)=active.pop_front(){let _=rt.poll_observation(n);active.push_back(n)}
     if let Err(sweep)=rt.sweep(){
      // Explicitly attempt owned shutdown; if it fails the persistent lease remains fenced.
      return match rt.close(){Ok(())=>Err(sweep),Err(close)=>Err(err(&format!("sweep failed: {sweep}; owned shutdown failed: {close}")))};
     }
     next_poll=Instant::now()+Duration::from_secs(2);
    }
    let req=match rx.recv_timeout(Duration::from_millis(250)){Ok(q)=>q,Err(RecvTimeoutError::Timeout)=>continue,Err(RecvTimeoutError::Disconnected)=>return rt.close()};
    if Instant::now()>=req.deadline{let _=req.reply.send(Err(err("expired request; not executed")));continue}
    let reply=match req.command{
     Command::Start{network,pin,data,rpc,experimental}=>rt.start_node(network,&pin,&data,rpc,experimental).map(|_|{active.push_back(network);Reply::Done}),
     Command::Poll(n)=>rt.poll_observation(n).map(Reply::Observation),
     #[cfg(test)] Command::Remote(target)=>crate::remote_attachment::observe(target).map(Reply::Remote),
     Command::Stop(n)=>rt.stop_node(n).map(|_|{active.retain(|x|*x!=n);Reply::Done}),
     Command::Probe{network,pin,data,mode,experimental}=>rt.unsynced_bridge_probe(network,&pin,&data,mode,experimental).map(|_|Reply::Done),
     Command::Close=>{let result=rt.close();let reply=result.as_ref().map(|_|Reply::Done).map_err(|e|err(&e.to_string()));let _=req.reply.send(reply);return result}
    };let _=req.reply.send(reply);
   }
  })?;
  answer.recv_timeout(Duration::from_secs(10)).map_err(|_|err("owner startup outcome unknown"))??;
  Ok(Self{tx,join:Some(join)})
 }
 fn call(&self,command:Command,timeout:Duration)->io::Result<Reply>{
  let (reply,rx)=mpsc::sync_channel(1);let deadline=Instant::now()+timeout;
  self.tx.try_send(Request{command,deadline,reply}).map_err(|_|err("owner queue unavailable or full"))?;
  rx.recv_timeout(deadline.saturating_duration_since(Instant::now())).map_err(|_|err("owner outcome unknown; retain ownership and reconcile"))?
 }
 pub(crate) fn start_node(&self,n:Network,p:WorkerManifest,d:PathBuf,rpc:SocketAddr,x:bool)->io::Result<()>{self.call(Command::Start{network:n,pin:p,data:d,rpc,experimental:x},Duration::from_secs(180)).map(|_|())}
 pub(crate) fn poll(&self,n:Network)->io::Result<VerifiedRpc>{match self.call(Command::Poll(n),Duration::from_secs(30))?{Reply::Observation(o)=>Ok(o),_=>Err(err("unexpected actor reply"))}}
 #[cfg(test)] pub(crate) fn remote_read(&self,target:crate::remote_attachment::RemoteTarget)->io::Result<crate::remote_attachment::RemoteObservation>{match self.call(Command::Remote(target),Duration::from_secs(30))?{Reply::Remote(o)=>Ok(o),_=>Err(err("unexpected remote reply"))}}
 pub(crate) fn stop_node(&self,n:Network)->io::Result<()>{self.call(Command::Stop(n),Duration::from_secs(90)).map(|_|())}
 pub(crate) fn unsynced_bridge_probe(&self,n:Network,p:WorkerManifest,d:PathBuf,mode:crate::worker_admission::BridgeMode,x:bool)->io::Result<()>{self.call(Command::Probe{network:n,pin:p,data:d,mode,experimental:x},Duration::from_secs(30)).map(|_|())}
 pub(crate) fn close(mut self)->io::Result<()>{
  self.call(Command::Close,Duration::from_secs(180))?;
  self.join.take().ok_or_else(||err("owner thread missing"))?.join().map_err(|_|err("owner thread panicked"))?
 }
}
#[cfg(test)]mod tests{
 use super::*;
 #[test]fn owner_thread_close_releases_lease(){
  let r=std::env::temp_dir().join(format!("kgw-runtime-actor-{}",uuid::Uuid::new_v4()));let a=r.join("art");let d=r.join("data");
  std::fs::create_dir_all(&a).unwrap();std::fs::create_dir_all(&d).unwrap();
  let actor=RuntimeActor::open(a.clone(),d.clone()).unwrap();
  assert!(RuntimeActor::open(a.clone(),d.clone()).is_err());
  assert!(actor.poll(Network::Mainnet).is_err());actor.close().unwrap();
  RuntimeActor::open(a,d).unwrap().close().unwrap();std::fs::remove_dir_all(r).unwrap();
 }
}
