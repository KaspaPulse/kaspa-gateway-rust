//! Explicit in-process Testnet10 owner: independent actual CPU/CUDA handles.
//! Not an IPC endpoint. Existing read-only GUI/SCM startup never calls this.
use crate::{BridgeInternalCpuMinerSettings,BridgeRuntimeNetwork,BridgeServiceEvent};
use crate::independent_miner_control::{Capability,EngineId,IndependentControl,Limits,SafetyGate,StartOutcome,StopOutcome};
use crate::independent_miner_dispatch::{Counts,OwnedEngineBackend,OwnerDispatcher};
use crate::independent_miner_inventory::{ObservedHardware,register_observed_hardware,cpu_thread_ceiling,current_process_cpu_capacity};
use crate::independent_miner_mailbox::{channel,GateSample,OperatorMailbox,OwnerMailbox,OwnerObservation};
use crate::independent_miner_session::{Network,OwnerScope,OwnerSession};
use kaspa_stratum_bridge_mainline as native;
use native::kgw_miner_raw_session::{RawMinerSession,RawMinerReader,RawEngineKind,MinerRawSnapshot};
use std::collections::BTreeSet;
use std::sync::{Arc,Mutex,atomic::Ordering};
use std::time::{Duration,Instant};
use tokio::sync::watch;

#[derive(Clone)]
pub struct NativeObservation{
 state:Arc<Mutex<Option<(Instant,OwnerObservation)>>>,
 raw:Option<RawMinerReader>,
}
/// Read-only exact local CPU/GPU log pair for the matching scoped owner.
/// No remote log request, generated progress, or engine-start authority.
pub fn read_native_miner_raw_v1(view:&NativeObservation)->Option<MinerRawSnapshot>{
 view.raw.as_ref()?.snapshot()
}

/// The worker's monotonic clock determines freshness, not the UI or pipe.
pub fn read_native_observation_v1(view:&NativeObservation,sequence:u64)->Option<Vec<u8>>{
 use crate::device_status_wire::{DeviceFrame,MAX_FRAME_AGE};
 let (sample_at,mut observation)=view.state.lock().ok()?.clone()?;
 let elapsed=Instant::now().checked_duration_since(sample_at)?;
 if elapsed>MAX_FRAME_AGE||!observation.session_open{return None;}
 for device in &mut observation.devices{
  device.sample_age=device.sample_age.map(|age|age.saturating_add(elapsed));
 }
 DeviceFrame::project(&observation,sequence).ok()?.encode(observation.scope).ok()
}

