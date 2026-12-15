//! Process-local submission admission and bounded observation.
//! This is bridge policy, not a change to Kaspa consensus.
use kaspa_rpc_core::{SubmitBlockRejectReason, SubmitBlockReport};
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SubmissionOutcome {
    Accepted,
    Invalid,
    Unavailable,
    Unknown,
}

pub(crate) fn classify_report(report: Option<&SubmitBlockReport>) -> SubmissionOutcome {
    match report {
        Some(SubmitBlockReport::Success) => SubmissionOutcome::Accepted,
        Some(SubmitBlockReport::Reject(SubmitBlockRejectReason::BlockInvalid)) => SubmissionOutcome::Invalid,
        Some(SubmitBlockReport::Reject(SubmitBlockRejectReason::IsInIBD | SubmitBlockRejectReason::RouteIsFull)) => {
            SubmissionOutcome::Unavailable
        }
        None => SubmissionOutcome::Unknown,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum BlockAdmissionError {
    #[error("Block identity already reserved; node outcome is not implied")]
    Duplicate,
    #[error("Local block submission capacity reached")]
    Capacity,
}

struct BlockSubmitGuard {
    ttl: Duration,
    max_entries: usize,
    entries: HashMap<String, Option<Instant>>,
    completed: VecDeque<String>,
}

impl BlockSubmitGuard {
    fn new(ttl: Duration, max_entries: usize) -> Self {
        Self { ttl, max_entries, entries: HashMap::new(), completed: VecDeque::new() }
    }
    fn prune(&mut self, now: Instant) {
        while let Some(hash) = self.completed.front() {
            let expired =
                self.entries.get(hash).and_then(|v| *v).and_then(|ts| now.checked_duration_since(ts)).is_some_and(|age| age > self.ttl);
            if !expired {
                break;
            }
            if let Some(key) = self.completed.pop_front() {
                self.entries.remove(&key);
            }
        }
    }
    fn reserve(&mut self, hash: String, now: Instant) -> Result<(), BlockAdmissionError> {
        self.prune(now);
        if self.entries.contains_key(&hash) {
            return Err(BlockAdmissionError::Duplicate);
        }
        if self.entries.len() >= self.max_entries {
            return Err(BlockAdmissionError::Capacity);
        }
        self.entries.insert(hash, None);
        Ok(())
    }
    fn complete(&mut self, hash: &str, now: Instant) {
        if let Some(entry) = self.entries.get_mut(hash) {
            if entry.is_none() {
                *entry = Some(now);
                self.completed.push_back(hash.to_owned());
            }
        }
        self.prune(now);
    }
}

static BLOCK_SUBMIT_GUARD: Lazy<Mutex<BlockSubmitGuard>> =
    Lazy::new(|| Mutex::new(BlockSubmitGuard::new(Duration::from_secs(600), 50_000)));

pub(crate) struct BlockReservation<'a> {
    guard: &'a Mutex<BlockSubmitGuard>,
    hash: String,
}

impl<'a> BlockReservation<'a> {
    fn acquire(guard: &'a Mutex<BlockSubmitGuard>, hash: String) -> Result<Self, BlockAdmissionError> {
        let mut locked = guard.lock();
        locked.reserve(hash.clone(), Instant::now())?;
        Ok(Self { guard, hash })
    }
}

// Whether the RPC returned, was cancelled, or failed, it is not permission
// to send this identity again. Retention begins at completion, not entry.
impl Drop for BlockReservation<'_> {
    fn drop(&mut self) {
        let mut locked = self.guard.lock();
        locked.complete(&self.hash, Instant::now());
    }
}

pub(crate) fn reserve_block(hash: String) -> Result<BlockReservation<'static>, BlockAdmissionError> {
    BlockReservation::acquire(&BLOCK_SUBMIT_GUARD, hash)
}

// Global cap for external Stratum confirmation tasks within this process.
// The internal CPU/CUDA owners have their own existing limits.
static CONFIRM_SLOTS: Lazy<Arc<Semaphore>> = Lazy::new(|| Arc::new(Semaphore::new(32)));

#[cfg(test)]
pub(crate) static CONFIRMATION_TEST_SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(crate) fn try_confirmation_slot() -> Option<OwnedSemaphorePermit> {
    Arc::clone(&CONFIRM_SLOTS).try_acquire_owned().ok()
}

