//! Native observation of the optional scoped listener. This is separate from
//! local node readiness and never attests a peer, synchronization or mining.
use parking_lot::Mutex;
use std::{
    net::{SocketAddr, SocketAddrV4},
    sync::Arc,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScopedRpcListenerPhase {
    Configured,
    Starting,
    Bound,
    Stopping,
    Stopped,
    Refused,
    Failed,
}
impl ScopedRpcListenerPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Configured => "configured",
            Self::Starting => "starting",
            Self::Bound => "bound",
            Self::Stopping => "stopping",
            Self::Stopped => "stopped",
            Self::Refused => "refused",
            Self::Failed => "failed",
        }
    }
}

/// Finite, nonsecret causes. Transport errors, PEM and request data are not exposed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScopedRpcListenerFailure {
    NetworkSafetyRefused,
    PrimaryMismatch,
    TlsCredentialsRejected,
    PrivateBindFailed,
    TaskExited,
    TaskLost,
    TaskJoinFailed,
    ShutdownDeadline,
    OwnerDropped,
}
impl ScopedRpcListenerFailure {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NetworkSafetyRefused => "scoped_rpc_network_safety_refused",
            Self::PrimaryMismatch => "scoped_rpc_primary_mismatch",
            Self::TlsCredentialsRejected => "scoped_rpc_tls_credentials_rejected",
            Self::PrivateBindFailed => "scoped_rpc_private_bind_failed",
            Self::TaskExited => "scoped_rpc_task_exited",
            Self::TaskLost => "scoped_rpc_task_lost",
            Self::TaskJoinFailed => "scoped_rpc_task_join_failed",
            Self::ShutdownDeadline => "scoped_rpc_shutdown_deadline",
            Self::OwnerDropped => "scoped_rpc_owner_dropped",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScopedRpcListenerStatus {
    pub primary: SocketAddr,
    pub private_listener: SocketAddrV4,
    /// Bound only means that TLS setup succeeded and the exact socket was bound.
    pub phase: ScopedRpcListenerPhase,
    pub failure: Option<ScopedRpcListenerFailure>,
}

/// Cloneable read-only view. Only this server crate can change its lifecycle.
#[derive(Clone, Debug)]
pub struct ScopedRpcObservation(Arc<Mutex<ScopedRpcListenerStatus>>);
impl ScopedRpcObservation {
    pub(crate) fn new(primary: SocketAddr, private_listener: SocketAddrV4) -> Self {
        Self(Arc::new(Mutex::new(ScopedRpcListenerStatus {
            primary,
            private_listener,
            phase: ScopedRpcListenerPhase::Configured,
            failure: None,
        })))
    }
    pub fn snapshot(&self) -> ScopedRpcListenerStatus {
        *self.0.lock()
    }

