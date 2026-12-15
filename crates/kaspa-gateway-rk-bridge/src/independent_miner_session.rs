//! Scoped request/acknowledgement contract for an existing, authenticated bridge owner.
//! This module is a control-plane adapter, not an IPC endpoint and not a device launcher.
//! Transport must authenticate the native owner and operator before constructing requests.
use crate::independent_miner_control::{
    Capability, Command, ControlError, DeviceObservation, EngineId, IndependentControl, Limits, Metrics,
    SafetyGate, Snapshot, StartOutcome, StopOutcome,
};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Network {
    Mainnet,
    Testnet10,
    Testnet13,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OwnerScope {
    pub network: Network,
    pub bridge_epoch: u64,
    pub worker_pid: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Operation {
    StartCpu { threads: u16 },
    Enable { engine: EngineId, enabled: bool },
    Select { engines: Vec<EngineId> },
    SetLimits { engine: EngineId, limits: Limits },
    StopAll,
    RetryStop { engine: EngineId },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperatorRequest {
    pub scope: OwnerScope,
    pub sequence: u64,
    pub operation: Operation,
}

#[derive(Debug, Clone, PartialEq)]
pub enum OwnerEvent {
    Started { engine: EngineId, ticket: u64, outcome: StartOutcome },
    Stopped { engine: EngineId, ticket: u64, outcome: StopOutcome },
    Fault { engine: EngineId, ticket: u64 },
    Gone { engine: EngineId, ticket: u64 },
    Telemetry { engine: EngineId, ticket: u64, metrics: Metrics, at: Instant },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionError {
    InvalidScope,
    WrongOwner,
    StaleOrOutOfOrderRequest,
    UnclaimedDispatch,
    SequenceExhausted,
    NetworkUnsupported,
    Control(ControlError),
}

impl From<ControlError> for SessionError {
    fn from(value: ControlError) -> Self { Self::Control(value) }
}

pub struct OwnerSession {
    scope: OwnerScope,
    last_sequence: u64,
    control: IndependentControl,
}

impl OwnerSession {
    pub fn new(scope: OwnerScope) -> Result<Self, SessionError> {
        if scope.worker_pid == 0 || scope.bridge_epoch == 0 {
            return Err(SessionError::InvalidScope);
        }
        Ok(Self { scope, last_sequence: 0, control: IndependentControl::default() })
    }

    pub fn register(&mut self, id: EngineId, capability: Capability, limits: Limits)
        -> Result<(), SessionError>
    {
        match (&id, self.scope.network) {
            (_, Network::Mainnet) | (EngineId::Gpu(_), Network::Testnet13)
                => return Err(SessionError::NetworkUnsupported),
            _ => {}
        }
        self.control.register(id,capability,limits)?;
        Ok(())
    }

    fn verify_scope(&self, scope: OwnerScope) -> Result<(), SessionError> {
        if scope != self.scope { return Err(SessionError::WrongOwner); }
        Ok(())
    }

    /// The native owner supplies the real current attestation; the UI cannot alter it.
    pub fn update_gate(&mut self, scope: OwnerScope, mut gate: SafetyGate)
        -> Result<Vec<Command>, SessionError>
    {
        self.verify_scope(scope)?;
        gate.network_allowed &= self.scope.network != Network::Mainnet;
        self.control.update_gate(gate);
        Ok(self.control.reconcile()?)
    }

    /// An authenticated, current user request can change desired state only.
    /// Consumes the sequence on a valid envelope, even if the operation is rejected;
    /// a corrected request must have a fresh sequence.
    pub fn operator_request(&mut self, request: OperatorRequest)
        -> Result<Vec<Command>, SessionError>
    {
        self.verify_scope(request.scope)?;
        let next=self.last_sequence.checked_add(1).ok_or(SessionError::SequenceExhausted)?;
        if request.sequence != next { return Err(SessionError::StaleOrOutOfOrderRequest); }
        self.last_sequence=request.sequence;
        match request.operation {
            Operation::StartCpu { threads } => {
                if self.scope.network != Network::Testnet10 { return Err(SessionError::NetworkUnsupported); }
                self.control.request_cpu_start(threads)?;
            }
            Operation::Enable { engine,enabled } => self.control.request(&engine,enabled)?,
            Operation::Select { engines } => self.control.request_selection(&engines)?,
            Operation::SetLimits { engine,limits } => self.control.configure(&engine,limits)?,
            Operation::StopAll => self.control.stop_all(),
            Operation::RetryStop { engine } => self.control.retry_stop(&engine)?,
        }
        Ok(self.control.reconcile()?)
    }

    /// Only the live owner's event can confirm actual runtime transitions.
    pub fn owner_event(&mut self, scope: OwnerScope, event: OwnerEvent)
        -> Result<Vec<Command>, SessionError>
    {
        self.verify_scope(scope)?;
        match event {
            OwnerEvent::Started { engine,ticket,outcome } => self.control.confirm_start(&engine,ticket,outcome)?,
            OwnerEvent::Stopped { engine,ticket,outcome } => self.control.confirm_stop(&engine,ticket,outcome)?,
            OwnerEvent::Fault { engine,ticket } => self.control.report_fault(&engine,ticket)?,
            OwnerEvent::Gone { engine,ticket } => self.control.acknowledge_gone(&engine,ticket)?,
            OwnerEvent::Telemetry { engine,ticket,metrics,at } => self.control.record_metrics_at(&engine,ticket,metrics,at)?,
        }
        Ok(self.control.reconcile()?)
    }

    pub fn scope(&self) -> OwnerScope { self.scope }
    pub fn next_sequence(&self) -> Option<u64> { self.last_sequence.checked_add(1) }

    pub fn snapshot(&self, id: &EngineId) -> Option<Snapshot> { self.control.snapshot(id) }

    pub fn device_observations_at(&self, now: Instant, age: Duration, current_owner: bool)
        -> Vec<DeviceObservation>
    {
        self.control.device_observations_at(now, age, current_owner)
    }

    pub fn combined_live_hashrate_at(&self, now: Instant, age: Duration) -> Option<f64> {
        self.control.combined_live_hashrate_at(now,age)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::independent_miner_control::State;
    fn scope() -> OwnerScope { OwnerScope { network:Network::Testnet10, bridge_epoch:42, worker_pid:100 } }
    fn gpu() -> EngineId { EngineId::Gpu("fixture-device".into()) }
    fn gate() -> SafetyGate { SafetyGate{network_allowed:true,identity_verified:true,
        synchronized:true,observation_fresh:true,bridge_ready:true,operator_session:true} }
    fn fixture() -> OwnerSession {
        let mut s=OwnerSession::new(scope()).unwrap();
        s.register(EngineId::Cpu,Capability::Cpu{max_threads:12},Limits::Cpu{threads:2}).unwrap();
        s.register(gpu(),Capability::Gpu{qualified:true,duty_control_verified:true},Limits::Gpu{duty_percent:80}).unwrap();
        assert!(s.update_gate(scope(),gate()).unwrap().is_empty());s
    }
    fn req(sequence:u64,operation:Operation)->OperatorRequest { OperatorRequest{scope:scope(),sequence,operation} }
    fn ticket(s:&OwnerSession,id:&EngineId)->u64 { s.snapshot(id).unwrap().ticket }
    #[test]
    fn tn10_cpu_start_applies_checked_limits_without_touching_gpu() {
        let mut s=fixture();
        let cpu=EngineId::Cpu;
        let gpu=gpu();
        s.operator_request(req(1,Operation::Enable{engine:gpu.clone(),enabled:true})).unwrap();
        let gt=ticket(&s,&gpu);
        s.owner_event(scope(),OwnerEvent::Started{engine:gpu.clone(),ticket:gt,outcome:StartOutcome::Running}).unwrap();
        assert!(s.operator_request(req(2,Operation::StartCpu{threads:13})).is_err());
        assert_eq!(s.snapshot(&cpu).unwrap().limits, Limits::Cpu{threads:2});
        let commands=s.operator_request(req(3,Operation::StartCpu{threads:6})).unwrap();
        assert_eq!(commands,vec![Command::Start{engine:cpu.clone(),ticket:ticket(&s,&cpu),limits:Limits::Cpu{threads:6}}]);
        assert!(s.operator_request(req(4,Operation::StartCpu{threads:3})).is_err());
        s.owner_event(scope(),OwnerEvent::Started{engine:cpu.clone(),ticket:ticket(&s,&cpu),outcome:StartOutcome::Running}).unwrap();
        assert!(s.operator_request(req(5,Operation::StartCpu{threads:3})).is_err());
        assert_eq!(s.snapshot(&cpu).unwrap().limits,Limits::Cpu{threads:6});
        assert_eq!(s.operator_request(req(6,Operation::Enable{engine:cpu.clone(),enabled:false})).unwrap().len(),1);
        s.owner_event(scope(),OwnerEvent::Stopped{engine:cpu.clone(),ticket:ticket(&s,&cpu),outcome:StopOutcome::Joined}).unwrap();
        s.operator_request(req(7,Operation::StartCpu{threads:3})).unwrap();
        assert_eq!(s.snapshot(&cpu).unwrap().limits,Limits::Cpu{threads:3});
        assert_eq!(s.snapshot(&gpu).unwrap().state,State::Running);
        assert_eq!(ticket(&s,&gpu),gt);
    }

    #[test]
    fn tn10_gate_rejects_start_without_changing_limits() {
        let mut s=fixture();
        let mut closed=gate(); closed.synchronized=false;
        s.update_gate(scope(),closed).unwrap();
        assert!(s.operator_request(req(1,Operation::StartCpu{threads:6})).is_err());
        assert_eq!(s.snapshot(&EngineId::Cpu).unwrap().limits,Limits::Cpu{threads:2});
        assert!(s.update_gate(scope(),gate()).unwrap().is_empty());
    }

    #[test] fn exact_session_and_order_required() {
        let mut s=fixture();
        let op=Operation::Enable{engine:gpu(),enabled:true};
        let foreign=OperatorRequest{scope:OwnerScope{bridge_epoch:43,..scope()},sequence:1,operation:op.clone()};
        assert_eq!(s.operator_request(foreign),Err(SessionError::WrongOwner));
        assert_eq!(s.operator_request(req(2,op.clone())),Err(SessionError::StaleOrOutOfOrderRequest));
        assert_eq!(s.operator_request(req(1,op.clone())).unwrap().len(),1);
        assert_eq!(s.operator_request(req(1,op)),Err(SessionError::StaleOrOutOfOrderRequest));
        assert_eq!(s.snapshot(&gpu()).unwrap().state,State::Starting);
    }
    #[test] fn independent_owner_lifecycle_without_bridge_replacement() {
        let mut s=fixture();
        assert_eq!(s.operator_request(req(1,Operation::Select{engines:vec![EngineId::Cpu,gpu()]})).unwrap().len(),2);
        for id in [EngineId::Cpu,gpu()] {
            assert!(s.owner_event(scope(),OwnerEvent::Started{ticket:ticket(&s,&id),engine:id,outcome:StartOutcome::Running}).unwrap().is_empty());
        }
        let commands=s.operator_request(req(2,Operation::Enable{engine:EngineId::Cpu,enabled:false})).unwrap();
        assert!(matches!(commands.as_slice(),[Command::Stop{engine:EngineId::Cpu,..}]));
        s.owner_event(scope(),OwnerEvent::Stopped{engine:EngineId::Cpu,ticket:ticket(&s,&EngineId::Cpu),outcome:StopOutcome::Joined}).unwrap();
        assert_eq!(s.snapshot(&gpu()).unwrap().state,State::Running);
        assert_eq!(s.snapshot(&EngineId::Cpu).unwrap().state,State::Stopped);
        assert_eq!(s.next_sequence(),Some(3));
    }
    #[test] fn foreign_ack_cannot_mark_device_running() {
        let mut s=fixture();s.operator_request(req(1,Operation::Enable{engine:gpu(),enabled:true})).unwrap();
        let event=OwnerEvent::Started{engine:gpu(),ticket:ticket(&s,&gpu()),outcome:StartOutcome::Running};
        assert_eq!(s.owner_event(OwnerScope{worker_pid:101,..scope()},event.clone()),Err(SessionError::WrongOwner));
        assert_eq!(s.snapshot(&gpu()).unwrap().state,State::Starting);
        assert!(s.owner_event(scope(),event).unwrap().is_empty());
    }
    #[test] fn failed_request_consumes_sequence_without_mutating_selection() {
        let mut s=fixture();let invalid=Operation::Select{engines:vec![EngineId::Cpu,EngineId::Gpu("unknown".into())]};
        assert_eq!(s.operator_request(req(1,invalid)),Err(SessionError::Control(ControlError::UnknownEngine)));
        assert!(!s.snapshot(&EngineId::Cpu).unwrap().requested);
        assert_eq!(s.next_sequence(),Some(2));
        assert!(s.operator_request(req(2,Operation::StopAll)).unwrap().is_empty());
    }
    #[test] fn no_scope_or_network_policy_bypass() {
        assert!(matches!(OwnerSession::new(OwnerScope{worker_pid:0,..scope()}),Err(SessionError::InvalidScope)));
        let mut main=OwnerSession::new(OwnerScope{network:Network::Mainnet,..scope()}).unwrap();
        assert_eq!(main.register(EngineId::Cpu,Capability::Cpu{max_threads:12},Limits::Cpu{threads:2}),Err(SessionError::NetworkUnsupported));
        let mut tn13=OwnerSession::new(OwnerScope{network:Network::Testnet13,..scope()}).unwrap();
        assert_eq!(tn13.register(gpu(),Capability::Gpu{qualified:true,duty_control_verified:true},Limits::Gpu{duty_percent:80}),Err(SessionError::NetworkUnsupported));
    }
    #[test] fn lost_sync_disarms_owner_and_recovery_requires_explicit_user() {
        let mut s=fixture();s.operator_request(req(1,Operation::Enable{engine:gpu(),enabled:true})).unwrap();
        s.owner_event(scope(),OwnerEvent::Started{engine:gpu(),ticket:ticket(&s,&gpu()),outcome:StartOutcome::Running}).unwrap();
        assert_eq!(s.update_gate(scope(),SafetyGate{synchronized:false,..gate()}).unwrap().len(),1);
        s.owner_event(scope(),OwnerEvent::Stopped{engine:gpu(),ticket:ticket(&s,&gpu()),outcome:StopOutcome::Joined}).unwrap();
        assert!(s.update_gate(scope(),gate()).unwrap().is_empty());
        assert!(!s.snapshot(&gpu()).unwrap().requested);
    }
    #[test] fn telemetry_needs_current_owner_and_ticket() {
        let mut s=fixture();s.operator_request(req(1,Operation::Enable{engine:gpu(),enabled:true})).unwrap();
        let t=ticket(&s,&gpu());s.owner_event(scope(),OwnerEvent::Started{engine:gpu(),ticket:t,outcome:StartOutcome::Running}).unwrap();
        let now=Instant::now();let metrics=Metrics{hashes:100,submitted:2,confirmed_blue:1,hashrate_hs:Some(7.0)};
        assert_eq!(s.owner_event(scope(),OwnerEvent::Telemetry{engine:gpu(),ticket:t-1,metrics,at:now}),Err(SessionError::Control(ControlError::StaleTicket)));
        s.owner_event(scope(),OwnerEvent::Telemetry{engine:gpu(),ticket:t,metrics,at:now}).unwrap();
        assert_eq!(s.combined_live_hashrate_at(now,Duration::from_secs(6)),Some(7.0));
        assert_eq!(s.combined_live_hashrate_at(now+Duration::from_secs(7),Duration::from_secs(6)),None);
    }
}