pub(crate) async fn observe_blue<F, Fut, E>(attempts: usize, per_attempt: Duration, interval: Duration, mut query: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<bool, E>>,
{
    for attempt in 0..attempts {
        if matches!(tokio::time::timeout(per_attempt, query()).await, Ok(Ok(true))) {
            return true;
        }
        if attempt + 1 < attempts {
            tokio::time::sleep(interval).await;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn reports_distinguish_invalid_from_unavailable_and_unknown() {
        assert_eq!(classify_report(Some(&SubmitBlockReport::Success)), SubmissionOutcome::Accepted);
        for (reason, expected) in [
            (SubmitBlockRejectReason::BlockInvalid, SubmissionOutcome::Invalid),
            (SubmitBlockRejectReason::IsInIBD, SubmissionOutcome::Unavailable),
            (SubmitBlockRejectReason::RouteIsFull, SubmissionOutcome::Unavailable),
        ] {
            assert_eq!(classify_report(Some(&SubmitBlockReport::Reject(reason))), expected);
        }
        assert_eq!(classify_report(None), SubmissionOutcome::Unknown);
    }

    #[test]
    fn active_and_completed_identity_survive_saturation() {
        let t = Instant::now();
        let later = t + Duration::from_secs(100);
        let mut g = BlockSubmitGuard::new(Duration::from_secs(10), 1);
        assert!(g.reserve("a".into(), t).is_ok());
        assert_eq!(g.reserve("b".into(), later), Err(BlockAdmissionError::Capacity));
        assert_eq!(g.reserve("a".into(), later), Err(BlockAdmissionError::Duplicate));
        g.complete("a", later);
        assert_eq!(g.reserve("b".into(), later + Duration::from_secs(10)), Err(BlockAdmissionError::Capacity));
        assert!(g.reserve("b".into(), later + Duration::from_secs(11)).is_ok());
        assert_eq!(g.entries.len(), 1);
    }

    #[test]
    fn drop_after_uncertain_rpc_preserves_identity() {
        let g = Mutex::new(BlockSubmitGuard::new(Duration::from_secs(600), 1));
        {
            let _attempt = BlockReservation::acquire(&g, "a".into()).unwrap();
            assert!(matches!(BlockReservation::acquire(&g, "a".into()), Err(BlockAdmissionError::Duplicate)));
        }
        assert!(g.lock().entries.get("a").unwrap().is_some());
        assert!(matches!(BlockReservation::acquire(&g, "a".into()), Err(BlockAdmissionError::Duplicate)));
        assert!(matches!(BlockReservation::acquire(&g, "b".into()), Err(BlockAdmissionError::Capacity)));
    }

    #[test]
    fn exactly_one_concurrent_reservation() {
        let g = Mutex::new(BlockSubmitGuard::new(Duration::from_secs(600), 8));
        let barrier = std::sync::Barrier::new(8);
        let wins = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    barrier.wait();
                    match BlockReservation::acquire(&g, "a".into()) {
                        Ok(_r) => {
                            wins.fetch_add(1, Ordering::Relaxed);
                        }
                        Err(BlockAdmissionError::Duplicate) => {}
                        Err(e) => panic!("unexpected {e}"),
                    }
                });
            }
        });
        assert_eq!(wins.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn confirmation_budget_releases_on_drop() {
        let _serial = CONFIRMATION_TEST_SERIAL.blocking_lock();
        let permits = (0..32).map(|_| try_confirmation_slot().unwrap()).collect::<Vec<_>>();
        assert!(try_confirmation_slot().is_none());
        drop(permits);
        assert!(try_confirmation_slot().is_some());
    }

    #[test]
    fn confirmation_times_out_and_does_not_report_blue() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        let calls = AtomicUsize::new(0);
        let result = rt.block_on(observe_blue(3, Duration::from_millis(5), Duration::from_millis(1), || {
            calls.fetch_add(1, Ordering::Relaxed);
            std::future::pending::<Result<bool, ()>>()
        }));
        assert!(!result);
        assert_eq!(calls.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn confirmation_stops_at_first_positive_observation() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        let mut calls = 0;
        let result = rt.block_on(observe_blue(6, Duration::from_millis(50), Duration::ZERO, || {
            calls += 1;
            std::future::ready(match calls {
                1 => Err(()),
                2 => Ok(false),
                _ => Ok(true),
            })
        }));
        assert!(result);
        assert_eq!(calls, 3);
    }
}

#[cfg(test)]
mod capacity_tests {
    use super::*;
    #[test]
    fn full_block_guard_rejects_new_identities_until_retention_expires() {
        let start = Instant::now();
        let t = start;
        let mut g = BlockSubmitGuard::new(Duration::from_secs(600), 50_000);
        for i in 0..50_000 {
            let id = format!("{i:064x}");
            assert!(g.reserve(id.clone(), t).is_ok());
            g.complete(&id, t);
        }
        assert_eq!(g.entries.len(), 50_000);
        assert_eq!(g.completed.len(), 50_000);
        assert_eq!(g.reserve("overflow".into(), t), Err(BlockAdmissionError::Capacity));
        for i in 0..50_000 {
            assert_eq!(g.reserve(format!("{i:064x}"), t + Duration::from_secs(600)), Err(BlockAdmissionError::Duplicate));
        }
        let elapsed = start.elapsed().as_millis();
        assert!(g.reserve("next".into(), t + Duration::from_secs(601)).is_ok());
        assert_eq!(g.entries.len(), 1);
        assert!(g.completed.is_empty());
        println!("BLOCK_CAPACITY_PASS records=50000 duplicate_checks=50000 fill_and_check_ms={elapsed}");
    }
}
