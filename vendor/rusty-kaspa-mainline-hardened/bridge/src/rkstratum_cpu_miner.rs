use crate::kaspaapi::KaspaApi;
use crate::kgw_template_lease::{FencedTemplateLease, WorkEpoch};
use crate::kgw_miner_raw_session::{RawEngineWriter,RawEngineKind};
use crate::prom;
use kaspa_consensus_core::block::Block;
use parking_lot::{Condvar, Mutex};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};

// Native source attribution, enabled only in a scoped local bridge worker.
macro_rules! engine_log {
    ($raw:expr, stderr, $($arg:tt)*) => {{
        if let Some(sink)=(&$raw).as_ref(){sink.emit(format_args!($($arg)*));}
        else if let Some(epoch)=crate::kgw_miner_raw::epoch(){crate::kgw_miner_raw::emit(epoch,"cpu","stderr",format_args!($($arg)*));}
        else{eprintln!($($arg)*);}
    }};
    ($raw:expr, $level:ident, $($arg:tt)*) => {{
        if let Some(sink)=(&$raw).as_ref(){sink.emit(format_args!($($arg)*));}
        else if let Some(epoch)=crate::kgw_miner_raw::epoch(){crate::kgw_miner_raw::emit(epoch,"cpu",stringify!($level),format_args!($($arg)*));}
        else{tracing::$level!($($arg)*);}
    }};
}
// Mirror share_handler's block confirmation behavior so "Blocks" means confirmed BLUE.
const INTERNAL_BLOCK_CONFIRM_RETRY_DELAY: Duration = Duration::from_secs(2);
const INTERNAL_BLOCK_CONFIRM_MAX_ATTEMPTS: usize = 30;

#[cfg(feature = "rkstratum_cpu_miner")]
pub struct InternalMinerMetrics {
    pub hashes_tried: AtomicU64,
    pub blocks_submitted: AtomicU64,
    pub blocks_accepted: AtomicU64,
}

#[cfg(feature = "rkstratum_cpu_miner")]
impl Default for InternalMinerMetrics {
    fn default() -> Self {
        Self { hashes_tried: AtomicU64::new(0), blocks_submitted: AtomicU64::new(0), blocks_accepted: AtomicU64::new(0) }
    }
}

#[derive(Clone)]
pub struct InternalCpuMinerConfig {
    pub enabled: bool,
    pub mining_address: String,
    pub threads: usize,
    pub throttle: Option<Duration>,
    pub template_poll_interval: Duration,
}

struct Work {
    id: u64,
    block: Block,
    pow_state: Arc<kaspa_pow::State>,
    lease: FencedTemplateLease,
}

// Batch unthrottled updates across workers. Flush a partial batch on every
// template switch, cancellation, found block or worker exit.
struct WorkerHashCounter<'a> {
    total: &'a AtomicU64,
    pending: u64,
    batch: u64,
}
impl<'a> WorkerHashCounter<'a> {
    fn new(total: &'a AtomicU64, throttled: bool) -> Self {
        Self { total, pending: 0, batch: if throttled { 1 } else { 256 } }
    }
    fn record(&mut self) {
        self.pending = self.pending.wrapping_add(1);
        if self.pending == self.batch { self.flush(); }
    }
    fn flush(&mut self) {
        if self.pending != 0 {
            self.total.fetch_add(self.pending, Ordering::Relaxed);
            self.pending = 0;
        }
    }
}
impl Drop for WorkerHashCounter<'_> {
    fn drop(&mut self) { self.flush(); }
}

struct WorkSlot {
    work: Option<Work>,
    version: u64,
}

// Readers check a generation counter instead of serializing every hash on the
// template mutex. The mutex and condition variable still own sleeps and wakeups.
struct SharedWork {
    generation: AtomicU64,
    epoch: WorkEpoch,
    slot: Mutex<WorkSlot>,
    cv: Condvar,
}

impl SharedWork {
    fn new() -> Self {
        Self { generation: AtomicU64::new(0), epoch: WorkEpoch::new(), slot: Mutex::new(WorkSlot { work: None, version: 0 }), cv: Condvar::new() }
    }

