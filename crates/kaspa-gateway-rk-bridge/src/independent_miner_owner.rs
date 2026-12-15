//! Read-only owner-scoped bootstrap for the RC20 independent control plane.
//! This deliberately keeps OperatorMailbox private and exposes no submit/poll/
//! claim/dispatch API. It proves ownership + registration only; it cannot start,
//! stop, configure, attach to, or otherwise operate a mining worker.
use crate::independent_miner_control::{Capability, EngineId, IndependentControl, Limits, State};
use crate::independent_miner_inventory::{
    InventoryError, ObservedHardware, QualifiedInventory, MAX_CPU_THREADS, register_observed_hardware,
};
use crate::independent_miner_mailbox::{OperatorMailbox, OwnerMailbox, OwnerObservation, channel};
use crate::independent_miner_session::{Network, OwnerScope, OwnerSession, SessionError};
use std::fmt;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadOnlyOwnerError {
    NetworkUnsupported,
    Inventory(InventoryError),
    Session(SessionError),
}
impl From<InventoryError> for ReadOnlyOwnerError {
    fn from(value: InventoryError) -> Self { Self::Inventory(value) }
}
impl From<SessionError> for ReadOnlyOwnerError {
    fn from(value: SessionError) -> Self { Self::Session(value) }
}

/// Holds the real scoped session and both ends of the in-process mailbox only
/// to preserve ownership lifetime. The operator endpoint is intentionally
/// private and has no accessor, so this type cannot submit desired-state work.
pub struct ReadOnlyOwnerBinding {
    scope: OwnerScope,
    inventory: QualifiedInventory,
    _operator: OperatorMailbox,
    owner: OwnerMailbox,
}
impl fmt::Debug for ReadOnlyOwnerBinding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReadOnlyOwnerBinding")
            .field("scope", &self.scope)
            .field("registered", &self.inventory.registered)
            .field("rejected_gpu_ids", &self.inventory.rejected_gpu_ids)
            .field("session_open", &!self.owner.is_closed())
            .field("dispatch_exposed", &false)
            .finish()
    }
}

impl ReadOnlyOwnerBinding {
    pub fn new(
        scope: OwnerScope,
        hardware: &ObservedHardware,
    ) -> Result<Self, ReadOnlyOwnerError> {
        if scope.network != Network::Testnet10 {
            return Err(ReadOnlyOwnerError::NetworkUnsupported);
        }

        // Reuse the exact pure qualification/registration contract first.
        let mut qualifier = IndependentControl::default();
        let inventory = register_observed_hardware(&mut qualifier, hardware)?;

        // Build a distinct owner-scoped session from the qualified IDs. No
        // safety sample or desired-state request is supplied, so its gate is
        // closed and every device remains stopped/requested=false.
        let mut session = OwnerSession::new(scope)?;
        for id in &inventory.registered {
            match id {
                EngineId::Cpu => session.register(
                    EngineId::Cpu,
                    Capability::Cpu { max_threads: hardware.cpu_logical_threads.min(MAX_CPU_THREADS) },
                    Limits::Cpu { threads: 1 },
                )?,
                EngineId::Gpu(id) => session.register(
                    EngineId::Gpu(id.clone()),
                    Capability::Gpu { qualified: true, duty_control_verified: false },
                    Limits::Gpu { duty_percent: 100 },
                )?,
            }
        }
        let (operator, owner) = channel(session);
        Ok(Self { scope, inventory, _operator: operator, owner })
    }

    pub fn scope(&self) -> OwnerScope { self.scope }
    pub fn inventory(&self) -> &QualifiedInventory { &self.inventory }
    pub fn is_open(&self) -> bool { !self.owner.is_closed() }

    /// Read-only owner observation. The wrapper has no API that can provide a
    /// GateSample or submit an OperatorRequest, therefore start remains closed.
    pub fn observation_at(&self, now: Instant, max_metric_age: Duration) -> OwnerObservation {
        self.owner.observation_at(now, max_metric_age)
    }

