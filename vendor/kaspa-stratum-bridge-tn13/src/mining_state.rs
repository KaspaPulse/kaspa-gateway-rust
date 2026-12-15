use crate::hasher::KaspaDiff;
use kaspa_consensus_core::block::Block;
use kaspa_hashes::Hash;
use num_bigint::BigUint;
use num_traits::Zero;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;
use tracing::debug;

const MAX_JOBS: u64 = 300;

/// Job structure that holds both the block and the pre-PoW hash
/// The pre-PoW hash is what we send to the ASIC for mining
#[derive(Debug, Clone)]
pub struct Job {
    pub block: Block,
    pub pre_pow_hash: Hash,
}

/// Snapshot validated before advertising a job. Do not accept an unknown,
/// zero, out-of-range or non-finite target/credit.
pub(crate) fn valid_job_difficulty(diff: &KaspaDiff) -> bool {
    diff.diff_value.is_finite()
        && diff.diff_value > 0.0
        && diff.hash_value.is_finite()
        && diff.hash_value > 0.0
        && !diff.target_value.is_zero()
        && diff.target_value.bits() <= 256
}

pub(crate) fn meets_issued_target(pow: &BigUint, diff: &KaspaDiff) -> bool {
    valid_job_difficulty(diff) && pow <= &diff.target_value
}

#[derive(Debug, Clone)]
struct RetainedJob {
    job: Job,
    difficulty: Option<KaspaDiff>,
}

// At most one publication flow per client. Contending refreshes are skipped,
// not queued. No blocking mutex is held across network awaits.
// An owned permit reserves this client before a background task is spawned.
// Cancellation, including before the first poll, releases it through Drop.
pub(crate) struct DispatchPermit(Arc<AtomicBool>);
impl Drop for DispatchPermit {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

// Register before writing notify so an immediate valid submit can resolve
// the job. If publication fails or is cancelled, remove only that exact ID.
pub(crate) struct PendingJob<'a> {
    state: &'a MiningState,
    id: u64,
    committed: bool,
}
impl PendingJob<'_> {
    pub(crate) fn id(&self) -> u64 {
        self.id
    }
    pub(crate) fn commit(mut self) {
        self.committed = true;
    }
}
impl Drop for PendingJob<'_> {
    fn drop(&mut self) {
        if !self.committed {
            self.state.revoke_job(self.id);
        }
    }
}

/// Mining state for a client connection
#[derive(Debug)]
pub struct MiningState {
    // A slot owns its exact ID and block together. Readers cannot observe
    // a replacement block with the previous slot identity.
    jobs: Arc<Mutex<HashMap<u64, (u64, RetainedJob)>>>,
    dispatching: Arc<AtomicBool>,
    job_counter: Arc<Mutex<u64>>,
    big_diff: Arc<Mutex<BigUint>>,
    initialized: Arc<Mutex<bool>>,
    use_big_job: Arc<Mutex<bool>>,
    connect_time: SystemTime,
    stratum_diff: Arc<Mutex<Option<KaspaDiff>>>,
    max_jobs: u16,
    last_header: Arc<Mutex<Option<kaspa_consensus_core::header::Header>>>, // Track previous header for change logging
}

impl MiningState {
    pub fn new() -> Self {
        Self {
            jobs: Arc::new(Mutex::new(HashMap::new())),
            dispatching: Arc::new(AtomicBool::new(false)),
            job_counter: Arc::new(Mutex::new(0)),
            big_diff: Arc::new(Mutex::new(BigUint::zero())),
            initialized: Arc::new(Mutex::new(false)),
            use_big_job: Arc::new(Mutex::new(false)),
            connect_time: SystemTime::now(),
            stratum_diff: Arc::new(Mutex::new(None)),
            max_jobs: MAX_JOBS as u16,
            last_header: Arc::new(Mutex::new(None)),
        }
    }

    /// Add a new job and return its ID
    pub fn add_job(&self, job: Job) -> u64 {
        self.insert_job(job, self.stratum_diff().filter(valid_job_difficulty))
    }