    fn publish(&self, work: Work, shutdown_flag: &AtomicBool) {
        let mut slot = self.slot.lock();
        if shutdown_flag.load(Ordering::Acquire) || !work.lease.valid_now(&self.epoch) {
            return;
        }
        slot.version = slot.version.wrapping_add(1);
        slot.work = Some(work);
        self.generation.store(slot.version, Ordering::Release);
        self.cv.notify_all();
    }

    fn invalidate(&self) {
        let mut slot = self.slot.lock();
        self.epoch.invalidate();
        self.generation.store(slot.version.wrapping_add(1), Ordering::Release);
        slot.version = slot.version.wrapping_add(1);
        slot.work = None;
        self.cv.notify_all();
    }

    // The predicate and wakeup must share the same mutex, otherwise shutdown
    // can race a worker entering the condition-variable wait.
    fn cancel(&self, shutdown_flag: &AtomicBool) {
        let mut slot = self.slot.lock();
        shutdown_flag.store(true, Ordering::Release);
        self.epoch.invalidate();
        self.generation.store(slot.version.wrapping_add(1), Ordering::Release);
        slot.version = slot.version.wrapping_add(1);
        slot.work = None;
        self.cv.notify_all();
    }

    fn pause_interruptibly(&self, version: u64, duration: Duration, shutdown_flag: &AtomicBool) {
        let mut slot = self.slot.lock();
        if slot.version == version && !shutdown_flag.load(Ordering::Acquire) {
            self.cv.wait_for(&mut slot, duration);
        }
    }

    fn wait_for_update(&self, last_seen: u64, shutdown_flag: &AtomicBool) -> (u64, Option<Work>) {
        let mut slot = self.slot.lock();
        while slot.version == last_seen && !shutdown_flag.load(Ordering::Acquire) {
            self.cv.wait(&mut slot);
        }
        if shutdown_flag.load(Ordering::Acquire) {
            return (last_seen, None);
        }
        (slot.version, slot.work.as_ref().map(|w| Work { id: w.id, block: w.block.clone(), pow_state: Arc::clone(&w.pow_state), lease: w.lease }))
    }


}

/// Owner of exactly one CPU engine. The bridge may keep other engines alive.
/// An explicit stop proof is returned only after every owned worker is joined.
pub struct CpuMinerHandle {
    raw:Option<RawEngineWriter>,
    pub metrics: Arc<InternalMinerMetrics>,
    shutdown_flag: Arc<AtomicBool>,
    work: Arc<SharedWork>,
    workers: Vec<std::thread::JoinHandle<()>>,
    templates: Option<tokio::task::JoinHandle<()>>,
    submit: Option<tokio::task::JoinHandle<Result<(), anyhow::Error>>>,
    watcher: Option<tokio::task::JoinHandle<()>>,
}

impl CpuMinerHandle {
    pub fn request_stop(&self) {
        self.work.cancel(&self.shutdown_flag);
    }

    pub fn has_unexpected_worker_exit(&self) -> bool {
        !self.shutdown_flag.load(Ordering::Acquire)
            && (self.workers.iter().any(|w| w.is_finished())
                || self.templates.as_ref().is_some_and(|w| w.is_finished())
                || self.submit.as_ref().is_some_and(|w| w.is_finished()))
    }

    pub async fn stop_and_join(mut self) -> Result<(), anyhow::Error> {
        self.request_stop();
        let mut failed = false;
        // Preserve the handle across the await: cancellation of stop_and_join
        // must leave Drop able to cancel remaining work, not detach it.
        if let Some(watcher) = self.watcher.as_mut() {
            watcher.abort();
            if watcher.await.is_err_and(|e| !e.is_cancelled()) { failed = true; }
        }
        self.watcher.take();
        if let Some(templates) = self.templates.as_mut() {
            templates.abort();
            if templates.await.is_err_and(|e| !e.is_cancelled()) { failed = true; }
        }
        self.templates.take();
        // Native workers never await an async task; cancellation wakes their waits.
        for worker in self.workers.drain(..) {
            if worker.join().is_err() { failed = true; }
        }
        // All senders are now gone. Allow the bounded, possibly in-flight RPC
        // operation to finish; the submit task also joins its confirmation set.
        if let Some(submit) = self.submit.as_mut() {
            if !matches!(submit.await, Ok(Ok(()))) { failed = true; }
        }
        self.submit.take();
        if failed { return Err(anyhow::anyhow!("CPU owner join reported a worker failure")); }
        engine_log!(self.raw, stderr, "CPU miner joined: hashes={} submitted={} confirmed_blue={}", self.metrics.hashes_tried.load(Ordering::Relaxed), self.metrics.blocks_submitted.load(Ordering::Relaxed), self.metrics.blocks_accepted.load(Ordering::Relaxed));
        Ok(())
    }
}