    pub(crate) fn starting(&self) -> Result<(), String> {
        let mut state = self.0.lock();
        if state.phase != ScopedRpcListenerPhase::Configured {
            return Err("scoped RPC configuration already used".into());
        }
        state.phase = ScopedRpcListenerPhase::Starting;
        Ok(())
    }
    pub(crate) fn bound(&self) -> Result<(), String> {
        let mut state = self.0.lock();
        if state.phase != ScopedRpcListenerPhase::Starting {
            return Err("scoped RPC listener lifecycle refused bind acknowledgement".into());
        }
        state.phase = ScopedRpcListenerPhase::Bound;
        Ok(())
    }
    pub(crate) fn refuse(&self, cause: ScopedRpcListenerFailure) {
        let mut state = self.0.lock();
        if matches!(state.phase, ScopedRpcListenerPhase::Configured | ScopedRpcListenerPhase::Starting) {
            state.phase = ScopedRpcListenerPhase::Refused;
            state.failure = Some(cause);
        }
    }
    pub(crate) fn stopping(&self) {
        let mut state = self.0.lock();
        if matches!(state.phase, ScopedRpcListenerPhase::Bound | ScopedRpcListenerPhase::Starting) {
            state.phase = ScopedRpcListenerPhase::Stopping;
        }
    }
    pub(crate) fn stopped_after_join(&self) -> Result<(), String> {
        let mut state = self.0.lock();
        if state.phase != ScopedRpcListenerPhase::Stopping {
            return Err("scoped RPC listener did not complete an observed orderly stop".into());
        }
        state.phase = ScopedRpcListenerPhase::Stopped;
        Ok(())
    }
    pub(crate) fn failed(&self, cause: ScopedRpcListenerFailure) {
        let mut state = self.0.lock();
        if !matches!(state.phase, ScopedRpcListenerPhase::Refused | ScopedRpcListenerPhase::Failed | ScopedRpcListenerPhase::Stopped) {
            state.phase = ScopedRpcListenerPhase::Failed;
            state.failure = Some(cause);
        }
    }
}

/// Captured before spawning so cancellation before the first poll is observable.
pub(crate) struct ScopedRpcTaskGuard {
    observation: ScopedRpcObservation,
    completed: bool,
}
impl ScopedRpcTaskGuard {
    pub(crate) fn new(observation: ScopedRpcObservation) -> Self {
        Self { observation, completed: false }
    }
    pub(crate) fn complete(mut self, result: Result<(), String>) -> Result<(), String> {
        self.completed = true;
        if result.is_err() {
            self.observation.failed(ScopedRpcListenerFailure::TaskExited);
            return result;
        }
        if self.observation.snapshot().phase != ScopedRpcListenerPhase::Stopping {
            self.observation.failed(ScopedRpcListenerFailure::TaskExited);
            return Err("scoped RPC listener exited without an orderly stop".into());
        }
        // Only its owner can publish Stopped, after joining this task.
        Ok(())
    }
}
impl Drop for ScopedRpcTaskGuard {
    fn drop(&mut self) {
        if !self.completed {
            self.observation.failed(ScopedRpcListenerFailure::TaskLost);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn observation() -> ScopedRpcObservation {
        ScopedRpcObservation::new("127.0.0.1:16210".parse().unwrap(), "100.64.1.1:36210".parse().unwrap())
    }
    #[test]
    fn shared_observation_reports_only_real_lifecycle_and_preserves_first_failure() {
        let owner = observation();
        let reader = owner.clone();
        assert_eq!(reader.snapshot().phase, ScopedRpcListenerPhase::Configured);
        owner.starting().unwrap();
        owner.refuse(ScopedRpcListenerFailure::TlsCredentialsRejected);
        owner.stopping();
        owner.failed(ScopedRpcListenerFailure::OwnerDropped);
        assert!(owner.stopped_after_join().is_err());
        let status = reader.snapshot();
        assert_eq!(status.phase, ScopedRpcListenerPhase::Refused);
        assert_eq!(status.failure, Some(ScopedRpcListenerFailure::TlsCredentialsRejected));
        assert!(owner.bound().is_err());
        assert!(owner.starting().is_err());
    }
    #[test]
    fn bound_is_not_reusable_and_stopped_requires_join_acknowledgement() {
        let state = observation();
        state.starting().unwrap();
        state.bound().unwrap();
        assert!(state.starting().is_err());
        assert_eq!(state.snapshot().phase, ScopedRpcListenerPhase::Bound);
        state.stopping();
        ScopedRpcTaskGuard::new(state.clone()).complete(Ok(())).unwrap();
        assert_eq!(state.snapshot().phase, ScopedRpcListenerPhase::Stopping);
        state.stopped_after_join().unwrap();
        assert_eq!(state.snapshot().phase, ScopedRpcListenerPhase::Stopped);
        assert!(state.starting().is_err());
    }
    #[test]
    fn unexpected_success_or_lost_task_cannot_leave_a_bound_status() {
        let state = observation();
        state.starting().unwrap();
        state.bound().unwrap();
        assert!(ScopedRpcTaskGuard::new(state.clone()).complete(Ok(())).is_err());
        assert_eq!(state.snapshot().failure, Some(ScopedRpcListenerFailure::TaskExited));
        let other = observation();
        other.starting().unwrap();
        other.bound().unwrap();
        drop(ScopedRpcTaskGuard::new(other.clone()));
        assert_eq!(other.snapshot().failure, Some(ScopedRpcListenerFailure::TaskLost));
    }
    #[test]
    fn stop_deadline_is_not_hidden_by_cancellation() {
        let state = observation();
        state.starting().unwrap();
        state.bound().unwrap();
        let task = ScopedRpcTaskGuard::new(state.clone());
        state.stopping();
        state.failed(ScopedRpcListenerFailure::ShutdownDeadline);
        drop(task);
        assert_eq!(state.snapshot().phase, ScopedRpcListenerPhase::Failed);
        assert_eq!(state.snapshot().failure, Some(ScopedRpcListenerFailure::ShutdownDeadline));
    }
}