    pub(crate) fn try_dispatch(&self) -> Option<DispatchPermit> {
        self.dispatching
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| DispatchPermit(Arc::clone(&self.dispatching)))
    }

    pub(crate) fn prepare_job(&self, job: Job, difficulty: KaspaDiff) -> Option<PendingJob<'_>> {
        if !valid_job_difficulty(&difficulty) {
            return None;
        }
        let id = self.insert_job(job, Some(difficulty));
        Some(PendingJob { state: self, id, committed: false })
    }

    fn revoke_job(&self, id: u64) {
        let mut jobs = self.jobs.lock();
        let slot = id % MAX_JOBS;
        if jobs.get(&slot).is_some_and(|(issued, _)| *issued == id) {
            jobs.remove(&slot);
        }
    }

    fn insert_job(&self, job: Job, difficulty: Option<KaspaDiff>) -> u64 {
        let mut counter = self.job_counter.lock();
        {
            *counter += 1;
        }
        let idx = *counter;
        let slot = idx % MAX_JOBS;

        let mut jobs = self.jobs.lock();
        if let Some((old_id, _)) = jobs.get(&slot) {
            debug!("Overwriting job at slot {}: old_id={}, new_id={}", slot, old_id, idx);
        }
        jobs.insert(slot, (idx, RetainedJob { job, difficulty }));

        debug!("[JOB STORAGE] Added job ID {} at slot {} (counter now: {})", idx, slot, idx);
        idx
    }

    /// Look up the exact issued ID. A recycled slot is not an alias.
    /// The old compatibility search may inspect explicitly numbered previous
    /// jobs, but cannot resolve a never-issued or overwritten ID by modulo.
    pub fn get_job(&self, id: u64) -> Option<Job> {
        if id == 0 {
            return None;
        }
        self.jobs.lock().get(&(id % MAX_JOBS)).filter(|(stored_id, _)| *stored_id == id).map(|(_, entry)| entry.job.clone())
    }

    /// One atomic lookup retrieves both the exact template and its issued
    /// target. A job without a verified difficulty cannot be credited.
    pub(crate) fn get_job_with_difficulty(&self, id: u64) -> Option<(Job, KaspaDiff)> {
        if id == 0 {
            return None;
        }
        let jobs = self.jobs.lock();
        let (issued, entry) = jobs.get(&(id % MAX_JOBS))?;
        if *issued != id {
            return None;
        }
        let diff = entry.difficulty.as_ref().filter(|d| valid_job_difficulty(d))?;
        Some((entry.job.clone(), diff.clone()))
    }

    /// Get the real job ID at a slot for diagnostics only.
    pub fn get_job_id_at_slot(&self, slot: u64) -> Option<u64> {
        self.jobs.lock().get(&(slot % MAX_JOBS)).map(|(id, _)| *id)
    }

    /// Set the big difficulty (network target)
    pub fn set_big_diff(&self, diff: BigUint) {
        *self.big_diff.lock() = diff;
    }

    /// Get the big difficulty
    pub fn get_big_diff(&self) -> BigUint {
        self.big_diff.lock().clone()
    }

    /// Check if initialized
    pub fn is_initialized(&self) -> bool {
        *self.initialized.lock()
    }

    /// Set initialized
    pub fn set_initialized(&self, initialized: bool) {
        *self.initialized.lock() = initialized;
    }

    /// Check if using big job format
    pub fn use_big_job(&self) -> bool {
        *self.use_big_job.lock()
    }

    /// Set use big job format
    pub fn set_use_big_job(&self, use_big: bool) {
        *self.use_big_job.lock() = use_big;
    }

    /// Get connect time
    pub fn connect_time(&self) -> SystemTime {
        self.connect_time
    }

    /// Get stratum difficulty
    pub fn stratum_diff(&self) -> Option<KaspaDiff> {
        self.stratum_diff.lock().clone()
    }

    /// Set stratum difficulty
    pub fn set_stratum_diff(&self, diff: KaspaDiff) {
        *self.stratum_diff.lock() = Some(diff);
    }

    /// Get max jobs
    pub fn max_jobs(&self) -> u16 {
        self.max_jobs
    }

    /// Get current job counter (for debugging)
    pub fn current_job_counter(&self) -> u64 {
        *self.job_counter.lock()
    }

    /// Get stored job IDs (for debugging)
    pub fn get_stored_job_ids(&self) -> Vec<u64> {
        self.jobs.lock().values().map(|(id, _)| *id).collect()
    }

    /// Get last header
    pub fn get_last_header(&self) -> Option<kaspa_consensus_core::header::Header> {
        self.last_header.lock().clone()
    }

    /// Set last header
    pub fn set_last_header(&self, header: kaspa_consensus_core::header::Header) {
        *self.last_header.lock() = Some(header);
    }
}