impl Drop for CpuMinerHandle {
    fn drop(&mut self) {
        self.request_stop();
        // Fallback safety only: Drop does not constitute a graceful stop proof.
        if let Some(w) = &self.watcher { w.abort(); }
        if let Some(w) = &self.templates { w.abort(); }
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
        if let Some(w) = &self.submit { w.abort(); }
    }
}

/// Compatibility entry point for existing callers. New desktop control must
/// use the owned entry point and await stop_and_join explicitly.
pub fn spawn_internal_cpu_miner(
    kaspa_api: Arc<KaspaApi>,
    cfg: InternalCpuMinerConfig,
    shutdown_rx: watch::Receiver<bool>,
) -> Result<Arc<InternalMinerMetrics>, anyhow::Error> {
    let mut legacy_shutdown = shutdown_rx.clone();
    let owner = spawn_owned_internal_cpu_miner(kaspa_api, cfg, shutdown_rx)?;
    let metrics = Arc::clone(&owner.metrics);
    tokio::spawn(async move {
        let _ = legacy_shutdown.wait_for(|v| *v).await;
        if let Err(error) = owner.stop_and_join().await {
            engine_log!(None::<RawEngineWriter>, error, "[InternalMiner] owner shutdown failed: {error}");
        }
    });
    Ok(metrics)
}

pub fn spawn_owned_internal_cpu_miner(
    kaspa_api: Arc<KaspaApi>,
    cfg: InternalCpuMinerConfig,
    shutdown_rx: watch::Receiver<bool>,
) -> Result<CpuMinerHandle, anyhow::Error> {
    spawn_owned_internal_cpu_miner_with_raw(kaspa_api,cfg,shutdown_rx,None)
}

