//! Native owner-side command consumer for independent devices.
//! The caller must supply an authenticated owner session and trusted local
//! observations. No transport, automatic start, wallet discovery or node changes.
use crate::independent_miner_control::{Command,EngineId,Limits,Metrics,SafetyGate,StartOutcome,State,StopOutcome};
use crate::independent_miner_mailbox::{ClaimError,GateSample,OwnerMailbox,OwnerObservation};
use crate::independent_miner_session::{OwnerEvent,OwnerScope};
use std::collections::{BTreeMap,VecDeque};
use std::time::{Duration,Instant};

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct Counts {pub hashes:u64,pub submitted:u64,pub confirmed_blue:u64}

// Rolling rate uses only actual counter differences and monotonic elapsed time.
// The zero and unknown states remain distinct. A changed ticket, reset, or stale gap
// never reuses prior measurements. The window is bounded by time and sample count.
fn record_rate_sample(samples:&mut VecDeque<(u64,Instant,Counts)>,ticket:u64,now:Instant,c:Counts)->Option<f64>{
 if let Some((prior_ticket,at,old))=samples.back(){
  if *prior_ticket!=ticket || c.hashes<old.hashes || c.submitted<old.submitted || c.confirmed_blue<old.confirmed_blue || now.checked_duration_since(*at).is_none_or(|age|age==Duration::ZERO||age>Duration::from_secs(6)){samples.clear();}
 }
 samples.push_back((ticket,now,c));
 while samples.len()>64 || (samples.len()>1 && samples.front().is_some_and(|(_,at,_)|now.saturating_duration_since(*at)>Duration::from_secs(3))){samples.pop_front();}
 let (_,at,old)=samples.front()?;
 let elapsed=now.checked_duration_since(*at)?;
 (elapsed>Duration::ZERO&&c.hashes>=old.hashes).then(||(c.hashes-old.hashes) as f64/elapsed.as_secs_f64())
}

