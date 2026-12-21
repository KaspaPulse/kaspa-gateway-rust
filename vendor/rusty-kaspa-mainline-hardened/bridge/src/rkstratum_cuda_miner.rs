//! One bounded native CUDA worker owned by RKStratum; no external miner or Stratum bypass.
use crate::{kaspaapi::KaspaApi, rkstratum_cpu_miner::{InternalCpuMinerConfig,InternalMinerMetrics}};
use std::sync::{Arc,Mutex};
#[cfg(target_os="windows")]
use crate::kgw_template_lease::TemplateLease;
use crate::kgw_miner_raw_session::{RawEngineWriter,RawEngineKind};
use std::sync::atomic::{AtomicBool,Ordering};
use std::time::{Duration,Instant};
use tokio::sync::watch;
use anyhow::{anyhow,bail,ensure,Result};
use kaspa_consensus_core::block::Block;

// A timeout identifies the operation that exceeded its budget. No address,
// endpoint, template, block hash or driver-specific data enters this message.
#[cfg(any(target_os = "windows", test))]
#[derive(Clone, Copy)]
enum CudaPhase {
    Startup,
    SyncBeforeTemplate,
    Template,
    WorkerReply,
    SyncBeforeSubmit,
    Submit,
    Confirm,
}

#[cfg(any(target_os = "windows", test))]
impl CudaPhase {
    fn spec(self) -> (&'static str, Duration) {
        let (name, seconds) = match self {
            Self::Startup => ("worker_startup", 20),
            Self::SyncBeforeTemplate => ("sync_before_template", 3),
            Self::Template => ("block_template", 5),
            Self::WorkerReply => ("worker_reply", 5),
            Self::SyncBeforeSubmit => ("sync_before_submit", 3),
            Self::Submit => ("submit_block", 5),
            Self::Confirm => ("block_confirmation", 3),
        };
        (name, Duration::from_secs(seconds))
    }

    fn timeout_error(self) -> anyhow::Error {
        let (phase, budget) = self.spec();
        let outcome = if matches!(self, Self::Submit) { " submission_outcome=unknown" } else { "" };
        anyhow!("CUDA timeout: phase={phase} timeout_ms={}{outcome}", budget.as_millis())
    }

    async fn wait<F: std::future::Future>(self, future: F) -> Result<F::Output> {
        tokio::time::timeout(self.spec().1, future)
            .await
            .map_err(|_| self.timeout_error())
    }
}

// Native source attribution, enabled only in a scoped local bridge worker.
macro_rules! engine_log {
    ($raw:expr, stderr, $($arg:tt)*) => {{
        if let Some(sink)=(&$raw).as_ref(){sink.emit(format_args!($($arg)*));}
        else if let Some(epoch)=crate::kgw_miner_raw::epoch(){crate::kgw_miner_raw::emit(epoch,"gpu","stderr",format_args!($($arg)*));}
        else{eprintln!($($arg)*);}
    }};
    ($raw:expr, $level:ident, $($arg:tt)*) => {{
        if let Some(sink)=(&$raw).as_ref(){sink.emit(format_args!($($arg)*));}
        else if let Some(epoch)=crate::kgw_miner_raw::epoch(){crate::kgw_miner_raw::emit(epoch,"gpu",stringify!($level),format_args!($($arg)*));}
        else{tracing::$level!($($arg)*);}
    }};
}
pub struct CudaMinerHandle {
    raw:Option<RawEngineWriter>,
    pub metrics:Arc<InternalMinerMetrics>,
    failure:Arc<Mutex<Option<String>>>,
    stop:Arc<AtomicBool>,
    local_stop:watch::Sender<bool>,
    worker:Option<std::thread::JoinHandle<()>>,
    pump:Option<tokio::task::JoinHandle<()>>,
}
impl CudaMinerHandle {
    pub fn failure(&self)->Option<String>{
        self.failure.lock().map(|x|x.clone()).unwrap_or_else(|_|Some("CUDA failure state poisoned".into()))
    }

    pub fn request_stop(&self) {
        self.stop.store(true, Ordering::Release);
        self.local_stop.send_replace(true);
    }

    pub fn has_unexpected_worker_exit(&self) -> bool {
        !self.stop.load(Ordering::Acquire)
            && (self.worker.as_ref().is_some_and(|w| w.is_finished())
                || self.pump.as_ref().is_some_and(|w| w.is_finished()))
    }