/// Explicit in-process native log writer; legacy callers retain stderr routing.
pub fn spawn_owned_internal_cpu_miner_with_raw(
    kaspa_api: Arc<KaspaApi>,
    cfg: InternalCpuMinerConfig,
    shutdown_rx: watch::Receiver<bool>,
    raw: Option<RawEngineWriter>,
) -> Result<CpuMinerHandle, anyhow::Error> {
    anyhow::ensure!(raw.as_ref().is_none_or(|r|r.kind()==RawEngineKind::Cpu),"CPU raw writer identity mismatch");
    let work = Arc::new(SharedWork::new());
    let shutdown_flag = Arc::new(AtomicBool::new(false));
    let metrics = Arc::new(InternalMinerMetrics::default());
    let mut owner = CpuMinerHandle {
        raw:raw.clone(),
        metrics: Arc::clone(&metrics), shutdown_flag: Arc::clone(&shutdown_flag),
        work: Arc::clone(&work), workers: Vec::new(), templates: None,
        submit: None, watcher: None,
    };
    if !cfg.enabled { return Ok(owner); }
    if cfg.mining_address.trim().is_empty() {
        return Err(anyhow::anyhow!("internal mining address is required when internal cpu miner is enabled"));
    }
    if *shutdown_rx.borrow() || shutdown_rx.has_changed().is_err() {
        return Err(anyhow::anyhow!("CPU owner session is already stopped"));
    }
    let shutdown_flag_threads = Arc::clone(&shutdown_flag);
    let work_shutdown = Arc::clone(&work);
    owner.watcher = Some(tokio::spawn(async move {
        let mut rx = shutdown_rx;
        let _ = rx.wait_for(|v| *v).await;
        work_shutdown.cancel(&shutdown_flag_threads);
    }));
    let metrics_submit = Arc::clone(&metrics);

    let (submit_tx, mut submit_rx) = mpsc::channel::<(Block, FencedTemplateLease)>(16);
    let work_submit = Arc::clone(&work);
    let kaspa_api_submit = Arc::clone(&kaspa_api);
    let shutdown_flag_submit = Arc::clone(&shutdown_flag);
    let submit_raw=raw.clone();
    owner.submit = Some(tokio::spawn(async move {
        let raw=submit_raw;
        let mut confirmations = tokio::task::JoinSet::new();
        let mut confirmation_failed = false;
        while let Some((block, lease)) = submit_rx.recv().await {
            while let Some(result) = confirmations.try_join_next() {
                if result.is_err() {
                    confirmation_failed = true;
                    engine_log!(raw, warn, "[InternalMiner] confirmation task failed");
                }
            }
            if shutdown_flag_submit.load(Ordering::Acquire) {
                break;
            }
            // Queued work cannot extend its original local lease.
            if !lease.valid_now(&work_submit.epoch) { continue; }
            // Fail closed if the RPC synchronization observation is absent or false.
            if !matches!(tokio::time::timeout(Duration::from_secs(3), kaspa_api_submit.is_synced_for_cuda_mining()).await, Ok(Ok(true))) {
                work_submit.invalidate();
                continue;
            }
            if shutdown_flag_submit.load(Ordering::Acquire) {
                break;
            }
            if !lease.valid_now(&work_submit.epoch) { continue; }

            // Capture details for dashboard before moving the block into submit_block.
            let (hash_str, nonce, bluescore) = {
                use kaspa_consensus_core::hashing::header;
                let hash = header::hash(&block.header).to_string();
                (hash, block.header.nonce, block.header.blue_score)
            };

            if shutdown_flag_submit.load(Ordering::Acquire) { break; }
            if !lease.valid_now(&work_submit.epoch) { continue; }
            metrics_submit.blocks_submitted.fetch_add(1, Ordering::Relaxed);
            let res = tokio::time::timeout(Duration::from_secs(5), kaspa_api_submit.submit_block(block)).await;
            match res {
                Ok(Ok(response)) => {
                    if response.report.is_success() {
                        engine_log!(raw, info, "[InternalMiner] block accepted by node");

                        // Confirm BLUE in DAG (same semantics as Stratum workers "Blocks").
                        let kaspa_api_confirm = Arc::clone(&kaspa_api_submit);
                        let metrics_confirm = Arc::clone(&metrics_submit);
                        let shutdown_confirm = Arc::clone(&shutdown_flag_submit);
                        if confirmations.len() >= 32 {
                            engine_log!(raw, warn, "[InternalMiner] confirmation limit reached; result remains unconfirmed");
                            continue;
                        }
                        let raw=raw.clone();
                        confirmations.spawn(async move {
                            for _ in 0..INTERNAL_BLOCK_CONFIRM_MAX_ATTEMPTS {
                                if shutdown_confirm.load(Ordering::Acquire) {
                                    return;
                                }
                                match tokio::time::timeout(Duration::from_secs(3), kaspa_api_confirm.get_current_block_color(&hash_str)).await {
                                    Ok(Ok(true)) => {
                                        if shutdown_confirm.load(Ordering::Acquire) { return; }
                                        metrics_confirm.blocks_accepted.fetch_add(1, Ordering::Relaxed);
                                        prom::record_internal_cpu_recent_block(hash_str, nonce, bluescore);
                                        engine_log!(raw, info, "[InternalMiner] block confirmed BLUE in DAG");
                                        return;
                                    }
                                    _ => {
                                        tokio::time::sleep(INTERNAL_BLOCK_CONFIRM_RETRY_DELAY).await;
                                    }
                                }
                            }
                            engine_log!(raw, info, 
                                "[InternalMiner] block not confirmed blue after {} attempts (not counted as Blocks)",
                                INTERNAL_BLOCK_CONFIRM_MAX_ATTEMPTS
                            );
                        });
                    } else {
                        engine_log!(raw, warn, "[InternalMiner] block rejected by node: {:?}", response.report);
                    }
                }
                Ok(Err(e)) => {
                    let _ = e;
                    engine_log!(raw, warn, "[InternalMiner] no confirmed submission result; not retried");
                }
                Err(_) => {
                    engine_log!(raw, warn, "[InternalMiner] submit_block timed out; outcome unknown, not retried");
                }
            }
        }
        confirmations.abort_all();
        while let Some(result) = confirmations.join_next().await {
            if result.is_err_and(|e| !e.is_cancelled()) {
                confirmation_failed = true;
                engine_log!(raw, warn, "[InternalMiner] confirmation join reported a failure");
            }
        }
        if confirmation_failed {
            return Err(anyhow::anyhow!("CPU confirmation owner reported a task failure"));
        }
        Ok(())
    }));

    let work_publisher = Arc::clone(&work);
    let kaspa_api_templates = Arc::clone(&kaspa_api);
    let mining_address = cfg.mining_address.clone();
    let poll = cfg.template_poll_interval;
    let shutdown_flag_templates = Arc::clone(&shutdown_flag);
    let next_id = Arc::new(AtomicU64::new(0));
    let next_id_templates = Arc::clone(&next_id);
    let template_raw=raw.clone();
    owner.templates = Some(tokio::spawn(async move {
        let raw=template_raw;
        let mut interval = tokio::time::interval(poll);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            if shutdown_flag_templates.load(Ordering::Acquire) {
                break;
            }
            interval.tick().await;
            if shutdown_flag_templates.load(Ordering::Acquire) {
                break;
            }

            // Capture validity before the sync RPC, not after its reply.
            // A concurrent submit-side sync failure can invalidate this check.
            let Some(sync_stamp) = work_publisher.epoch.begin_sync_check() else {
                work_publisher.invalidate();
                break;
            };
            if !matches!(tokio::time::timeout(Duration::from_secs(3), kaspa_api_templates.is_synced_for_cuda_mining()).await, Ok(Ok(true))) {
                work_publisher.invalidate();
                continue;
            }
            if shutdown_flag_templates.load(Ordering::Acquire) { break; }
            let Some(lease) = sync_stamp.issue(&work_publisher.epoch, Instant::now()) else {
                // Discard a superseded positive response; recheck on the next
                // scheduled poll instead of renewing an invalidated epoch.
                continue;
            };
            match tokio::time::timeout(Duration::from_secs(5), kaspa_api_templates.get_block_template(&mining_address, "internal", "")).await {
                Ok(Ok(block)) => {
                    if !lease.valid_now(&work_publisher.epoch) {
                        work_publisher.invalidate();
                        continue;
                    }
                    let id = next_id_templates.fetch_add(1, Ordering::Relaxed);
                    let header = block.header.clone();
                    let pow_state = Arc::new(kaspa_pow::State::new(&header));
                    if lease.valid_now(&work_publisher.epoch) {
                        work_publisher.publish(Work { id, block, pow_state, lease }, &shutdown_flag_templates);
                    } else {
                        work_publisher.invalidate();
                    }
                }
                Ok(Err(e)) => {
                    work_publisher.invalidate();
                    engine_log!(raw, warn, "[InternalMiner] get_block_template failed: {e}");
                }
                Err(_) => {
                    work_publisher.invalidate();
                    engine_log!(raw, warn, "[InternalMiner] get_block_template timed out");
                }
            }
        }
    }));

    let threads = cfg.threads.max(1);
    let throttle = cfg.throttle;
    let found_counter = Arc::new(AtomicU64::new(0));

    for thread_idx in 0..threads {
        let work = Arc::clone(&work);
        let submit_tx = submit_tx.clone();
        let shutdown_flag = Arc::clone(&shutdown_flag);
        let found_counter = Arc::clone(&found_counter);
        let metrics_threads = Arc::clone(&metrics);

        let raw=raw.clone();
        owner.workers.push(std::thread::Builder::new().name(format!("kgw-cpu-{thread_idx}")).spawn(move || {
            let mut last_version = 0u64;
            let mut nonce = thread_idx as u64;
            let mut report_check=0u32;
            let mut report_at=Instant::now();
            let mut last_reported=metrics_threads.hashes_tried.load(Ordering::Relaxed);

            loop {
                if shutdown_flag.load(Ordering::Acquire) {
                    break;
                }

                let (ver, maybe_work) = work.wait_for_update(last_version, &shutdown_flag);
                last_version = ver;

                let Some(w) = maybe_work else {
                    continue;
                };

                let mut counter = WorkerHashCounter::new(&metrics_threads.hashes_tried, throttle.is_some());
                loop {
                    if shutdown_flag.load(Ordering::Acquire) {
                        return;
                    }

                    if work.generation.load(Ordering::Acquire) != last_version { break; }
                    // Check once per existing counter batch (each hash when
                    // throttled). Expired work sleeps until a new generation.
                    if counter.pending == 0 && !w.lease.valid_now(&work.epoch) { break; }
                    let current_nonce = nonce;
                    nonce = nonce.wrapping_add(threads as u64);
                    let (passed, _) = w.pow_state.check_pow(current_nonce);
                    counter.record();
                    if thread_idx==0 {
                        report_check=report_check.wrapping_add(1);
                        if report_check % 16384 == 0 && report_at.elapsed() >= Duration::from_secs(2) {
                            let current=metrics_threads.hashes_tried.load(Ordering::Relaxed);
                            let rate=current.saturating_sub(last_reported) as f64 / report_at.elapsed().as_secs_f64();
                            last_reported=current;
                            engine_log!(raw, stderr, "CPU miner work: total_hashes={} rate={rate:.2} H/s submitted={} confirmed_blue={}", current, metrics_threads.blocks_submitted.load(Ordering::Relaxed), metrics_threads.blocks_accepted.load(Ordering::Relaxed));
                            report_at=Instant::now();
                        }
                    }
                    if passed {
                        let mut header = (*w.block.header).clone();
                        header.nonce = current_nonce;
                        header.finalize();
                        let txs = w.block.transactions.iter().cloned().collect();
                        let mined_block = Block::from_arcs(Arc::new(header), Arc::new(txs));
                        if !shutdown_flag.load(Ordering::Acquire)
                            && work.generation.load(Ordering::Acquire) == last_version
                            && w.lease.valid_now(&work.epoch)
                            && submit_tx.try_send((mined_block, w.lease)).is_ok() {
                            found_counter.fetch_add(1, Ordering::Relaxed);
                        }
                        break;
                    }

                    if let Some(d) = throttle {
                        work.pause_interruptibly(last_version, d, &shutdown_flag);
                    }

                    if shutdown_flag.load(Ordering::Acquire) {
                        return;
                    }


                }
            }
        })?);
    }

    engine_log!(raw, stderr, "CPU native workers initialized: threads={threads}");
    Ok(owner)
}

