//! Local work-age guard for the existing internal miners. Not a Kaspa
//! consensus rule or a statement that an older block is necessarily invalid.
//! The clock starts before requesting a template, so RPC and queue delays
//! consume the same budget. It never initiates work or retries submissions.
use std::time::{Duration, Instant};

/// Local conservative policy: 5s template RPC + 3s pre-submit sync check
/// + 2s margin. A configured poll interval longer than the lease can leave
/// workers idle until the next fresh template. No extra RPC is generated.
const MAX_LOCAL_WORK_AGE: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy)]
pub(crate) struct TemplateLease {
    requested_at: Instant,
}

impl TemplateLease {
    pub(crate) fn new(requested_at: Instant) -> Self {
        Self { requested_at }
    }

    pub(crate) fn valid_at(self, now: Instant) -> bool {
        now.checked_duration_since(self.requested_at)
            .is_some_and(|age| age < MAX_LOCAL_WORK_AGE)
    }

    pub(crate) fn valid_now(self) -> bool {
        self.valid_at(Instant::now())
    }
}

/// An explicit loss of work validity fences all CPU candidates that were
/// issued earlier, even if synchronization recovers before their queue drains.
/// Ordinary successful template refresh does not invalidate older candidates
/// solely because a new template arrived; Kaspa still validates the block.
#[derive(Debug)]
pub(crate) struct WorkEpoch(std::sync::atomic::AtomicU64);

impl WorkEpoch {
    pub(crate) fn new() -> Self {
        Self(std::sync::atomic::AtomicU64::new(1))
    }

    /// Capture the epoch before beginning a potentially slow sync RPC.
    pub(crate) fn begin_sync_check(&self) -> Option<WorkEpochStamp> {
        use std::sync::atomic::Ordering;
        let epoch = self.0.load(Ordering::Acquire);
        (epoch != 0).then_some(WorkEpochStamp(epoch))
    }

    #[cfg(test)]
    fn issue(&self, requested_at: Instant) -> Option<FencedTemplateLease> {
        self.begin_sync_check()?.issue(self, requested_at)
    }

    pub(crate) fn invalidate(&self) {
        use std::sync::atomic::Ordering;
        let mut old = self.0.load(Ordering::Acquire);
        loop {
            if old == 0 { return; }
            // Exhaustion is terminal. Never wrap and resurrect old work.
            let new = old.checked_add(1).unwrap_or(0);
            match self.0.compare_exchange_weak(old, new, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return,
                Err(current) => old = current,
            }
        }
    }
}

/// A late successful sync reply must not authorize a new template in an
/// epoch that was invalidated while that RPC was outstanding.
#[derive(Debug, Clone, Copy)]
pub(crate) struct WorkEpochStamp(u64);