    /// Confirm local termination only after the async pump and native worker
    /// have both ended. A previously issued RPC may have an unknown outcome.
    pub async fn stop_and_join(mut self) -> Result<()> {
        self.request_stop();
        let mut failed = false;
        // Wake the pump without aborting an already-issued bounded RPC.
        // Keep ownership in self across await so cancellation of this future
        // still runs Drop with the task handle present.
        if let Some(pump) = self.pump.as_mut() {
            if pump.await.is_err() { failed = true; }
        }
        self.pump.take();
        if let Some(worker) = self.worker.take() {
            if worker.join().is_err() { failed = true; }
        }
        if failed { bail!("CUDA owner join reported a worker failure"); }
        engine_log!(self.raw, stderr, "GPU miner joined: hashes={} submitted={} confirmed_blue={}", self.metrics.hashes_tried.load(Ordering::Relaxed), self.metrics.blocks_submitted.load(Ordering::Relaxed), self.metrics.blocks_accepted.load(Ordering::Relaxed));
        Ok(())
    }
}

impl Drop for CudaMinerHandle {
    fn drop(&mut self) {
        self.request_stop();
        // Fallback cancellation is not a graceful-stop acknowledgement.
        if let Some(pump) = &self.pump { pump.abort(); }
        if let Some(worker) = self.worker.take() {
            if worker.join().is_err() { engine_log!(self.raw, error, "CUDA worker join panicked"); }
        }
    }
}
fn fail(raw:&Option<RawEngineWriter>,slot:&Mutex<Option<String>>,e:impl std::fmt::Display){
    let message=e.to_string();
    engine_log!(raw, stderr, "GPU miner error: {message}");
    if let Ok(mut f)=slot.lock(){*f=Some(message);}
}

#[cfg(not(target_os="windows"))]
pub fn spawn_internal_cuda_miner(_:Arc<KaspaApi>,_:InternalCpuMinerConfig,_:watch::Receiver<bool>)->Result<CudaMinerHandle>{
    bail!("CUDA test backend is supported only on qualified Windows SM75")
}