    pub fn status_at(&self, now: Instant) -> ReadOnlyOwnerStatus {
        let observation = self.observation_at(now, Duration::from_secs(6));
        ReadOnlyOwnerStatus {
            scope: self.scope,
            session_open: observation.session_open,
            registered_devices: observation.devices.len(),
            requested_devices: observation.devices.iter().filter(|d| d.requested).count(),
            all_stopped: observation.devices.iter().all(|d| d.state == State::Stopped),
            start_gate_open: observation.safety.permits_start(),
            dispatch_exposed: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadOnlyOwnerStatus {
    pub scope: OwnerScope,
    pub session_open: bool,
    pub registered_devices: usize,
    pub requested_devices: usize,
    pub all_stopped: bool,
    pub start_gate_open: bool,
    pub dispatch_exposed: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::independent_miner_inventory::ObservedGpu;

    fn scope() -> OwnerScope {
        OwnerScope { network: Network::Testnet10, bridge_epoch: 1795700000, worker_pid: 4242 }
    }
    fn asus() -> ObservedHardware {
        ObservedHardware {
            cpu_logical_threads: 12,
            gpus: vec![ObservedGpu {
                uuid: "GPU-470e9dbb-3b60-dba7-b2ba-153671dc6f09".into(),
                name: "NVIDIA GeForce RTX 2060 SUPER".into(),
                compute_major: 7,
                compute_minor: 5,
            }],
        }
    }

    #[test]
    fn actual_asus_binding_is_open_but_dispatch_is_closed() {
        let binding = ReadOnlyOwnerBinding::new(scope(), &asus()).unwrap();
        let status = binding.status_at(Instant::now());
        assert!(status.session_open);
        assert_eq!(status.registered_devices, 2);
        assert_eq!(status.requested_devices, 0);
        assert!(status.all_stopped);
        assert!(!status.start_gate_open);
        assert!(!status.dispatch_exposed);
        assert_eq!(binding.inventory().registered.len(), 2);
    }

    #[test]
    fn owner_scope_is_exact_real_worker_identity_shape() {
        let binding = ReadOnlyOwnerBinding::new(scope(), &asus()).unwrap();
        assert_eq!(binding.scope(), scope());
        let observation = binding.observation_at(Instant::now(), Duration::from_secs(1));
        assert_eq!(observation.scope, scope());
        assert!(observation.session_open);
        assert!(observation.combined_live_hashrate_hs.is_none());
        assert!(observation.devices.iter().all(|d| !d.requested && d.live_metrics.is_none()));
    }

    #[test]
    fn unsupported_networks_fail_closed() {
        for network in [Network::Mainnet, Network::Testnet13] {
            let bad = OwnerScope { network, ..scope() };
            assert_eq!(
                ReadOnlyOwnerBinding::new(bad, &asus()).unwrap_err(),
                ReadOnlyOwnerError::NetworkUnsupported
            );
        }
    }

    #[test]
    fn invalid_owner_identity_fails_closed() {
        for bad in [
            OwnerScope { worker_pid: 0, ..scope() },
            OwnerScope { bridge_epoch: 0, ..scope() },
        ] {
            assert!(matches!(
                ReadOnlyOwnerBinding::new(bad, &asus()),
                Err(ReadOnlyOwnerError::Session(SessionError::InvalidScope))
            ));
        }
    }

    #[test]
    fn unsupported_gpu_does_not_block_cpu_owner_session() {
        let mut hardware = asus();
        hardware.gpus[0].compute_major = 8;
        let binding = ReadOnlyOwnerBinding::new(scope(), &hardware).unwrap();
        assert_eq!(binding.inventory().registered, vec![EngineId::Cpu]);
        assert_eq!(binding.inventory().rejected_gpu_ids.len(), 1);
        let status = binding.status_at(Instant::now());
        assert_eq!(status.registered_devices, 1);
        assert!(status.all_stopped);
        assert!(!status.start_gate_open);
    }

    #[test]
    fn debug_output_cannot_claim_execution() {
        let binding = ReadOnlyOwnerBinding::new(scope(), &asus()).unwrap();
        let text = format!("{binding:?}");
        assert!(text.contains("dispatch_exposed: false"));
        assert!(text.contains("session_open: true"));
        assert!(!text.contains("Running"));
        assert!(!text.contains("Start {"));
    }
}