impl WorkEpochStamp {
    pub(crate) fn issue(self, current: &WorkEpoch, requested_at: Instant) -> Option<FencedTemplateLease> {
        use std::sync::atomic::Ordering;
        (self.0 != 0 && current.0.load(Ordering::Acquire) == self.0).then(|| FencedTemplateLease {
            lease: TemplateLease::new(requested_at),
            epoch: self.0,
        })
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct FencedTemplateLease {
    lease: TemplateLease,
    epoch: u64,
}

impl FencedTemplateLease {
    pub(crate) fn valid_at(self, epoch: &WorkEpoch, now: Instant) -> bool {
        use std::sync::atomic::Ordering;
        self.epoch != 0
            && epoch.0.load(Ordering::Acquire) == self.epoch
            && self.lease.valid_at(now)
    }

    pub(crate) fn valid_now(self, epoch: &WorkEpoch) -> bool {
        self.valid_at(epoch, Instant::now())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rpc_time_and_queue_time_share_one_deadline() {
        let t = Instant::now();
        let lease = TemplateLease::new(t);
        assert!(lease.valid_at(t));
        assert!(lease.valid_at(t + Duration::from_secs(5)));
        assert!(lease.valid_at(t + Duration::from_millis(9999)));
        assert!(!lease.valid_at(t + Duration::from_secs(10)));
        assert!(!lease.valid_at(t + Duration::from_secs(11)));
    }

    #[test]
    fn copied_job_cannot_renew_its_lease() {
        let t = Instant::now();
        let old = TemplateLease::new(t);
        let queued = old;
        let fresh = TemplateLease::new(t + Duration::from_secs(8));
        let now = t + Duration::from_secs(10);
        assert!(!old.valid_at(now));
        assert!(!queued.valid_at(now));
        assert!(fresh.valid_at(now));
    }

    #[test]
    fn queued_work_cannot_survive_an_invalidated_epoch() {
        let t = Instant::now();
        let epoch = WorkEpoch::new();
        let queued = epoch.issue(t).unwrap();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        tx.send(queued).unwrap();
        assert!(queued.valid_at(&epoch, t + Duration::from_secs(1)));
        epoch.invalidate();
        let recovered = epoch.issue(t + Duration::from_secs(2)).unwrap();
        assert!(recovered.valid_at(&epoch, t + Duration::from_secs(3)));
        assert!(!rx.recv().unwrap().valid_at(&epoch, t + Duration::from_secs(3)));
        assert!(!queued.valid_at(&epoch, t + Duration::from_secs(3)));
    }

    #[test]
    fn delayed_positive_sync_reply_cannot_rearm_invalidated_epoch() {
        let epoch = WorkEpoch::new();
        let (begun_tx,begun_rx) = std::sync::mpsc::sync_channel(1);
        let (reply_tx,reply_rx) = std::sync::mpsc::sync_channel(1);
        std::thread::scope(|scope| {
            let e=&epoch;
            let pending=scope.spawn(move || {
                let stamp=e.begin_sync_check().unwrap();
                begun_tx.send(()).unwrap();
                // Deliberately complete an older positive sync check only
                // after a different thread reports the loss of validity.
                reply_rx.recv_timeout(Duration::from_secs(3)).unwrap();
                stamp.issue(e, Instant::now()).is_none()
            });
            begun_rx.recv_timeout(Duration::from_secs(3)).unwrap();
            epoch.invalidate();
            let recovered=epoch.begin_sync_check().unwrap().issue(&epoch, Instant::now()).unwrap();
            assert!(recovered.valid_now(&epoch));
            reply_tx.send(()).unwrap();
            assert!(pending.join().unwrap());
        });
    }

    #[test]
    fn concurrent_invalidations_do_not_restore_old_stamps() {
        let epoch=WorkEpoch::new();
        let stamp=epoch.begin_sync_check().unwrap();
        let old=stamp.issue(&epoch,Instant::now()).unwrap();
        std::thread::scope(|scope| {
            for _ in 0..4 {
                let e=&epoch;
                scope.spawn(move || for _ in 0..1000 { e.invalidate(); });
            }
        });
        assert!(!old.valid_now(&epoch));
        assert!(stamp.issue(&epoch,Instant::now()).is_none());
        assert!(epoch.begin_sync_check().unwrap().issue(&epoch,Instant::now()).unwrap().valid_now(&epoch));
        assert_eq!(epoch.0.load(std::sync::atomic::Ordering::Acquire),4001);
    }

    #[test]
    fn normal_refresh_does_not_extend_or_revoke_another_lease() {
        let t = Instant::now();
        let epoch = WorkEpoch::new();
        let first = epoch.issue(t).unwrap();
        let newer = epoch.issue(t + Duration::from_secs(2)).unwrap();
        assert!(first.valid_at(&epoch, t + Duration::from_secs(3)));
        assert!(!first.valid_at(&epoch, t + Duration::from_secs(10)));
        assert!(newer.valid_at(&epoch, t + Duration::from_secs(10)));
    }

    #[test]
    fn epoch_exhaustion_never_reopens_work() {
        use std::sync::atomic::Ordering;
        let epoch = WorkEpoch::new();
        epoch.0.store(u64::MAX, Ordering::Release);
        let t = Instant::now();
        let prior = epoch.issue(t).unwrap();
        epoch.invalidate();
        assert!(!prior.valid_at(&epoch,t));
        assert!(epoch.issue(t).is_none());
        epoch.invalidate();
        assert!(epoch.issue(t).is_none());
    }

    #[test]
    fn backwards_clock_fails_closed() {
        let t = Instant::now();
        let lease = TemplateLease::new(t + Duration::from_secs(1));
        assert!(!lease.valid_at(t));
    }

    #[test]
    fn queued_candidate_expires_during_sync_before_submission() {
        let t = Instant::now();
        let lease = TemplateLease::new(t);
        assert!(lease.valid_at(t + Duration::from_secs(8)));
        assert!(!lease.valid_at(t + Duration::from_secs(11)));
    }
}