#[cfg(target_os="windows")]
pub fn spawn_internal_cuda_miner(api:Arc<KaspaApi>,cfg:InternalCpuMinerConfig,shutdown:watch::Receiver<bool>)->Result<CudaMinerHandle>{
    spawn_cuda_bound(api,cfg,shutdown,None,None)
}
#[cfg(not(target_os="windows"))]
pub fn spawn_internal_cuda_miner_for_uuid(_:Arc<KaspaApi>,_:InternalCpuMinerConfig,_:watch::Receiver<bool>,_:String)->Result<CudaMinerHandle>{
    bail!("CUDA test backend requires qualified Windows SM75")
}
#[cfg(target_os="windows")]
pub fn spawn_internal_cuda_miner_for_uuid(api:Arc<KaspaApi>,cfg:InternalCpuMinerConfig,shutdown:watch::Receiver<bool>,uuid:String)->Result<CudaMinerHandle>{
    spawn_internal_cuda_miner_for_uuid_with_raw(api,cfg,shutdown,uuid,None)
}
#[cfg(not(target_os="windows"))]
pub fn spawn_internal_cuda_miner_for_uuid_with_raw(_:Arc<KaspaApi>,_:InternalCpuMinerConfig,_:watch::Receiver<bool>,_:String,_:Option<RawEngineWriter>)->Result<CudaMinerHandle>{
    bail!("CUDA test backend requires qualified Windows SM75")
}
#[cfg(target_os="windows")]
pub fn spawn_internal_cuda_miner_for_uuid_with_raw(api:Arc<KaspaApi>,cfg:InternalCpuMinerConfig,shutdown:watch::Receiver<bool>,uuid:String,raw:Option<RawEngineWriter>)->Result<CudaMinerHandle>{
    ensure!((uuid.starts_with("GPU-")&&uuid.len()==40)||uuid.starts_with("GPU-CL-"),"Invalid qualified GPU identity");
    ensure!(raw.as_ref().is_none_or(|r|r.kind()==RawEngineKind::Gpu),"GPU raw writer identity mismatch");
    spawn_cuda_bound(api,cfg,shutdown,Some(uuid),raw)
}
#[cfg(target_os="windows")]
fn spawn_cuda_bound(api:Arc<KaspaApi>,cfg:InternalCpuMinerConfig,mut shutdown:watch::Receiver<bool>,expected_uuid:Option<String>,raw:Option<RawEngineWriter>)->Result<CudaMinerHandle>{
    
    enum Engine { Cuda(crate::kgw_cuda::Engine), Cl(crate::kgw_opencl::Engine) }
    impl Engine {
        fn new_for_uuid(id:Option<&str>)->Result<Self>{
            match id {Some(s) if s.starts_with("GPU-CL-")=>crate::kgw_opencl::Engine::new(s).map(Self::Cl), _=>crate::kgw_cuda::Engine::new_for_uuid(id).map(Self::Cuda)}
        }
        fn set_work(&mut self,h:&[u8;72],m:&[u8;4096],t:[u8;32])->Result<()>{match self{Self::Cuda(x)=>x.set_work(h,m,t),Self::Cl(x)=>x.set_work(h,m,t)}}
        fn verify_boundary(&mut self,n:u64,h:[u8;32])->Result<()>{match self{Self::Cuda(x)=>x.verify_boundary(n,h),Self::Cl(x)=>x.verify_boundary(n,h)}}
        fn search_batch(&mut self,n:u64,c:u32)->Result<Option<u64>>{match self{Self::Cuda(x)=>x.search_batch(n,c),Self::Cl(x)=>x.search_batch(n,c)}}
    }
    ensure!(cfg.enabled&&!cfg.mining_address.trim().is_empty(),"Explicit enabled GPU miner and reward address required");
    ensure!(cfg.template_poll_interval>=Duration::from_millis(1000),"CUDA public test template interval must be at least 1000ms");
    ensure!(!*shutdown.borrow() && shutdown.has_changed().is_ok(),"CUDA owner session is already stopped");
    let stop=Arc::new(AtomicBool::new(false));
    let (local_stop,mut local_shutdown)=watch::channel(false);
    let failure=Arc::new(Mutex::new(None));
    let metrics=Arc::new(InternalMinerMetrics::default());
    type Job=(Block,TemplateLease,tokio::sync::oneshot::Sender<Result<Option<Block>>>);
    let (tx,rx)=std::sync::mpsc::sync_channel::<Job>(1);
    let (ready_tx,ready_rx)=std::sync::mpsc::sync_channel::<Result<()>>(1);
    let (thread_stop,thread_failure,thread_metrics)=(stop.clone(),failure.clone(),metrics.clone());
    let worker_raw=raw.clone();
    let worker=std::thread::Builder::new().name("kgw-native-gpu".into()).spawn(move||{
        let raw=worker_raw;
        let mut engine=match Engine::new_for_uuid(expected_uuid.as_deref()){
            Ok(e)=>{if ready_tx.send(Ok(())).is_err(){return}e},
            Err(e)=>{let _=ready_tx.send(Err(e));return}
        };
        let mut self_tested=false;
        let mut seed=0x1234_0000_0000_0000u64;
        // Both sizes were verified on the same SM75 PTX. Retain the existing bounded
        // 400 ms search, per-batch stop and thermal guards; qualify the larger batch live.
        let batch=if matches!(&engine,Engine::Cl(_)){16_384u32}else{262_144u32}; let backend=if matches!(&engine,Engine::Cl(_)){"OpenCL"}else{"CUDA"};
        engine_log!(raw, stderr, "{backend} native worker initialized: batch={batch}, search_budget_ms=400");
        while !thread_stop.load(Ordering::Acquire){
            let (block,lease,reply)=match rx.recv_timeout(Duration::from_millis(100)){
                Ok(job)=>job,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)=>continue,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected)=>break,
            };
            let job_started=Instant::now();
            let before=thread_metrics.hashes_tried.load(Ordering::Relaxed);
            let result=(||->Result<Option<Block>>{
                if !lease.valid_now(){return Ok(None)}
                let state=kaspa_pow::State::new(&block.header);
                let (header,matrix,target)=state.cuda_work_constants(&block.header);
                engine.set_work(&header,&matrix,target)?;
                if !self_tested{
                    for nonce in [1u64,2,3,123456,99999999,0x1122334455667788]{
                        engine.verify_boundary(nonce,state.calculate_pow(nonce).to_le_bytes())?;
                    }
                    self_tested=true;
                    engine.set_work(&header,&matrix,target)?;
                    engine_log!(raw, stderr, "{backend} current-template CPU-reference self-test: 12 boundaries passed");
                }
                let start=Instant::now();
                while start.elapsed()<Duration::from_millis(400)&&!thread_stop.load(Ordering::Acquire)&&lease.valid_now(){
                    let solution=engine.search_batch(seed,batch)?;
                    thread_metrics.hashes_tried.fetch_add(u64::from(batch),Ordering::Relaxed);
                    seed=seed.checked_add(u64::from(batch)).ok_or_else(||anyhow!("CUDA nonce range exhausted"))?;
                    if let Some(nonce)=solution{
                        ensure!(state.check_pow(nonce).0,"GPU candidate rejected by current CPU consensus; stopping");
                        if thread_stop.load(Ordering::Acquire)||!lease.valid_now(){return Ok(None)}
                        let mut header=(*block.header).clone();
                        header.nonce=nonce;
                        header.finalize();
                        return Ok(Some(Block::from_arcs(Arc::new(header),Arc::new(block.transactions.iter().cloned().collect()))));
                    }
                }
                Ok(None)
            })();
            let total=thread_metrics.hashes_tried.load(Ordering::Relaxed);
            let outcome=match &result { Ok(Some(_))=>"candidate_found", Ok(None) if thread_stop.load(Ordering::Acquire)=>"cancelled", Ok(None)=>"no_candidate", Err(_)=>"error" };
            let elapsed=job_started.elapsed();
            let rate=total.saturating_sub(before) as f64 / elapsed.as_secs_f64().max(1e-9);
            engine_log!(raw, stderr, "{backend} job finished: outcome={outcome} hashes={} total_hashes={total} elapsed_ms={} rate={rate:.2} H/s", total.saturating_sub(before), elapsed.as_millis());
            if let Err(e)=&result{fail(&raw,&thread_failure,e);thread_stop.store(true,Ordering::Release);}
            let _=reply.send(result);
        }
    })?;
    match ready_rx.recv_timeout(CudaPhase::Startup.spec().1){
        Ok(Ok(()))=>{},
        Ok(Err(e))=>{stop.store(true,Ordering::Release);let _=worker.join();return Err(e)},
        Err(e)=>{
            let error = match e {
                std::sync::mpsc::RecvTimeoutError::Timeout => CudaPhase::Startup.timeout_error(),
                std::sync::mpsc::RecvTimeoutError::Disconnected => anyhow!("CUDA startup failed: {e}"),
            };
            stop.store(true,Ordering::Release);
            let _=worker.join();
            return Err(error);
        }
    }
    if *shutdown.borrow() || shutdown.has_changed().is_err() {
        stop.store(true,Ordering::Release);
        let _=worker.join();
        bail!("CUDA owner session stopped during initialization");
    }
    let (pump_stop,pump_failure,pump_metrics)=(stop.clone(),failure.clone(),metrics.clone());
    let pump_raw=raw.clone();
    let pump=tokio::spawn(async move{
        let raw=pump_raw;
        let result=async{
            let mut interval=tokio::time::interval(cfg.template_poll_interval);
            let mut waiting_for_sync=false;
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            while !pump_stop.load(Ordering::Acquire){
                tokio::select!{
                    _=local_shutdown.wait_for(|v|*v)=>break,
                    _=shutdown.wait_for(|v|*v)=>break,
                    _=interval.tick()=>{},
                }
                if pump_stop.load(Ordering::Acquire)||*shutdown.borrow(){break}
                if !CudaPhase::SyncBeforeTemplate.wait(api.is_synced_for_cuda_mining()).await?? {
                    // In-process and passive nodes must finish sync before mining starts.
                    if !waiting_for_sync { engine_log!(raw, stderr, "GPU mining paused: RPC synchronization not confirmed"); waiting_for_sync=true; }
                    continue;
                }
                if waiting_for_sync { engine_log!(raw, stderr, "GPU mining resumed: RPC synchronization confirmed"); waiting_for_sync=false; }
                let template_started=Instant::now();
                let lease=TemplateLease::new(template_started);
                let template=CudaPhase::Template.wait(api.get_block_template(&cfg.mining_address,"kgw-cuda-internal","")).await??;
                engine_log!(raw, stderr, "GPU template received: rpc_elapsed_ms={}", template_started.elapsed().as_millis());
                if pump_stop.load(Ordering::Acquire)||*shutdown.borrow(){break}
                if !lease.valid_now(){continue}
                let (reply_tx,reply_rx)=tokio::sync::oneshot::channel();
                tx.try_send((template,lease,reply_tx)).map_err(|_|anyhow!("CUDA job queue unavailable"))?;
                let solution=tokio::select!{
                    _=local_shutdown.wait_for(|v|*v)=>break,
                    _=shutdown.wait_for(|v|*v)=>break,
                    r=CudaPhase::WorkerReply.wait(reply_rx)=>r???,
                };
                let Some(block)=solution else{continue};
                if pump_stop.load(Ordering::Acquire)||*shutdown.borrow(){break}
                if !lease.valid_now(){continue}
                // Never submit against a node that has lost sync since issuing the template.
                if !CudaPhase::SyncBeforeSubmit.wait(api.is_synced_for_cuda_mining()).await?? { continue; }
                if pump_stop.load(Ordering::Acquire)||*shutdown.borrow(){break}
                if !lease.valid_now(){continue}
                let hash=kaspa_consensus_core::hashing::header::hash(&block.header).to_string();
                if pump_stop.load(Ordering::Acquire)||*shutdown.borrow(){break}
                if !lease.valid_now(){continue}
                pump_metrics.blocks_submitted.fetch_add(1,Ordering::Relaxed);
                let response=CudaPhase::Submit.wait(api.submit_block(block)).await??;
                if !response.report.is_success(){engine_log!(raw, warn, "GPU block rejected by node: {:?}",response.report);continue}
                // At most one outstanding confirmation, bounded and cancellable.
                for _ in 0..6{
                    if pump_stop.load(Ordering::Acquire)||*shutdown.borrow(){break}
                    let blue=CudaPhase::Confirm.wait(api.get_current_block_color(&hash)).await;
                    if let Err(error) = &blue {
                        // Confirmation remains observational. Keep the bounded loop and
                        // never resubmit a block because its color is unknown.
                        engine_log!(raw, warn, "{error}");
                    }
                    if matches!(blue,Ok(Ok(true))){
                        pump_metrics.blocks_accepted.fetch_add(1,Ordering::Relaxed);
                        engine_log!(raw, info, "GPU block confirmed BLUE: {hash}");break;
                    }
                    tokio::select!{
                        _=local_shutdown.wait_for(|v|*v)=>break,
                        _=shutdown.wait_for(|v|*v)=>break,
                        _=tokio::time::sleep(Duration::from_secs(1))=>{},
                    }
                }
            }
            Ok::<(),anyhow::Error>(())
        }.await;
        if let Err(e)=result{fail(&raw,&pump_failure,e);pump_stop.store(true,Ordering::Release);}
    });
    Ok(CudaMinerHandle{raw,metrics,failure,stop,local_stop,worker:Some(worker),pump:Some(pump)})
}

#[cfg(test)]
mod cuda_phase_tests {
    use super::*;

    #[test]
    fn timeouts_have_distinct_phases_and_preserve_budgets() {
        use CudaPhase::*;
        for (phase, name, ms) in [
            (Startup, "worker_startup", 20000),
            (SyncBeforeTemplate, "sync_before_template", 3000),
            (Template, "block_template", 5000),
            (WorkerReply, "worker_reply", 5000),
            (SyncBeforeSubmit, "sync_before_submit", 3000),
            (Submit, "submit_block", 5000),
            (Confirm, "block_confirmation", 3000),
        ] {
            let suffix = if name == "submit_block" { " submission_outcome=unknown" } else { "" };
            assert_eq!(phase.timeout_error().to_string(),
                format!("CUDA timeout: phase={name} timeout_ms={ms}{suffix}"));
        }
    }

    #[tokio::test]
    async fn completed_rpc_error_is_not_reported_as_a_timeout() {
        let rpc = async { Err::<(), _>("fixture RPC error") };
        let completed = CudaPhase::Template.wait(rpc).await.expect("completed within deadline");
        assert_eq!(completed, Err("fixture RPC error"));
    }
}