/// The backend is the sole owner of real worker handles. A returned error is
/// never interpreted as proof that a worker has stopped.
#[allow(async_fn_in_trait)]
pub trait OwnedEngineBackend {
 fn start(&mut self,engine:&EngineId,limits:Limits)->StartOutcome;
 async fn stop(&mut self,engine:&EngineId)->StopOutcome;
 fn signal_all_stop(&self);
 fn faulted(&self,engine:&EngineId)->bool;
 fn counts(&self,engine:&EngineId)->Option<Counts>;
 async fn shutdown(&mut self)->Result<(),String>;
}
pub struct OwnerDispatcher<B:OwnedEngineBackend>{
 owner:OwnerMailbox,backend:B,scope:OwnerScope,
 previous:BTreeMap<EngineId,VecDeque<(u64,Instant,Counts)>>,
 terminal:bool,
}
impl<B:OwnedEngineBackend> OwnerDispatcher<B>{
 pub fn new(owner:OwnerMailbox,backend:B)->Self{
  let scope=owner.session().scope();
  Self{owner,backend,scope,previous:BTreeMap::new(),terminal:false}
 }
 pub fn observation_at(&self,now:Instant)->OwnerObservation{self.owner.observation_at(now,Duration::from_secs(6))}
 async fn apply(&mut self,commands:Vec<Command>)->Result<(),String>{
  let mut pending=VecDeque::from(commands);
  while let Some(command)=pending.pop_front(){
   let claim=self.owner.claim_command(self.scope,&command,Instant::now());
   let event=match (claim,command){
    (Ok(()),Command::Start{engine,ticket,limits})=>{
     self.previous.remove(&engine);
     let outcome=self.backend.start(&engine,limits);
     OwnerEvent::Started{engine,ticket,outcome}
    }
    (Ok(()),Command::Stop{engine,ticket})=>{
     self.previous.remove(&engine);
     let outcome=self.backend.stop(&engine).await;
     OwnerEvent::Stopped{engine,ticket,outcome}
    }
    (Err(ClaimError::SafetyClosed),Command::Start{engine,ticket,..})=>{
     // An emitted start whose gate expired was never dispatched.
     OwnerEvent::Started{engine,ticket,outcome:StartOutcome::FailedAndGone}
    }
    (Err(e),_)=>return Err(format!("Native command claim refused: {e:?}")),
   };
   let result=self.owner.owner_event(self.scope,event,Instant::now()).map_err(|e|format!("Native outcome reconciliation: {e:?}"))?;
   // Acknowledgement failure must not hide safety-driven cleanup. The caller
   // closes the owner and joins all actual handles on any terminal error.
   if let Err(e)=result.result{return Err(format!("Native outcome rejected: {e:?}"));}
   // Safety stop commands are prioritized over remaining starts.
   for command in result.commands.into_iter().rev(){pending.push_front(command);}
  }
  Ok(())
 }
 async fn tick_inner(&mut self,sample:GateSample)->Result<OwnerObservation,String>{
  let commands=self.owner.poll(Instant::now(),sample).map_err(|e|format!("Native owner poll: {e:?}"))?;
  if !self.owner.start_dispatch_allowed(Instant::now()){self.backend.signal_all_stop();}
  self.apply(commands).await?;
  let ids=self.owner.observation_at(Instant::now(),Duration::from_secs(6)).devices;
  for d in ids {
   let Some(state)=self.owner.session().snapshot(&d.id)else{continue;};
   if state.state!=State::Running{self.previous.remove(&d.id);continue;}
   let event=if self.backend.faulted(&d.id){
    OwnerEvent::Fault{engine:d.id,ticket:state.ticket}
   }else if let Some(c)=self.backend.counts(&d.id){
    if c.confirmed_blue>c.submitted{self.previous.remove(&d.id);continue;}
    let now=Instant::now();
    let rate=record_rate_sample(self.previous.entry(d.id.clone()).or_default(),state.ticket,now,c);
    OwnerEvent::Telemetry{engine:d.id,ticket:state.ticket,at:now,metrics:Metrics{
      hashes:c.hashes,submitted:c.submitted,confirmed_blue:c.confirmed_blue,hashrate_hs:rate}}
   }else{OwnerEvent::Fault{engine:d.id,ticket:state.ticket}};
   let result=self.owner.owner_event(self.scope,event,Instant::now()).map_err(|e|format!("Device observation reconciliation: {e:?}"))?;
   if let Err(e)=result.result{return Err(format!("Device evidence rejected: {e:?}"));}
   self.apply(result.commands).await?;
  }
  Ok(self.observation_at(Instant::now()))
 }
 pub async fn tick(&mut self,sample:GateSample)->Result<OwnerObservation,String>{
  if self.terminal{return Err("Owner terminal; a new authenticated session is required".into());}
  match self.tick_inner(sample).await {
   Ok(v)=>Ok(v),
   Err(e)=>{
    self.terminal=true;self.owner.close_owner();
    match self.backend.shutdown().await{Ok(())=>Err(e),Err(stop)=>Err(format!("{e}; native cleanup uncertain: {stop}"))}
   }
  }
 }
 pub async fn shutdown(mut self)->Result<(),String>{
  self.owner.close_owner();
  self.backend.signal_all_stop();
  let sample=GateSample{observed_at:Instant::now(),gate:SafetyGate::default()};
  let result=if self.terminal{Err("Prior terminal owner failure".into())}else{self.tick_inner(sample).await.map(|_|())};
  // Even if a control-plane transition failed, perform actual native cleanup.
  let cleanup=self.backend.shutdown().await;
  result?;cleanup?;
  let view=self.observation_at(Instant::now());
  if view.devices.iter().any(|d|matches!(d.state,State::Starting|State::Running|State::Stopping|State::StopRequired|State::StopFailed)){
   return Err("Not all device stops were attested; session held".into());
  }
  Ok(())
 }
}