pub struct Bootstrap{
 owner:OwnerMailbox,
 cpu_threads:u16,
 gpu_id:Option<String>,
 settings:BridgeInternalCpuMinerSettings,
 view:NativeObservation,
 raw:Option<RawMinerSession>,
}
impl Bootstrap{
 pub(crate) fn prepare(event:&BridgeServiceEvent,scope:OwnerScope,hardware:&ObservedHardware,capture_scoped_raw:bool)
 ->Result<(Self,OperatorMailbox,NativeObservation),String>{
  if event.network!=BridgeRuntimeNetwork::Testnet10||scope.network!=Network::Testnet10||
     scope.worker_pid!=std::process::id()||scope.bridge_epoch==0||event.internal_cpu_miner.enabled{
   return Err("Explicit Testnet10 bridge owner with legacy mining disabled required".into());
  }
  let mut settings=event.internal_cpu_miner.clone();
  settings.enabled=true;settings.backend=Some("cpu".into());
  // The address is explicit, checked against Testnet before creating any handle.
  settings.validate_for_network(event.network).map_err(|e|e.to_string())?;
  settings.enabled=false;
  let mut qualifier=IndependentControl::default();
  let inventory=register_observed_hardware(&mut qualifier,hardware).map_err(|e|format!("{e:?}"))?;
  let cpu_threads=cpu_thread_ceiling(hardware.cpu_logical_threads,current_process_cpu_capacity())
   .ok_or("CPU scheduling capacity unavailable; owner preparation refused")?;
  let mut session=OwnerSession::new(scope).map_err(|e|format!("{e:?}"))?;
  session.register(EngineId::Cpu,Capability::Cpu{max_threads:cpu_threads},Limits::Cpu{threads:1}).map_err(|e|format!("{e:?}"))?;
  let mut gpu_id=None;
  if cfg!(windows){
   for id in inventory.registered{
    if let EngineId::Gpu(uuid)=id{
     session.register(EngineId::Gpu(uuid.clone()),Capability::Gpu{qualified:true,duty_control_verified:false},Limits::Gpu{duty_percent:100}).map_err(|e|format!("{e:?}"))?;
     gpu_id=Some(uuid);
    }
   }
  }
  #[cfg(windows)]
  if gpu_id.is_none() && !capture_scoped_raw {
    if let Some(id)=native::opencl_device_id(){
      session.register(EngineId::Gpu(id.clone()),Capability::Gpu{qualified:true,duty_control_verified:false},Limits::Gpu{duty_percent:100}).map_err(|e|format!("{e:?}"))?;
      gpu_id=Some(id);
    }
  }
  let (operator,owner)=channel(session);
  let raw=if capture_scoped_raw{
    Some(RawMinerSession::new(scope.worker_pid,scope.bridge_epoch).map_err(str::to_owned)?)
  }else{None};
  let view=NativeObservation{state:Arc::new(Mutex::new(None)),raw:raw.as_ref().map(RawMinerSession::reader)};
  Ok((Self{owner,cpu_threads,gpu_id,settings,view:view.clone(),raw},operator,view))
 }
 /// Runs only inside the attached native bridge owner thread. Safety evidence
 /// is taken from the *same* KaspaApi used by both real mining handles.
 pub(crate) async fn run(self,api:Arc<native::KaspaApi>,stop:watch::Receiver<bool>)->Result<(),String>{
  self.run_with_gate_policy(api,stop,false).await
 }
 /// Remote scoped owners cannot resume on reconnection or sync recovery.
 /// Stop/join every engine and release the authenticated RPC owner.
 pub(crate) async fn run_scoped(self,api:Arc<native::KaspaApi>,stop:watch::Receiver<bool>)->Result<(),String>{
  self.run_with_gate_policy(api,stop,true).await
 }
 async fn run_with_gate_policy(self,api:Arc<native::KaspaApi>,mut stop:watch::Receiver<bool>,terminal_on_gate_loss:bool)->Result<(),String>{
  let backend=NativeEngineSet{
    api:Arc::clone(&api),stop:stop.clone(),cpu:None,cuda:None,
    uncertain:BTreeSet::new(),cpu_threads:self.cpu_threads,active_cpu_threads:None,
    gpu_id:self.gpu_id,settings:self.settings,raw:self.raw,
  };
  let mut dispatcher=OwnerDispatcher::new(self.owner,backend);
  let result=async{
   loop{
    if *stop.borrow()||stop.has_changed().is_err(){break;}
    let ready=matches!(tokio::time::timeout(Duration::from_millis(1000),api.is_verified_synced_testnet10()).await,Ok(Ok(true)));
    if *stop.borrow()||stop.has_changed().is_err(){break;}
    if terminal_on_gate_loss&&!ready{
        return Err("scoped mining lost authenticated synchronized Testnet10; explicit new owner and engine selection required".into());
    }
    let now=Instant::now();
    let snapshot=dispatcher.tick(GateSample{observed_at:now,gate:SafetyGate{
       network_allowed:true,identity_verified:ready,synchronized:ready,observation_fresh:true,
       bridge_ready:ready,operator_session:!*stop.borrow()
    }}).await?;
    let closed=!snapshot.session_open;
    *self.view.state.lock().map_err(|_|"Native observation lock poisoned")?=Some((now,snapshot));
    if closed{break;}
    tokio::select!{
     _=stop.wait_for(|v|*v)=>break,
     _=tokio::time::sleep(Duration::from_millis(250))=>{}
    }
   }
   Ok::<(),String>(())
  }.await;
  let joined=dispatcher.shutdown().await;
  if let Ok(mut view)=self.view.state.lock(){*view=None;}
  match (result,joined){
   (Ok(()),Ok(()))=>Ok(()),
   (Err(e),Ok(()))|(Ok(()),Err(e))=>Err(e),
   (Err(e),Err(stop))=>Err(format!("{e}; cleanup: {stop}")),
  }
 }
}