#[cfg(test)]
mod cpu_lifecycle_tests {
    use super::*;

    // Real, immutable Testnet genesis data for exercising the work handoff.
    // No network client, mining search, or submit_block call is constructed.
    fn fixture_work(lease:FencedTemplateLease,id:u64)->Work {
        let block=Block::from(&kaspa_consensus_core::config::genesis::TESTNET_GENESIS);
        let pow_state=Arc::new(kaspa_pow::State::new(&block.header));
        Work{id,block,pow_state,lease}
    }

    #[test]
    fn v68_invalidated_template_cannot_publish_into_work_slot() {
        let work=SharedWork::new();
        let stop=AtomicBool::new(false);
        let stale=work.epoch.begin_sync_check().unwrap().issue(&work.epoch,Instant::now()).unwrap();
        work.invalidate();
        let after=work.generation.load(Ordering::Acquire);
        work.publish(fixture_work(stale,1),&stop);
        assert_eq!(work.generation.load(Ordering::Acquire),after);
        assert!(work.slot.lock().work.is_none());
        let fresh=work.epoch.begin_sync_check().unwrap().issue(&work.epoch,Instant::now()).unwrap();
        work.publish(fixture_work(fresh,2),&stop);
        assert_ne!(work.generation.load(Ordering::Acquire),after);
        let (version,observed)=work.wait_for_update(after,&stop);
        assert_eq!(version,after+1);
        assert_eq!(observed.unwrap().id,2);
    }

