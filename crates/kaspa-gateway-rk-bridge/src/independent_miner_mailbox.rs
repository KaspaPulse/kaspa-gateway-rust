//! Bounded in-process control mailbox for the existing, authenticated owner.
//! No socket, file IPC, process creation or device implementation is provided.
//! The caller must authenticate transport before constructing this capability.
//! Admission acknowledges a desired-state request, never hardware execution.
use crate::independent_miner_control::{Command, DeviceObservation, EngineId, SafetyGate, State};
use crate::independent_miner_session::{Network, Operation, OperatorRequest, OwnerEvent, OwnerScope, OwnerSession, SessionError};
use std::sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}, mpsc};
use std::time::{Duration, Instant};
use std::collections::BTreeMap;

pub const REQUEST_MAX_AGE: Duration = Duration::from_secs(3);
pub const ATTESTATION_MAX_AGE: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MailboxError {
    Busy,
    Closed,
    WrongOwner,
    Expired,
    SafetyClosed,
    Session(SessionError),
}

impl MailboxError {
    /// Parse only the fixed vocabulary; never forward arbitrary peer text.
    pub fn parse_public_code(code: &str) -> Option<&'static str> {
        const CODES: &[&str] = &[
            "busy", "session_closed", "owner_changed", "request_expired",
            "safety_closed", "request_out_of_order", "network_unsupported",
            "device_unavailable", "invalid_request", "invalid_limits",
            "device_unsupported", "fault_ack_required", "transition_pending", "internal_error",
        ];
        CODES.iter().copied().find(|known| *known == code)
    }

    /// Stable public diagnostic code; never exposes raw transport data or credentials.
    pub fn public_code(self) -> &'static str {
        use crate::independent_miner_control::ControlError as C;
        match self {
            Self::Busy => "busy",
            Self::Closed => "session_closed",
            Self::WrongOwner => "owner_changed",
            Self::Expired => "request_expired",
            Self::SafetyClosed => "safety_closed",
            Self::Session(e) => match e {
                SessionError::InvalidScope | SessionError::WrongOwner => "owner_changed",
                SessionError::StaleOrOutOfOrderRequest | SessionError::UnclaimedDispatch => "request_out_of_order",
                SessionError::SequenceExhausted => "session_closed",
                SessionError::NetworkUnsupported => "network_unsupported",
                SessionError::Control(c) => match c {
                    C::UnknownEngine => "device_unavailable",
                    C::DuplicateEngine => "invalid_request",
                    C::InvalidLimits => "invalid_limits",
                    C::Unsupported => "device_unsupported",
                    C::GateClosed => "safety_closed",
                    C::Busy => "busy",
                    C::FaultNeedsAcknowledgement => "fault_ack_required",
                    C::StaleTicket | C::WrongTransition => "transition_pending",
                    C::InvalidTelemetry | C::CounterOverflow => "internal_error",
                },
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Admission {
    pub sequence: u64,
    pub next_sequence: Option<u64>,
    pub result: Result<(), MailboxError>,
}

pub struct Receipt(mpsc::Receiver<Admission>);
impl Receipt {
    pub fn try_receive(&self) -> Result<Option<Admission>, MailboxError> {
        match self.0.try_recv() {
            Ok(value) => Ok(Some(value)),
            Err(mpsc::TryRecvError::Empty) => Ok(None),
            Err(mpsc::TryRecvError::Disconnected) => Err(MailboxError::Closed),
        }
    }
}

struct Envelope {
    request: OperatorRequest,
    queued_at: Instant,
    reply: mpsc::SyncSender<Admission>,
}
struct Shared {
    closed: AtomicBool,
    pending: Mutex<Option<Envelope>>,
}
pub struct OperatorMailbox {
    scope: OwnerScope,
    shared: Arc<Shared>,
}
impl OperatorMailbox {
    /// The immutable scope assigned by the actual owner session.
    pub fn scope(&self) -> OwnerScope { self.scope }
    /// One queued request at a time; never blocks the operator thread.
    pub fn submit(&self, request: OperatorRequest, now: Instant) -> Result<Receipt, MailboxError> {
        if request.scope != self.scope { return Err(MailboxError::WrongOwner); }
        if self.shared.closed.load(Ordering::Acquire) { return Err(MailboxError::Closed); }
        let mut pending = self.shared.pending.try_lock().map_err(|e| match e {
            std::sync::TryLockError::WouldBlock => MailboxError::Busy,
            std::sync::TryLockError::Poisoned(_) => MailboxError::Closed,
        })?;
        if self.shared.closed.load(Ordering::Acquire) { return Err(MailboxError::Closed); }
        if pending.is_some() { return Err(MailboxError::Busy); }
        let (reply, receipt) = mpsc::sync_channel(1);
        *pending = Some(Envelope { request, queued_at: now, reply });
        Ok(Receipt(receipt))
    }
    /// Permanent close and disarm signal. No automatic reattachment.
    /// The owner must poll even when the ordinary request slot is occupied.
    pub fn close(&self) {
        self.shared.closed.store(true, Ordering::Release);
    }
}
impl Drop for OperatorMailbox {
    fn drop(&mut self) { self.close(); }
}

pub struct OwnerMailbox {
    scope: OwnerScope,
    shared: Arc<Shared>,
    session: OwnerSession,
    last_sample: Option<GateSample>,
    claims: BTreeMap<EngineId, u64>,
}
impl Drop for OwnerMailbox {
    fn drop(&mut self) {
        self.shared.closed.store(true, Ordering::Release);
        if let Ok(mut pending) = self.shared.pending.lock() {
            pending.take();
        }
    }
}
pub fn channel(session: OwnerSession) -> (OperatorMailbox, OwnerMailbox) {
    let scope = session.scope();
    let shared = Arc::new(Shared { closed: AtomicBool::new(false), pending: Mutex::new(None) });
    (OperatorMailbox { scope, shared: Arc::clone(&shared) },
     OwnerMailbox { scope, shared, session, last_sample: None, claims: BTreeMap::new() })
}

/// A trusted, local, monotonic observation, never a value supplied by the UI.
#[derive(Debug, Clone, Copy)]
pub struct GateSample {
    pub observed_at: Instant,
    pub gate: SafetyGate,
}

impl OwnerMailbox {
    pub fn session(&self) -> &OwnerSession { &self.session }

    fn current_gate(&self, now: Instant) -> SafetyGate {
        let Some(sample) = self.last_sample else { return SafetyGate::default(); };
        let mut gate = sample.gate;
        gate.observation_fresh &= now.checked_duration_since(sample.observed_at)
            .is_some_and(|age| age <= ATTESTATION_MAX_AGE);
        gate.operator_session &= !self.is_closed();
        gate.network_allowed &= self.scope.network != Network::Mainnet;
        gate
    }

    pub fn start_dispatch_allowed(&self, now: Instant) -> bool {
        self.current_gate(now).permits_start()
    }

    /// Current owner-scoped read-only data for an eventual UI adapter.
    /// Unknown or stale measurements must not be rendered as zero.
    pub fn observation_at(&self, now: Instant, max_metric_age: Duration) -> OwnerObservation {
        let gate = self.current_gate(now);
        let current = gate.permits_start();
        OwnerObservation {
            scope: self.scope,
            session_open: !self.is_closed(),
            safety: gate,
            devices: self.session.device_observations_at(now, max_metric_age, current),
            combined_live_hashrate_hs: if current {
                self.session.combined_live_hashrate_at(now, max_metric_age)
            } else { None },
        }
    }

    /// Local, single-use dispatch validation. Does not start or stop a device.
    /// The owner must hold the corresponding worker handle and report its
    /// outcome explicitly. A rejected, unstarted command needs reconciliation.
    pub fn claim_command(&mut self, scope: OwnerScope, command: &Command, now: Instant)
        -> Result<(), ClaimError>
    {
        if scope != self.scope { return Err(ClaimError::WrongOwner); }
        let (id, ticket, start) = match command {
            Command::Start { engine, ticket, .. } => (engine, *ticket, true),
            Command::Stop { engine, ticket } => (engine, *ticket, false),
        };
        let state = self.session.snapshot(id).ok_or(ClaimError::Stale)?;
        if state.ticket != ticket { return Err(ClaimError::Stale); }
        if self.claims.get(id).is_some_and(|last| *last >= ticket) {
            return Err(ClaimError::AlreadyClaimed);
        }
        if start {
            if state.state != State::Starting { return Err(ClaimError::Stale); }
            if let Command::Start { limits, .. } = command {
                if *limits != state.limits { return Err(ClaimError::Stale); }
            }
            if !state.requested || !self.start_dispatch_allowed(now) {
                return Err(ClaimError::SafetyClosed);
            }
        } else if state.state != State::Stopping {
            return Err(ClaimError::Stale);
        }
        self.claims.insert(id.clone(), ticket);
        Ok(())
    }

    fn stop_only(operation: &Operation) -> bool {
        match operation {
            Operation::Enable { enabled: false, .. } | Operation::StopAll
                | Operation::RetryStop { .. } => true,
            Operation::Select { engines } => engines.is_empty(),
            _ => false,
        }
    }

    fn respond(&self, e: Envelope, result: Result<(), MailboxError>) {
        // No response can block the owner: this is a fresh, one-use slot.
        let _ = e.reply.try_send(Admission {
            sequence: e.request.sequence,
            next_sequence: self.session.next_sequence(),
            result,
        });
    }

    /// The exact owner must poll regularly and dispatch the returned commands.
    /// Safety-driven stop decisions are processed before normal requests.
    /// Expired/disconnected queues cannot become a source of delayed starts.
    pub fn poll(&mut self, now: Instant, sample: GateSample)
        -> Result<Vec<Command>, SessionError>
    {
        if self.last_sample.is_some_and(|last| sample.observed_at < last.observed_at) {
            self.last_sample = None;
        } else {
            self.last_sample = Some(sample);
        }
        let mut gate = self.current_gate(now);
        let pending = match self.shared.pending.lock() {
            Ok(mut slot) => slot.take(),
            Err(_) => {
                self.shared.closed.store(true, Ordering::Release);
                None
            }
        };
        let closed = self.shared.closed.load(Ordering::Acquire);
        gate.operator_session &= !closed;
        let mut commands = self.session.update_gate(self.scope, gate)?;
        if let Some(e) = pending {
            if closed {
                self.respond(e, Err(MailboxError::Closed));
            } else if !now.checked_duration_since(e.queued_at)
                .is_some_and(|age| age <= REQUEST_MAX_AGE) {
                self.respond(e, Err(MailboxError::Expired));
            } else if !gate.permits_start() && !Self::stop_only(&e.request.operation) {
                // Safety loss already disarmed every selection. No delayed
                // enabling/configuration request survives the closed gate.
                self.respond(e, Err(MailboxError::SafetyClosed));
            } else {
                match self.session.operator_request(e.request.clone()) {
                    Ok(mut emitted) => {
                        commands.append(&mut emitted);
                        self.respond(e, Ok(()));
                    }
                    Err(error) => self.respond(e, Err(MailboxError::Session(error))),
                }
            }
        }
        // In case of concurrent client close, disarm again before returning.
        // If a Start is already emitted, its owner must report FailedAndGone
        // if not launched, or stop the actual owned handle and attest join.
        if self.shared.closed.load(Ordering::Acquire) && !closed {
            gate.operator_session = false;
            commands.extend(self.session.update_gate(self.scope, gate)?);
        }
        Ok(commands)
    }

    /// Owner-only evidence. Safety decisions must not disappear when a late
    /// or invalid acknowledgement arrives. Dispatch commands even if result
    /// is an error; admission and actual execution remain distinct.
    pub fn owner_event(&mut self, scope: OwnerScope, event: OwnerEvent, now: Instant)
        -> Result<EventDispatch, SessionError>
    {
        let gate = self.current_gate(now);
        let mut commands = self.session.update_gate(self.scope, gate)?;
        let claim_required = match &event {
            OwnerEvent::Started { engine, ticket, outcome }
                if *outcome != crate::independent_miner_control::StartOutcome::FailedAndGone =>
                Some((engine, *ticket)),
            OwnerEvent::Stopped { engine, ticket, .. } => Some((engine, *ticket)),
            _ => None,
        };
        let result = if scope != self.scope {
            Err(SessionError::WrongOwner)
        } else if claim_required.is_some_and(|(id, ticket)| self.claims.get(id).copied() != Some(ticket)) {
            Err(SessionError::UnclaimedDispatch)
        } else {
            match self.session.owner_event(scope,event) {
                Ok(mut extra) => { commands.append(&mut extra); Ok(()) },
                Err(error) => Err(error),
            }
        };
        Ok(EventDispatch { commands, result })
    }

    /// Consult immediately before native dispatch. A closed capability is
    /// permanent; a Start that was emitted but not launched needs an outcome.
    pub fn is_closed(&self) -> bool { self.shared.closed.load(Ordering::Acquire) }
    pub(crate) fn close_owner(&self) { self.shared.closed.store(true, Ordering::Release); }
}

#[derive(Debug, Clone, PartialEq)]
pub struct OwnerObservation {
    pub scope: OwnerScope,
    pub session_open: bool,
    pub safety: SafetyGate,
    pub devices: Vec<DeviceObservation>,
    pub combined_live_hashrate_hs: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaimError {
    WrongOwner,
    Stale,
    AlreadyClaimed,
    SafetyClosed,
}

#[derive(Debug)]
pub struct EventDispatch {
    pub commands: Vec<Command>,
    pub result: Result<(), SessionError>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::independent_miner_control::{Capability, Limits, StartOutcome, StopOutcome};

    fn gpu()->EngineId { EngineId::Gpu("fixture-device-A".into()) }
    fn scope()->OwnerScope { OwnerScope {network:Network::Testnet10,bridge_epoch:55,worker_pid:100} }
    fn gate(at:Instant)->GateSample {GateSample{observed_at:at,gate:SafetyGate{
        network_allowed:true, identity_verified:true,synchronized:true,observation_fresh:true,
        bridge_ready:true,operator_session:true}}}
    fn pair()->(OperatorMailbox,OwnerMailbox) {
        let mut s=OwnerSession::new(scope()).unwrap();
        s.register(EngineId::Cpu,Capability::Cpu{max_threads:12},Limits::Cpu{threads:2}).unwrap();
        s.register(gpu(),Capability::Gpu{qualified:true,duty_control_verified:false},
            Limits::Gpu{duty_percent:100}).unwrap();
        channel(s)
    }
    fn request(seq:u64,operation:Operation)->OperatorRequest{OperatorRequest{scope:scope(),sequence:seq,operation}}
    fn select(seq:u64,engines:Vec<EngineId>)->OperatorRequest{request(seq,Operation::Select{engines})}
    fn ack_start(o:&mut OwnerMailbox,id:EngineId,now:Instant) {
        let snapshot=o.session().snapshot(&id).unwrap();
        let t=snapshot.ticket;
        let cmd=Command::Start{engine:id.clone(),ticket:t,limits:snapshot.limits};
        let claimed=o.claim_command(scope(),&cmd,now);
        assert!(matches!(claimed,Ok(())|Err(ClaimError::AlreadyClaimed)));
        let batch=o.owner_event(scope(),OwnerEvent::Started{engine:id,ticket:t,outcome:StartOutcome::Running},now).unwrap();
        assert_eq!(batch.result,Ok(()));
        assert!(batch.commands.is_empty());
    }

    #[test]
    fn v67_public_codes_are_stable_and_safe() {
        use crate::independent_miner_control::ControlError as C;
        let cases = [
            (MailboxError::Busy, "busy"),
            (MailboxError::Closed, "session_closed"),
            (MailboxError::WrongOwner, "owner_changed"),
            (MailboxError::Expired, "request_expired"),
            (MailboxError::SafetyClosed, "safety_closed"),
            (MailboxError::Session(SessionError::StaleOrOutOfOrderRequest), "request_out_of_order"),
            (MailboxError::Session(SessionError::NetworkUnsupported), "network_unsupported"),
            (MailboxError::Session(SessionError::Control(C::InvalidLimits)), "invalid_limits"),
            (MailboxError::Session(SessionError::Control(C::FaultNeedsAcknowledgement)), "fault_ack_required"),
            (MailboxError::Session(SessionError::Control(C::StaleTicket)), "transition_pending"),
            (MailboxError::Session(SessionError::Control(C::InvalidTelemetry)), "internal_error"),
        ];
        for (error, code) in cases {
            assert_eq!(error.public_code(), code);
            assert!(code.bytes().all(|c|c.is_ascii_lowercase()||c==b'_'));
        }
    }

    #[test] fn bounded_single_request_and_admission_not_execution() {
        let (c,mut o)=pair(); let now=Instant::now();
        let receipt=c.submit(select(1,vec![EngineId::Cpu,gpu()]),now).unwrap();
        assert!(matches!(c.submit(select(2,vec![]),now),Err(MailboxError::Busy)));
        assert_eq!(receipt.try_receive().unwrap(),None);
        let cmds=o.poll(now,gate(now)).unwrap(); assert_eq!(cmds.len(),2);
        let reply=receipt.try_receive().unwrap().unwrap();
        assert_eq!(reply.result,Ok(()));assert_eq!(reply.next_sequence,Some(2));
        assert_eq!(o.session().snapshot(&gpu()).unwrap().state,State::Starting);
    }

    #[test] fn independent_stop_leaves_other_engine_running() {
        let (c,mut o)=pair();let now=Instant::now();
        let _r=c.submit(select(1,vec![EngineId::Cpu,gpu()]),now).unwrap();
        o.poll(now,gate(now)).unwrap();ack_start(&mut o,EngineId::Cpu,now);ack_start(&mut o,gpu(),now);
        let r=c.submit(select(2,vec![gpu()]),now).unwrap();
        assert!(matches!(o.poll(now,gate(now)).unwrap().as_slice(),[Command::Stop{engine:EngineId::Cpu,..}]));
        assert_eq!(r.try_receive().unwrap().unwrap().result,Ok(()));
        let t=o.session().snapshot(&EngineId::Cpu).unwrap().ticket;
        assert_eq!(o.claim_command(scope(),&Command::Stop{engine:EngineId::Cpu,ticket:t},now),Ok(()));
        let b=o.owner_event(scope(),OwnerEvent::Stopped{engine:EngineId::Cpu,ticket:t,outcome:StopOutcome::Joined},now).unwrap();
        assert_eq!(b.result,Ok(()));
        assert_eq!(o.session().snapshot(&gpu()).unwrap().state,State::Running);
    }

    #[test] fn expired_request_never_starts_after_recovery() {
        let (c,mut o)=pair();let now=Instant::now();let later=now+REQUEST_MAX_AGE+Duration::from_secs(1);
        let r=c.submit(select(1,vec![gpu()]),now).unwrap();
        assert!(o.poll(later,gate(later)).unwrap().is_empty());
        let a=r.try_receive().unwrap().unwrap();assert_eq!(a.result,Err(MailboxError::Expired));
        assert_eq!(a.next_sequence,Some(1));
        assert!(o.poll(later,gate(later)).unwrap().is_empty());
    }

    #[test] fn stale_safety_sample_discards_queued_start_and_stops_active_cpu() {
        let (c,mut o)=pair();let now=Instant::now();
        let _r=c.submit(select(1,vec![EngineId::Cpu]),now).unwrap();
        o.poll(now,gate(now)).unwrap();ack_start(&mut o,EngineId::Cpu,now);
        let later=now+ATTESTATION_MAX_AGE+Duration::from_secs(1);
        let r=c.submit(select(2,vec![EngineId::Cpu,gpu()]),later).unwrap();
        assert!(matches!(o.poll(later,gate(now)).unwrap().as_slice(),[Command::Stop{engine:EngineId::Cpu,..}]));
        assert_eq!(r.try_receive().unwrap().unwrap().result,Err(MailboxError::SafetyClosed));
        assert_eq!(o.session().snapshot(&gpu()).unwrap().state,State::Stopped);
        assert!(o.poll(later,gate(later)).unwrap().is_empty());
    }

    #[test] fn disconnected_client_disarms_even_with_pending_command() {
        let (c,mut o)=pair();let now=Instant::now();
        let _r=c.submit(select(1,vec![EngineId::Cpu]),now).unwrap();
        o.poll(now,gate(now)).unwrap();ack_start(&mut o,EngineId::Cpu,now);
        let r=c.submit(select(2,vec![gpu()]),now).unwrap();
        drop(c);
        assert!(o.is_closed());
        assert!(matches!(o.poll(now,gate(now)).unwrap().as_slice(),[Command::Stop{engine:EngineId::Cpu,..}]));
        assert_eq!(r.try_receive().unwrap().unwrap().result,Err(MailboxError::Closed));
        assert_eq!(o.session().snapshot(&gpu()).unwrap().state,State::Stopped);
    }

    #[test] fn foreign_scope_and_replayed_sequence_do_not_change_state() {
        let (c,mut o)=pair();let now=Instant::now();
        let mut foreign=select(1,vec![gpu()]);foreign.scope.bridge_epoch+=1;
        assert!(matches!(c.submit(foreign,now),Err(MailboxError::WrongOwner)));
        let _r=c.submit(select(1,vec![]),now).unwrap();o.poll(now,gate(now)).unwrap();
        let r=c.submit(select(1,vec![gpu()]),now).unwrap();
        assert!(o.poll(now,gate(now)).unwrap().is_empty());
        assert_eq!(r.try_receive().unwrap().unwrap().result,
            Err(MailboxError::Session(SessionError::StaleOrOutOfOrderRequest)));
        assert_eq!(o.session().snapshot(&gpu()).unwrap().state,State::Stopped);
    }

    #[test] fn owner_drop_closes_receipt_and_rejects_new_requests() {
        let (c,o)=pair();let now=Instant::now();let r=c.submit(select(1,vec![gpu()]),now).unwrap();
        drop(o);
        assert_eq!(r.try_receive(),Err(MailboxError::Closed));
        assert!(matches!(c.submit(select(2,vec![]),now),Err(MailboxError::Closed)));
    }

    #[test] fn invalid_ack_preserves_safety_stop_decision() {
        let (c,mut o)=pair();let now=Instant::now();
        let _r=c.submit(select(1,vec![EngineId::Cpu]),now).unwrap();
        o.poll(now,gate(now)).unwrap();ack_start(&mut o,EngineId::Cpu,now);
        let later=now+ATTESTATION_MAX_AGE+Duration::from_secs(1);
        assert!(!o.start_dispatch_allowed(later));
        let foreign=OwnerScope{bridge_epoch:scope().bridge_epoch+1,..scope()};
        let b=o.owner_event(foreign,OwnerEvent::Gone{engine:gpu(),ticket:0},later).unwrap();
        assert_eq!(b.result,Err(SessionError::WrongOwner));
        assert!(matches!(b.commands.as_slice(),[Command::Stop{engine:EngineId::Cpu,..}]));
    }

    #[test] fn close_or_expired_attestation_blocks_late_dispatch() {
        let (c,mut o)=pair();let now=Instant::now();
        let _r=c.submit(select(1,vec![gpu()]),now).unwrap();
        assert_eq!(o.poll(now,gate(now)).unwrap().len(),1);
        assert!(o.start_dispatch_allowed(now));
        assert!(!o.start_dispatch_allowed(now+ATTESTATION_MAX_AGE+Duration::from_secs(1)));
        c.close();
        assert!(!o.start_dispatch_allowed(now));
    }

    #[test] fn backward_attestation_disarms_existing_cpu() {
        let (c,mut o)=pair();let start=Instant::now();let now=start+Duration::from_secs(1);
        let _r=c.submit(select(1,vec![EngineId::Cpu]),now).unwrap();
        o.poll(now,gate(now)).unwrap();ack_start(&mut o,EngineId::Cpu,now);
        assert!(matches!(o.poll(now,gate(start)).unwrap().as_slice(),[Command::Stop{engine:EngineId::Cpu,..}]));
        assert!(!o.start_dispatch_allowed(now));
    }

    #[test] fn dispatch_ticket_is_single_use_and_scope_bound() {
        let (c,mut o)=pair();let now=Instant::now();
        let _r=c.submit(select(1,vec![gpu()]),now).unwrap();
        let cmd=o.poll(now,gate(now)).unwrap().pop().unwrap();
        let foreign=OwnerScope{bridge_epoch:scope().bridge_epoch+1,..scope()};
        assert_eq!(o.claim_command(foreign,&cmd,now),Err(ClaimError::WrongOwner));
        assert_eq!(o.claim_command(scope(),&cmd,now),Ok(()));
        assert_eq!(o.claim_command(scope(),&cmd,now),Err(ClaimError::AlreadyClaimed));
    }

    #[test] fn late_start_after_cancel_and_recovery_is_rejected() {
        let (c,mut o)=pair();let now=Instant::now();
        let _r=c.submit(select(1,vec![gpu()]),now).unwrap();
        let cmd=o.poll(now,gate(now)).unwrap().pop().unwrap();
        let mut lost=gate(now);lost.gate.synchronized=false;
        o.poll(now,lost).unwrap();
        o.poll(now,gate(now)).unwrap();
        assert!(!o.session().snapshot(&gpu()).unwrap().requested);
        assert_eq!(o.claim_command(scope(),&cmd,now),Err(ClaimError::SafetyClosed));
    }

    #[test] fn expired_gate_rejects_claim_even_without_another_poll() {
        let (c,mut o)=pair();let now=Instant::now();
        let _r=c.submit(select(1,vec![gpu()]),now).unwrap();
        let cmd=o.poll(now,gate(now)).unwrap().pop().unwrap();
        let later=now+ATTESTATION_MAX_AGE+Duration::from_secs(1);
        assert_eq!(o.claim_command(scope(),&cmd,later),Err(ClaimError::SafetyClosed));
    }

    #[test] fn claim_rejects_changed_limits_and_wrong_ticket() {
        let (c,mut o)=pair();let now=Instant::now();
        let _r=c.submit(select(1,vec![EngineId::Cpu]),now).unwrap();
        let cmd=o.poll(now,gate(now)).unwrap().pop().unwrap();
        let ticket=o.session().snapshot(&EngineId::Cpu).unwrap().ticket;
        let wrong=Command::Start{engine:EngineId::Cpu,ticket,limits:Limits::Cpu{threads:11}};
        assert_eq!(o.claim_command(scope(),&wrong,now),Err(ClaimError::Stale));
        let stale=Command::Start{engine:EngineId::Cpu,ticket:0,limits:Limits::Cpu{threads:2}};
        assert_eq!(o.claim_command(scope(),&stale,now),Err(ClaimError::Stale));
        assert_eq!(o.claim_command(scope(),&cmd,now),Ok(()));
    }

    #[test] fn safety_stop_claim_remains_available_after_close() {
        let (c,mut o)=pair();let now=Instant::now();
        let _r=c.submit(select(1,vec![EngineId::Cpu]),now).unwrap();
        let cmd=o.poll(now,gate(now)).unwrap().pop().unwrap();
        assert_eq!(o.claim_command(scope(),&cmd,now),Ok(()));
        ack_start(&mut o,EngineId::Cpu,now);
        c.close();
        let stop=o.poll(now,gate(now)).unwrap().pop().unwrap();
        assert_eq!(o.claim_command(scope(),&stop,now),Ok(()));
        assert_eq!(o.claim_command(scope(),&stop,now),Err(ClaimError::AlreadyClaimed));
    }

    #[test] fn explicit_stop_retry_allowed_while_unsynced() {
        let (c,mut o)=pair();let now=Instant::now();
        let _r=c.submit(select(1,vec![EngineId::Cpu]),now).unwrap();
        o.poll(now,gate(now)).unwrap();ack_start(&mut o,EngineId::Cpu,now);
        let mut lost=gate(now);lost.gate.synchronized=false;
        let stop=o.poll(now,lost).unwrap().pop().unwrap();
        assert_eq!(o.claim_command(scope(),&stop,now),Ok(()));
        let t=o.session().snapshot(&EngineId::Cpu).unwrap().ticket;
        let b=o.owner_event(scope(),OwnerEvent::Stopped{engine:EngineId::Cpu,ticket:t,outcome:StopOutcome::Uncertain},now).unwrap();
        assert_eq!(b.result,Ok(()));
        let r=c.submit(request(2,Operation::RetryStop{engine:EngineId::Cpu}),now).unwrap();
        let cmds=o.poll(now,lost).unwrap();
        assert_eq!(r.try_receive().unwrap().unwrap().result,Ok(()));
        assert!(matches!(cmds.as_slice(),[Command::Stop{engine:EngineId::Cpu,..}]));
        assert_eq!(o.claim_command(scope(),&cmds[0],now),Ok(()));
    }

    #[test] fn mainnet_never_reports_start_dispatch_allowed() {
        let now=Instant::now();
        let s=OwnerSession::new(OwnerScope{network:Network::Mainnet,..scope()}).unwrap();
        let (_c,mut o)=channel(s);
        assert!(o.poll(now,gate(now)).unwrap().is_empty());
        assert!(!o.start_dispatch_allowed(now));
    }

    #[test] fn cancelled_start_requires_terminal_outcome_before_rearm() {
        let (c,mut o)=pair();let now=Instant::now();
        let _r=c.submit(select(1,vec![gpu()]),now).unwrap();
        let old=o.poll(now,gate(now)).unwrap().pop().unwrap();
        let mut lost=gate(now);lost.gate.synchronized=false;
        o.poll(now,lost).unwrap();o.poll(now,gate(now)).unwrap();
        let receipt=c.submit(select(2,vec![gpu()]),now).unwrap();
        assert!(o.poll(now,gate(now)).unwrap().is_empty());
        assert_eq!(receipt.try_receive().unwrap().unwrap().result,
            Err(MailboxError::Session(SessionError::Control(crate::independent_miner_control::ControlError::Busy))));
        assert_eq!(o.claim_command(scope(),&old,now),Err(ClaimError::SafetyClosed));
        let t=o.session().snapshot(&gpu()).unwrap().ticket;
        let b=o.owner_event(scope(),OwnerEvent::Started{engine:gpu(),ticket:t,outcome:StartOutcome::FailedAndGone},now).unwrap();
        assert_eq!(b.result,Ok(()));
        assert_eq!(o.owner_event(scope(),OwnerEvent::Gone{engine:gpu(),ticket:t},now).unwrap().result,Ok(()));
        let _r=c.submit(select(3,vec![gpu()]),now).unwrap();
        let fresh=o.poll(now,gate(now)).unwrap().pop().unwrap();
        assert_ne!(fresh,old);
        assert_eq!(o.claim_command(scope(),&fresh,now),Ok(()));
    }

    #[test] fn unclaimed_start_ack_cannot_mark_engine_running() {
        let (c,mut o)=pair();let now=Instant::now();
        let _r=c.submit(select(1,vec![gpu()]),now).unwrap();
        let cmd=o.poll(now,gate(now)).unwrap().pop().unwrap();
        let t=o.session().snapshot(&gpu()).unwrap().ticket;
        let b=o.owner_event(scope(),OwnerEvent::Started{engine:gpu(),ticket:t,outcome:StartOutcome::Running},now).unwrap();
        assert_eq!(b.result,Err(SessionError::UnclaimedDispatch));
        assert_eq!(o.session().snapshot(&gpu()).unwrap().state,State::Starting);
        assert_eq!(o.claim_command(scope(),&cmd,now),Ok(()));
        assert_eq!(o.owner_event(scope(),OwnerEvent::Started{engine:gpu(),ticket:t,outcome:StartOutcome::Running},now).unwrap().result,Ok(()));
    }

    #[test] fn unclaimed_stop_ack_cannot_mark_engine_stopped() {
        let (c,mut o)=pair();let now=Instant::now();
        let _r=c.submit(select(1,vec![EngineId::Cpu]),now).unwrap();
        o.poll(now,gate(now)).unwrap();ack_start(&mut o,EngineId::Cpu,now);
        let _r=c.submit(select(2,vec![]),now).unwrap();
        let cmd=o.poll(now,gate(now)).unwrap().pop().unwrap();
        let t=o.session().snapshot(&EngineId::Cpu).unwrap().ticket;
        let event=OwnerEvent::Stopped{engine:EngineId::Cpu,ticket:t,outcome:StopOutcome::Joined};
        assert_eq!(o.owner_event(scope(),event.clone(),now).unwrap().result,Err(SessionError::UnclaimedDispatch));
        assert_eq!(o.session().snapshot(&EngineId::Cpu).unwrap().state,State::Stopping);
        assert_eq!(o.claim_command(scope(),&cmd,now),Ok(()));
        assert_eq!(o.owner_event(scope(),event,now).unwrap().result,Ok(()));
    }

    fn metrics(o:&mut OwnerMailbox,id:EngineId,now:Instant,hashes:u64,rate:Option<f64>) {
        use crate::independent_miner_control::Metrics;
        let ticket=o.session().snapshot(&id).unwrap().ticket;
        let e=OwnerEvent::Telemetry{engine:id,ticket,metrics:Metrics{
            hashes,submitted:2,confirmed_blue:1,hashrate_hs:rate},at:now};
        assert_eq!(o.owner_event(scope(),e,now).unwrap().result,Ok(()));
    }

    #[test] fn observation_separates_registered_devices_and_requested_state() {
        let (c,mut o)=pair();let now=Instant::now();
        let view=o.observation_at(now,Duration::from_secs(6));
        assert_eq!(view.devices.len(),2);assert_eq!(view.combined_live_hashrate_hs,None);
        assert!(view.devices.iter().all(|d| d.state==State::Stopped && !d.requested && d.live_metrics.is_none()));
        let _r=c.submit(select(1,vec![EngineId::Cpu]),now).unwrap();
        o.poll(now,gate(now)).unwrap();
        let view=o.observation_at(now,Duration::from_secs(6));
        let cpu=view.devices.iter().find(|d| d.id==EngineId::Cpu).unwrap();
        assert!(cpu.requested);assert_eq!(cpu.state,State::Starting);
        assert!(cpu.live_metrics.is_none());assert!(view.combined_live_hashrate_hs.is_none());
    }

    #[test] fn observations_have_individual_metrics_and_complete_total() {
        let (c,mut o)=pair();let now=Instant::now();
        let _r=c.submit(select(1,vec![EngineId::Cpu,gpu()]),now).unwrap();
        o.poll(now,gate(now)).unwrap();ack_start(&mut o,EngineId::Cpu,now);ack_start(&mut o,gpu(),now);
        metrics(&mut o,EngineId::Cpu,now,100,Some(20.0));
        assert_eq!(o.observation_at(now,Duration::from_secs(6)).combined_live_hashrate_hs,None);
        metrics(&mut o,gpu(),now,200,Some(80.0));
        let v=o.observation_at(now,Duration::from_secs(6));
        assert_eq!(v.combined_live_hashrate_hs,Some(100.0));
        assert_eq!(v.devices[0].live_metrics.unwrap().hashrate_hs,Some(20.0));
        assert_eq!(v.devices[1].live_metrics.unwrap().hashrate_hs,Some(80.0));
    }

    #[test] fn stale_owner_hides_live_data_even_before_next_poll() {
        let (c,mut o)=pair();let now=Instant::now();
        let _r=c.submit(select(1,vec![EngineId::Cpu]),now).unwrap();
        o.poll(now,gate(now)).unwrap();ack_start(&mut o,EngineId::Cpu,now);
        metrics(&mut o,EngineId::Cpu,now,100,Some(20.0));
        let later=now+ATTESTATION_MAX_AGE+Duration::from_secs(1);
        let v=o.observation_at(later,Duration::from_secs(60));
        assert!(!v.safety.observation_fresh);assert_eq!(v.combined_live_hashrate_hs,None);
        assert!(v.devices.iter().all(|d| d.live_metrics.is_none()));
    }

    #[test] fn stale_metric_hidden_even_when_gate_is_fresh() {
        let (c,mut o)=pair();let now=Instant::now();
        let _r=c.submit(select(1,vec![EngineId::Cpu,gpu()]),now).unwrap();
        o.poll(now,gate(now)).unwrap();ack_start(&mut o,EngineId::Cpu,now);ack_start(&mut o,gpu(),now);
        metrics(&mut o,EngineId::Cpu,now,100,Some(20.0));
        metrics(&mut o,gpu(),now,200,Some(80.0));
        let later=now+Duration::from_secs(2);
        o.poll(later,gate(later)).unwrap();
        metrics(&mut o,gpu(),later,400,Some(90.0));
        let v=o.observation_at(later,Duration::from_secs(1));
        assert!(v.safety.permits_start());assert!(v.devices[0].live_metrics.is_none());
        assert_eq!(v.devices[1].live_metrics.unwrap().hashrate_hs,Some(90.0));
        assert!(v.combined_live_hashrate_hs.is_none());
    }

    #[test] fn disconnected_view_hides_metrics_without_falsely_claiming_stop() {
        let (c,mut o)=pair();let now=Instant::now();
        let _r=c.submit(select(1,vec![EngineId::Cpu]),now).unwrap();
        o.poll(now,gate(now)).unwrap();ack_start(&mut o,EngineId::Cpu,now);
        metrics(&mut o,EngineId::Cpu,now,100,Some(0.0));
        assert_eq!(o.observation_at(now,Duration::from_secs(6)).combined_live_hashrate_hs,Some(0.0));
        c.close();
        let v=o.observation_at(now,Duration::from_secs(6));
        assert!(!v.session_open);assert_eq!(v.devices[0].state,State::Running);
        assert!(v.devices[0].live_metrics.is_none());assert!(v.combined_live_hashrate_hs.is_none());
    }

    #[test] fn stopping_engine_does_not_expose_old_live_rate() {
        let (c,mut o)=pair();let now=Instant::now();
        let _r=c.submit(select(1,vec![EngineId::Cpu,gpu()]),now).unwrap();
        o.poll(now,gate(now)).unwrap();ack_start(&mut o,EngineId::Cpu,now);ack_start(&mut o,gpu(),now);
        metrics(&mut o,EngineId::Cpu,now,100,Some(20.0));metrics(&mut o,gpu(),now,200,Some(80.0));
        let _r=c.submit(select(2,vec![gpu()]),now).unwrap();
        let cmds=o.poll(now,gate(now)).unwrap();
        let v=o.observation_at(now,Duration::from_secs(6));
        assert_eq!(v.devices[0].state,State::Stopping);
        assert!(v.devices[0].live_metrics.is_none());assert_eq!(v.combined_live_hashrate_hs,None);
        assert_eq!(o.claim_command(scope(),&cmds[0],now),Ok(()));
        let t=o.session().snapshot(&EngineId::Cpu).unwrap().ticket;
        assert_eq!(o.owner_event(scope(),OwnerEvent::Stopped{engine:EngineId::Cpu,ticket:t,outcome:StopOutcome::Joined},now).unwrap().result,Ok(()));
        assert_eq!(o.observation_at(now,Duration::from_secs(6)).combined_live_hashrate_hs,Some(80.0));
    }
}