struct NativeEngineSet{
 api:Arc<native::KaspaApi>,
 stop:watch::Receiver<bool>,
 cpu:Option<native::CpuMinerHandle>,
 cuda:Option<native::CudaMinerHandle>,
 uncertain:BTreeSet<EngineId>,
 cpu_threads:u16,
 active_cpu_threads:Option<u16>,
 gpu_id:Option<String>,
 settings:BridgeInternalCpuMinerSettings,
 raw:Option<RawMinerSession>,
}
impl NativeEngineSet{
 fn config(&self,id:&EngineId,limits:Limits)->Result<native::InternalCpuMinerConfig,String>{
  let mut s=self.settings.clone();s.enabled=true;
  match (id,limits){
   (EngineId::Cpu,Limits::Cpu{threads}) if threads>0&&cpu_thread_ceiling(self.cpu_threads,current_process_cpu_capacity()).is_some_and(|cap|threads<=cap)=>{
    s.backend=Some("cpu".into());s.threads=Some(threads);
   }
   (EngineId::Gpu(uuid),Limits::Gpu{duty_percent:100}) if self.gpu_id.as_ref()==Some(uuid)=>{
    s.backend=Some("cuda".into());s.threads=Some(1);s.throttle_ms=None;s.template_poll_ms=Some(1000);
   }
   _=>return Err("Unqualified device or limits".into())
  }
  s.validate_for_network(BridgeRuntimeNetwork::Testnet10).map_err(|e|e.to_string())?;
  Ok(native::InternalCpuMinerConfig{enabled:true,mining_address:s.address.unwrap_or_default(),
    threads:usize::from(s.threads.unwrap_or(1)),throttle:s.throttle_ms.map(Duration::from_millis),
    template_poll_interval:Duration::from_millis(s.template_poll_ms.unwrap_or(50))})
 }
 fn metrics(&self,id:&EngineId)->Option<&native::InternalMinerMetrics>{
  match id{
   EngineId::Cpu=>self.cpu.as_ref().map(|h|h.metrics.as_ref()),
   EngineId::Gpu(uuid) if self.gpu_id.as_ref()==Some(uuid)=>self.cuda.as_ref().map(|h|h.metrics.as_ref()),
   _=>None,
  }
 }
}
impl OwnedEngineBackend for NativeEngineSet{
 fn start(&mut self,id:&EngineId,limits:Limits)->StartOutcome{
  if *self.stop.borrow()||self.stop.has_changed().is_err(){return StartOutcome::FailedAndGone;}
  if self.uncertain.contains(id)||self.metrics(id).is_some(){return StartOutcome::OwnershipUncertain;}
  let cfg=match self.config(id,limits){Ok(v)=>v,Err(_)=>return StartOutcome::FailedAndGone};
  let raw=match &mut self.raw{
   Some(session)=>match session.begin(match id{EngineId::Cpu=>RawEngineKind::Cpu,EngineId::Gpu(_)=>RawEngineKind::Gpu}){
    Ok(writer)=>Some(writer),
    Err(_)=>{self.uncertain.insert(id.clone());return StartOutcome::OwnershipUncertain;}
   },
   None=>None,
  };
  let ok=match id{
   EngineId::Cpu=>{
    let threads=cfg.threads as u16;
    native::spawn_owned_internal_cpu_miner_with_raw(Arc::clone(&self.api),cfg,self.stop.clone(),raw).map(|h|{
      self.cpu=Some(h);self.active_cpu_threads=Some(threads);
    })
   },
   EngineId::Gpu(uuid)=>native::spawn_internal_cuda_miner_for_uuid_with_raw(Arc::clone(&self.api),cfg,self.stop.clone(),uuid.clone(),raw).map(|h|self.cuda=Some(h)),
  };
  match ok{
   Ok(())=>StartOutcome::Running,
   Err(e)=>{eprintln!("Independent miner start failed: {e}");self.uncertain.insert(id.clone());StartOutcome::OwnershipUncertain}
  }
 }
 async fn stop(&mut self,id:&EngineId)->StopOutcome{
  let joined=match id{
   EngineId::Cpu=>{
    self.active_cpu_threads=None;
    match self.cpu.take(){Some(h)=>h.stop_and_join().await.is_ok(),None=>false}
   },
   EngineId::Gpu(uuid) if self.gpu_id.as_ref()==Some(uuid)=>match self.cuda.take(){Some(h)=>h.stop_and_join().await.is_ok(),None=>false},
   _=>false,
  };
  if joined&&!self.uncertain.contains(id){StopOutcome::Joined}
  else{self.uncertain.insert(id.clone());StopOutcome::Uncertain}
 }
 fn signal_all_stop(&self){
  if let Some(h)=&self.cpu{h.request_stop();}
  if let Some(h)=&self.cuda{h.request_stop();}
 }
 fn faulted(&self,id:&EngineId)->bool{
  match id{
   EngineId::Cpu=>{
    let capacity=cpu_thread_ceiling(self.cpu_threads,current_process_cpu_capacity());
    if !matches!((self.active_cpu_threads,capacity),(Some(active),Some(cap)) if active<=cap){
     eprintln!("Independent CPU capacity unavailable or reduced below active thread count; stopping owned CPU engine");
     true
    }else{self.cpu.as_ref().is_none_or(|h|h.has_unexpected_worker_exit())}
   },
   EngineId::Gpu(uuid) if self.gpu_id.as_ref()==Some(uuid)=>self.cuda.as_ref().is_none_or(|h|h.failure().is_some()||h.has_unexpected_worker_exit()),
   _=>true,
  }
 }
 fn counts(&self,id:&EngineId)->Option<Counts>{
  let m=self.metrics(id)?;
  // Read accepted before submitted to avoid presenting a concurrently
  // incremented accepted counter against an older submitted counter.
  let confirmed_blue=m.blocks_accepted.load(Ordering::Relaxed);
  let submitted=m.blocks_submitted.load(Ordering::Relaxed);
  Some(Counts{hashes:m.hashes_tried.load(Ordering::Relaxed),submitted,confirmed_blue})
 }
 async fn shutdown(&mut self)->Result<(),String>{
  // Signal both first so one slow join cannot keep the other computing.
  self.signal_all_stop();
  if let Some(id)=self.gpu_id.clone(){if self.cuda.is_some(){let _=self.stop(&EngineId::Gpu(id)).await;}}
  if self.cpu.is_some(){let _=self.stop(&EngineId::Cpu).await;}
  if self.uncertain.is_empty(){Ok(())}else{Err("One or more native joins lack a clean proof".into())}
 }
}