impl Default for MiningState {
    fn default() -> Self {
        Self::new()
    }
}

/// Get MiningState from StratumContext
#[allow(non_snake_case)]
pub fn GetMiningState(ctx: &crate::stratum_context::StratumContext) -> Arc<MiningState> {
    // State is now stored directly as Arc<MiningState>, so we can just clone it
    Arc::clone(&ctx.state)
}

#[cfg(test)]
mod exact_identity_tests {
    use super::*;

    fn fixture(id: u64) -> Job {
        let hash = Hash::from_bytes([(id % 251) as u8; 32]);
        Job { block: Block::from_precomputed_hash(hash, vec![]), pre_pow_hash: hash }
    }

    fn difficulty(target: u32, credit: f64) -> KaspaDiff {
        KaspaDiff { target_value: BigUint::from(target), diff_value: credit, hash_value: credit }
    }

    #[test]
    fn issued_job_keeps_target_and_credit_after_vardiff_change() {
        let state = MiningState::new();
        let first = state.prepare_job(fixture(1), difficulty(100, 10.0)).unwrap();
        let first_id = first.id();
        first.commit();
        state.set_stratum_diff(difficulty(10, 100.0));
        let second = state.prepare_job(fixture(2), state.stratum_diff().unwrap()).unwrap();
        let second_id = second.id();
        second.commit();
        let (_, old) = state.get_job_with_difficulty(first_id).unwrap();
        let (_, new) = state.get_job_with_difficulty(second_id).unwrap();
        assert_eq!(old.hash_value, 10.0);
        assert_eq!(new.hash_value, 100.0);
        assert!(meets_issued_target(&BigUint::from(100u32), &old));
        assert!(!meets_issued_target(&BigUint::from(101u32), &old));
        assert!(!meets_issued_target(&BigUint::from(50u32), &new));
        assert!(meets_issued_target(&BigUint::from(50u32), &old));
    }

    #[test]
    fn missing_or_invalid_difficulty_cannot_publish_or_credit() {
        let state = MiningState::new();
        let id = state.add_job(fixture(1));
        assert!(state.get_job_with_difficulty(id).is_none());
        for invalid in [
            difficulty(0, 10.0),
            difficulty(10, f64::NAN),
            difficulty(10, f64::INFINITY),
            difficulty(10, 0.0),
            difficulty(10, -1.0),
            KaspaDiff { target_value: BigUint::from(1u32) << 256usize, ..difficulty(1, 1.0) },
        ] {
            assert!(state.prepare_job(fixture(2), invalid.clone()).is_none());
            assert!(!meets_issued_target(&BigUint::zero(), &invalid));
        }
        assert_eq!(state.current_job_counter(), id);
    }

    #[test]
    fn failed_notification_revokes_only_its_own_job() {
        let state = MiningState::new();
        let pending = state.prepare_job(fixture(1), difficulty(10, 1.0)).unwrap();
        let id = pending.id();
        assert!(state.get_job_with_difficulty(id).is_some());
        drop(pending);
        assert!(state.get_job(id).is_none());
        let pending = state.prepare_job(fixture(2), difficulty(10, 1.0)).unwrap();
        let old_id = pending.id();
        // Artificial slot replacement, even while old send is pending.
        for i in 3..=302 {
            state.add_job(fixture(i));
        }
        drop(pending);
        assert!(state.get_job(old_id).is_none());
        assert!(state.get_job(old_id + MAX_JOBS).is_some());
    }

    #[test]
    fn publication_permit_skips_overlap_and_recovers_on_drop() {
        let state = Arc::new(MiningState::new());
        let permit = state.try_dispatch().unwrap();
        std::thread::scope(|scope| {
            for _ in 0..8 {
                let s = Arc::clone(&state);
                scope.spawn(move || assert!(s.try_dispatch().is_none()));
            }
        });
        drop(permit);
        assert!(state.try_dispatch().is_some());
    }