    #[test]
    fn v68_worker_handoff_and_queue_preserve_revoked_lease() {
        let work=SharedWork::new();
        let stop=AtomicBool::new(false);
        let first=work.epoch.begin_sync_check().unwrap().issue(&work.epoch,Instant::now()).unwrap();
        work.publish(fixture_work(first,1),&stop);
        assert_ne!(work.generation.load(Ordering::Acquire),0);
        let (version,observed)=work.wait_for_update(0,&stop);
        let candidate=observed.unwrap();
        assert!(candidate.lease.valid_now(&work.epoch));
        // Exercise the same bounded Tokio channel type as the production submit path.
        let (tx,mut rx)=tokio::sync::mpsc::channel::<(Block,FencedTemplateLease)>(16);
        tx.try_send((candidate.block,candidate.lease)).unwrap();
        work.invalidate();
        let recovered=work.epoch.begin_sync_check().unwrap().issue(&work.epoch,Instant::now()).unwrap();
        work.publish(fixture_work(recovered,2),&stop);
        assert_ne!(work.generation.load(Ordering::Acquire),version);
        let (_,latest)=work.wait_for_update(version,&stop);
        assert!(latest.unwrap().lease.valid_now(&work.epoch));
        let (_,queued)=rx.try_recv().unwrap();
        assert!(!queued.valid_now(&work.epoch));
    }