#[cfg(test)]
mod tests{
 use super::*;
 use crate::independent_miner_control::Capability;
 use crate::independent_miner_mailbox::{channel,OperatorMailbox};
 use crate::independent_miner_session::{Network,Operation,OperatorRequest,OwnerSession};
 use std::collections::BTreeSet;
 use std::future::Future;
 use std::task::{Context,Poll,Waker};
 fn run<F:Future>(f:F)->F::Output{
  let mut f=std::pin::pin!(f);let mut c=Context::from_waker(Waker::noop());
  match f.as_mut().poll(&mut c){Poll::Ready(v)=>v,Poll::Pending=>panic!("fixture backend unexpectedly suspended")}
 }
 fn gpu()->EngineId{EngineId::Gpu("GPU-fixture".into())}
 fn scope()->OwnerScope{OwnerScope{network:Network::Testnet10,bridge_epoch:1,worker_pid:42}}
 fn gate()->GateSample{GateSample{observed_at:Instant::now(),gate:SafetyGate{network_allowed:true,identity_verified:true,synchronized:true,observation_fresh:true,bridge_ready:true,operator_session:true}}}
 #[derive(Default)]struct Backend{live:BTreeSet<EngineId>,fault:BTreeSet<EngineId>,events:Vec<(bool,EngineId)>,fail_stop:bool,stop_signals:std::cell::Cell<u32>}
 impl OwnedEngineBackend for Backend{
  fn start(&mut self,id:&EngineId,_:Limits)->StartOutcome{assert!(self.live.insert(id.clone()));self.events.push((true,id.clone()));StartOutcome::Running}
  async fn stop(&mut self,id:&EngineId)->StopOutcome{self.events.push((false,id.clone()));if self.fail_stop{return StopOutcome::Uncertain;}assert!(self.live.remove(id));StopOutcome::Joined}
  fn signal_all_stop(&self){self.stop_signals.set(self.stop_signals.get()+1);}
 fn faulted(&self,id:&EngineId)->bool{self.fault.contains(id)}
  fn counts(&self,id:&EngineId)->Option<Counts>{self.live.contains(id).then_some(Counts{hashes:42,submitted:0,confirmed_blue:0})}
  async fn shutdown(&mut self)->Result<(),String>{if self.fail_stop&&!self.live.is_empty(){return Err("fixture uncertain".into());}self.live.clear();Ok(())}
 }
 fn fixture()->(OperatorMailbox,OwnerDispatcher<Backend>){
  let mut s=OwnerSession::new(scope()).unwrap();
  s.register(EngineId::Cpu,Capability::Cpu{max_threads:12},Limits::Cpu{threads:1}).unwrap();
  s.register(gpu(),Capability::Gpu{qualified:true,duty_control_verified:false},Limits::Gpu{duty_percent:100}).unwrap();
  let (op,owner)=channel(s);(op,OwnerDispatcher::new(owner,Backend::default()))
 }
 fn op(o:&OperatorMailbox,d:&mut OwnerDispatcher<Backend>,seq:u64,operation:Operation){
  let receipt=o.submit(OperatorRequest{scope:scope(),sequence:seq,operation},Instant::now()).unwrap();
  run(d.tick(gate())).unwrap();assert_eq!(receipt.try_receive().unwrap().unwrap().result,Ok(()));
 }
 #[test]fn windowed_rate_is_actual_and_resets_on_identity_or_gap(){
  let start=Instant::now();let mut s=VecDeque::new();let c=|hashes|Counts{hashes,submitted:0,confirmed_blue:0};
  assert_eq!(record_rate_sample(&mut s,1,start,c(0)),None);
  assert_eq!(record_rate_sample(&mut s,1,start+Duration::from_secs(1),c(100)),Some(100.0));
  assert_eq!(record_rate_sample(&mut s,1,start+Duration::from_secs(2),c(100)),Some(50.0));
  assert_eq!(record_rate_sample(&mut s,1,start+Duration::from_secs(4),c(100)),Some(0.0));
  assert_eq!(record_rate_sample(&mut s,2,start+Duration::from_secs(5),c(200)),None);
  assert_eq!(record_rate_sample(&mut s,2,start+Duration::from_secs(12),c(300)),None);
  assert_eq!(record_rate_sample(&mut s,2,start+Duration::from_secs(13),c(10)),None);
 }
 #[test]fn v68_counter_reset_never_reuses_old_rate_window(){
  let t=Instant::now();let mut samples=VecDeque::new();
  let c=|hashes,submitted,confirmed_blue|Counts{hashes,submitted,confirmed_blue};
  assert_eq!(record_rate_sample(&mut samples,1,t,c(100,10,8)),None);
  assert_eq!(record_rate_sample(&mut samples,1,t+Duration::from_secs(1),c(200,11,9)),Some(100.0));
  assert_eq!(record_rate_sample(&mut samples,1,t+Duration::from_secs(2),c(300,10,9)),None);
  assert_eq!(record_rate_sample(&mut samples,1,t+Duration::from_secs(3),c(400,11,8)),None);
  assert_eq!(record_rate_sample(&mut samples,1,t+Duration::from_secs(4),c(400,11,8)),Some(0.0));
 }
 #[test]fn no_implicit_start_and_independent_select_stop(){
  let(o,mut d)=fixture();run(d.tick(gate())).unwrap();assert!(d.backend.live.is_empty());
  op(&o,&mut d,1,Operation::Enable{engine:EngineId::Cpu,enabled:true});
  op(&o,&mut d,2,Operation::Enable{engine:gpu(),enabled:true});assert_eq!(d.backend.live.len(),2);
  op(&o,&mut d,3,Operation::Enable{engine:EngineId::Cpu,enabled:false});
  assert_eq!(d.backend.live,BTreeSet::from([gpu()]));
  op(&o,&mut d,4,Operation::Enable{engine:EngineId::Cpu,enabled:true});assert_eq!(d.backend.live.len(),2);
  op(&o,&mut d,5,Operation::Enable{engine:gpu(),enabled:false});
  assert_eq!(d.backend.live,BTreeSet::from([EngineId::Cpu]));run(d.shutdown()).unwrap();
 }
 #[test]fn stale_gate_disarms_both_and_recovery_never_restarts(){
  let(o,mut d)=fixture();op(&o,&mut d,1,Operation::Select{engines:vec![EngineId::Cpu,gpu()]});
  let mut old=gate();old.observed_at-=Duration::from_secs(4);run(d.tick(old)).unwrap();assert!(d.backend.live.is_empty());assert_eq!(d.backend.stop_signals.get(),1);
  run(d.tick(gate())).unwrap();assert!(d.backend.live.is_empty());
  op(&o,&mut d,2,Operation::Enable{engine:gpu(),enabled:true});o.close();run(d.tick(gate())).unwrap();assert!(d.backend.live.is_empty());run(d.shutdown()).unwrap();
 }
 #[test]fn device_fault_does_not_stop_other_owned_device(){
  let(o,mut d)=fixture();op(&o,&mut d,1,Operation::Select{engines:vec![EngineId::Cpu,gpu()]});
  d.backend.fault.insert(gpu());run(d.tick(gate())).unwrap();assert_eq!(d.backend.live,BTreeSet::from([EngineId::Cpu]));
  assert_eq!(d.owner.session().snapshot(&gpu()).unwrap().state,State::Stopped);run(d.shutdown()).unwrap();
 }
 #[test]fn v68_cpu_fault_disarms_only_cpu_and_requires_new_explicit_start(){
  let(o,mut d)=fixture();
  op(&o,&mut d,1,Operation::Select{engines:vec![EngineId::Cpu,gpu()]});
  d.backend.fault.insert(EngineId::Cpu);
  run(d.tick(gate())).unwrap();
  assert_eq!(d.backend.live,BTreeSet::from([gpu()]));
  assert!(!d.owner.session().snapshot(&EngineId::Cpu).unwrap().requested);
  d.backend.fault.remove(&EngineId::Cpu);
  run(d.tick(gate())).unwrap();
  assert_eq!(d.backend.live,BTreeSet::from([gpu()]));
  op(&o,&mut d,2,Operation::Enable{engine:EngineId::Cpu,enabled:true});
  assert_eq!(d.backend.live.len(),2);
  run(d.shutdown()).unwrap();
 }
 #[test]fn unknown_join_is_not_reported_stopped(){
  let(o,mut d)=fixture();op(&o,&mut d,1,Operation::Enable{engine:gpu(),enabled:true});
  d.backend.fail_stop=true;op(&o,&mut d,2,Operation::Enable{engine:gpu(),enabled:false});
  assert_eq!(d.owner.session().snapshot(&gpu()).unwrap().state,State::StopFailed);assert!(d.backend.live.contains(&gpu()));
  assert!(run(d.shutdown()).is_err());
 }
 #[test]fn first_sample_is_unknown_then_combines_only_owned_current_metrics(){
  let(o,mut d)=fixture();op(&o,&mut d,1,Operation::Select{engines:vec![EngineId::Cpu,gpu()]});
  assert!(d.observation_at(Instant::now()).combined_live_hashrate_hs.is_none());
  let v=run(d.tick(gate())).unwrap();assert_eq!(v.combined_live_hashrate_hs,Some(0.0));
  op(&o,&mut d,2,Operation::Enable{engine:EngineId::Cpu,enabled:false});
  assert!(d.observation_at(Instant::now()).devices.iter().find(|v|v.id==EngineId::Cpu).unwrap().live_metrics.is_none());
  run(d.shutdown()).unwrap();
 }
}