    #[test]
    fn overwritten_and_future_ids_never_alias_recycled_slots() {
        let state = MiningState::new();
        for id in 1..=601 {
            assert_eq!(state.add_job(fixture(id)), id);
            let oldest = id.saturating_sub(MAX_JOBS - 1).max(1);
            assert_eq!(state.get_job(id).unwrap().pre_pow_hash, fixture(id).pre_pow_hash);
            assert_eq!(state.get_job_id_at_slot(id), Some(id));
            assert!(state.get_job(id + MAX_JOBS).is_none());
            assert!(state.get_job(0).is_none());
            if oldest > 1 {
                assert!(state.get_job(oldest - 1).is_none());
            }
            assert_eq!(state.get_job(oldest).unwrap().pre_pow_hash, fixture(oldest).pre_pow_hash);
            assert!(state.get_stored_job_ids().len() <= MAX_JOBS as usize);
        }
        let mut ids = state.get_stored_job_ids();
        ids.sort_unstable();
        assert_eq!(ids, (302..=601).collect::<Vec<_>>());
        assert!(state.get_job(u64::MAX).is_none());
    }

    #[test]
    fn previous_job_compatibility_never_crosses_retention_boundary() {
        let state = MiningState::new();
        for id in 1..=301 {
            state.add_job(fixture(id));
        }
        assert!(state.get_job(1).is_none());
        assert!(state.get_job(2).is_some());
        assert!(state.get_job(300).is_some());
        assert_eq!(state.get_job(301).unwrap().pre_pow_hash, fixture(301).pre_pow_hash);
        assert!(state.get_job(601).is_none());
        // A clone remains its original immutable template after recycling.
        let retained = state.get_job(2).unwrap();
        state.add_job(fixture(302));
        assert!(state.get_job(2).is_none());
        assert_eq!(retained.pre_pow_hash, fixture(2).pre_pow_hash);
    }

    #[test]
    fn concurrent_replacement_never_returns_another_jobs_template() {
        let state = Arc::new(MiningState::new());
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let barrier = Arc::new(std::sync::Barrier::new(3));
        std::thread::scope(|scope| {
            let writer = Arc::clone(&state);
            let finished = Arc::clone(&done);
            let ready = Arc::clone(&barrier);
            scope.spawn(move || {
                ready.wait();
                for id in 1..=1500 {
                    assert_eq!(writer.add_job(fixture(id)), id);
                }
                finished.store(true, std::sync::atomic::Ordering::Release);
            });
            for _ in 0..2 {
                let reader = Arc::clone(&state);
                let finished = Arc::clone(&done);
                let ready = Arc::clone(&barrier);
                scope.spawn(move || {
                    ready.wait();
                    // Fixed iteration budget: no indefinite spin on a failed writer.
                    for _ in 0..3000 {
                        let latest = reader.current_job_counter();
                        for id in [latest, latest.saturating_sub(299), latest.saturating_sub(300), latest.saturating_add(300)] {
                            if let Some(job) = reader.get_job(id) {
                                assert_ne!(id, 0);
                                assert_eq!(job.pre_pow_hash, fixture(id).pre_pow_hash);
                            }
                        }
                        if finished.load(std::sync::atomic::Ordering::Acquire) {
                            break;
                        }
                        std::thread::yield_now();
                    }
                });
            }
        });
        assert_eq!(state.get_stored_job_ids().len(), MAX_JOBS as usize);
        assert!(state.get_job(1200).is_none());
        assert_eq!(state.get_job(1500).unwrap().pre_pow_hash, fixture(1500).pre_pow_hash);
    }
}

#[cfg(test)]
mod exact_identity_regression {
    use super::*;
    use kaspa_consensus_core::config::genesis::TESTNET_GENESIS;

    #[test]
    fn only_retained_ids_can_resolve() {
        let state = MiningState::new();
        let block = Block::from(&TESTNET_GENESIS);
        for id in 1..=3 * MAX_JOBS {
            let hash = Hash::from_bytes([(id % 251) as u8; 32]);
            assert_eq!(state.add_job(Job { block: block.clone(), pre_pow_hash: hash }), id);
            assert_eq!(state.get_job(id).unwrap().pre_pow_hash, hash);
            assert!(state.get_job(0).is_none());
            assert!(state.get_job(id + MAX_JOBS).is_none());
            if id > MAX_JOBS {
                assert!(state.get_job(id - MAX_JOBS).is_none());
            }
            if id > 1 {
                assert!(state.get_job(id - 1).is_some());
            }
        }
    }
}