    #[test]
    fn v68_expired_or_cancelled_work_cannot_enter_slot() {
        let work=SharedWork::new();
        let stop=AtomicBool::new(false);
        let expired_at=Instant::now().checked_sub(Duration::from_secs(11)).unwrap();
        let expired=work.epoch.begin_sync_check().unwrap().issue(&work.epoch,expired_at).unwrap();
        work.publish(fixture_work(expired,1),&stop);
        assert!(work.slot.lock().work.is_none());
        assert_eq!(work.generation.load(Ordering::Acquire),0);
        let fresh=work.epoch.begin_sync_check().unwrap().issue(&work.epoch,Instant::now()).unwrap();
        work.publish(fixture_work(fresh,2),&stop);
        work.cancel(&stop);
        let after=work.generation.load(Ordering::Acquire);
        let late=work.epoch.begin_sync_check().unwrap().issue(&work.epoch,Instant::now()).unwrap();
        work.publish(fixture_work(late,3),&stop);
        assert_eq!(work.generation.load(Ordering::Acquire),after);
        assert!(work.slot.lock().work.is_none());
        assert!(work.wait_for_update(after,&stop).1.is_none());
    }

    #[test]
    fn partial_batches_never_lose_counts() {
        let total=AtomicU64::new(0);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    let mut count=WorkerHashCounter::new(&total,false);
                    for _ in 0..701 { count.record(); }
                });
            }
        });
        assert_eq!(total.load(Ordering::Relaxed),2804);
        let mut count=WorkerHashCounter::new(&total,true);
        count.record();
        assert_eq!(total.load(Ordering::Relaxed),2805);
    }

    #[test]
    fn invalidation_and_shutdown_wake_waiting_cpu_threads() {
        let work=SharedWork::new();
        let stop=AtomicBool::new(false);
        std::thread::scope(|scope| {
            let h=scope.spawn(|| work.wait_for_update(0,&stop).0);
            work.invalidate();
            assert_eq!(h.join().unwrap(),1);
            assert_eq!(work.generation.load(Ordering::Acquire),1);
            let sleeper=scope.spawn(||work.pause_interruptibly(1,Duration::from_secs(10),&stop));
            let start=Instant::now();
            work.cancel(&stop);
            sleeper.join().unwrap();
            assert!(start.elapsed()<Duration::from_secs(2));
            assert!(stop.load(Ordering::Acquire));
            assert_eq!(work.generation.load(Ordering::Acquire),2);
        });
    }
}
