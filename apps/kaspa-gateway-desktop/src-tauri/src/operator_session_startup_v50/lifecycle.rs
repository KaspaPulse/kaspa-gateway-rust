//! One restoration at a time. Cancellation wakes a retry without waiting for its timer.
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::Duration;
#[derive(PartialEq)]
enum Phase {
    Idle,
    Restoring,
    Cancelled,
}
pub(super) struct Coordinator {
    phase: Mutex<Phase>,
    changed: Condvar,
}
pub(super) struct Lease<'a>(&'a Coordinator);
impl Coordinator {
    pub(super) const fn new() -> Self {
        Self {
            phase: Mutex::new(Phase::Idle),
            changed: Condvar::new(),
        }
    }
    fn state(&self) -> MutexGuard<'_, Phase> {
        self.phase.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub(super) fn begin(&self) -> Option<Lease<'_>> {
        let mut state = self.state();
        if *state != Phase::Idle {
            return None;
        }
        *state = Phase::Restoring;
        Some(Lease(self))
    }
    pub(super) fn active(&self) -> bool {
        *self.state() != Phase::Idle
    }
    pub(super) fn cancel(&self) -> bool {
        let mut state = self.state();
        if *state == Phase::Idle {
            return false;
        }
        *state = Phase::Cancelled;
        self.changed.notify_all();
        true
    }
    pub(super) fn check(&self) -> Result<(), String> {
        if *self.state() == Phase::Restoring {
            Ok(())
        } else {
            Err("Session restoration cancelled".into())
        }
    }
    pub(super) fn wait(&self, delay: Duration) -> Result<(), String> {
        let (state, _) = self
            .changed
            .wait_timeout_while(self.state(), delay, |s| *s == Phase::Restoring)
            .map_err(|_| "Restoration state unavailable")?;
        if *state == Phase::Restoring {
            Ok(())
        } else {
            Err("Session restoration cancelled".into())
        }
    }
}
impl Drop for Lease<'_> {
    fn drop(&mut self) {
        *self.0.state() = Phase::Idle;
    }
}

// The native receipt has a fixed header, followed by opaque diagnostic fields.
pub(super) fn valid_receipt(reply: &str, role: &str, net: &str) -> bool {
    let mut fields = reply.split(';');
    if fields.next() != Some("parallel-owned-self-worker started")
        || fields.next().and_then(|v| v.strip_prefix("role=")) != Some(role)
        || fields.next().and_then(|v| v.strip_prefix("network=")) != Some(net)
    {
        return false;
    }
    let Some(pid) = fields.next().and_then(|v| v.strip_prefix("pid=")) else {
        return false;
    };
    pid.bytes().all(|b| b.is_ascii_digit())
        && pid.parse::<u32>().is_ok_and(|v| v > 0)
        && fields.next() == Some("owner=self-worker")
        && fields.next() == Some("runtime_state=running")
        && fields.next() == Some("readiness=READY")
        && fields
            .next()
            .and_then(|v| v.strip_prefix("readiness_evidence="))
            .is_some_and(|v| !v.trim().is_empty())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancellation_sticks_until_lease_drop() {
        let c = Coordinator::new();
        assert!(!c.cancel());
        let lease = c.begin().unwrap();
        assert!(c.begin().is_none());
        c.wait(Duration::ZERO).unwrap();
        assert!(c.cancel() && c.active() && c.begin().is_none());
        assert!(c.wait(Duration::from_secs(3)).is_err() && c.check().is_err());
        drop(lease);
        assert!(!c.active());
        let _next = c.begin().unwrap();
        c.check().unwrap();
    }
    #[test]
    fn cancellation_interrupts_wait() {
        let c = Coordinator::new();
        let _guard = c.begin().unwrap();
        std::thread::scope(|scope| {
            let task = scope.spawn(|| c.wait(Duration::from_secs(3)));
            std::thread::sleep(Duration::from_millis(30));
            assert!(c.cancel());
            assert!(task.join().unwrap().is_err());
        });
    }
    #[test]
    fn require_correlated_running_owner() {
        let receipt = "parallel-owned-self-worker started;role=node;network=mainnet;pid=77;owner=self-worker;runtime_state=running;readiness=READY;readiness_evidence=ok;more=diagnostics";
        let valid = |v: &str| valid_receipt(v, "node", "mainnet");
        assert!(valid(receipt));
        assert!(!valid("parallel-owned-self-worker started;"));
        for (from, to) in [
            ("role=node", "role=bridge"),
            ("network=mainnet", "network=testnet10"),
            ("77", "0"),
            ("77", "+1"),
            ("77", "4294967296"),
            ("77", "77;pid=77"),
            ("self-worker;runtime", "external;runtime"),
            ("running", "pending"),
            ("READY", "NOT_READY"),
            ("=ok", "="),
        ] {
            assert!(!valid(&receipt.replace(from, to)), "{to}");
        }
    }
}
