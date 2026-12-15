//! Independent engine control, RC20. Pure control plane: never launches a device itself.
//! The native owner must attest transitions; requested state is not observed state.
//! No implicit startup, firmware changes, RPC calls, or device discovery occurs here.
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum EngineId {
    Cpu,
    /// Stable device identifier reported by the qualified device discovery provider.
    Gpu(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limits {
    Cpu { threads: u16 },
    /// Target compute duty, not a claim about actual board power.
    Gpu { duty_percent: u8 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capability {
    Cpu { max_threads: u16 },
    Gpu { qualified: bool, duty_control_verified: bool },
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SafetyGate {
    pub network_allowed: bool,
    pub identity_verified: bool,
    pub synchronized: bool,
    pub observation_fresh: bool,
    pub bridge_ready: bool,
    pub operator_session: bool,
}

impl SafetyGate {
    pub fn permits_start(self) -> bool {
        self.network_allowed && self.identity_verified && self.synchronized
            && self.observation_fresh && self.bridge_ready && self.operator_session
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Stopped,
    Starting,
    Running,
    StopRequired,
    Stopping,
    Faulted,
    /// Worker liveness is unknown. Do not restart until owner confirms it is gone.
    StopFailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlError {
    UnknownEngine,
    DuplicateEngine,
    InvalidLimits,
    Unsupported,
    GateClosed,
    Busy,
    FaultNeedsAcknowledgement,
    StaleTicket,
    WrongTransition,
    InvalidTelemetry,
    CounterOverflow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartOutcome {
    Running,
    FailedAndGone,
    OwnershipUncertain,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopOutcome {
    Joined,
    Uncertain,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Start { engine: EngineId, ticket: u64, limits: Limits },
    Stop { engine: EngineId, ticket: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metrics {
    pub hashes: u64,
    pub submitted: u64,
    pub confirmed_blue: u64,
    /// None means not measured, not zero.
    pub hashrate_hs: Option<f64>,
}

impl Metrics {
    fn valid(self) -> bool {
        self.confirmed_blue <= self.submitted
            && self.hashrate_hs.is_none_or(|v| v.is_finite() && v >= 0.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Snapshot {
    pub requested: bool,
    pub state: State,
    pub limits: Limits,
    pub ticket: u64,
    pub metrics: Option<Metrics>,
}

/// Read-only presentation of one registered device. State is the latest
/// owner-attested transition; live metrics are omitted if not current.
#[derive(Debug, Clone, PartialEq)]
pub struct DeviceObservation {
    pub id: EngineId,
    pub requested: bool,
    pub state: State,
    pub limits: Limits,
    pub capability: Capability,
    pub ticket: u64,
    pub live_metrics: Option<Metrics>,
    pub sample_age: Option<Duration>,
}

#[derive(Debug, Clone)]
struct Slot {
    capability: Capability,
    requested: bool,
    state: State,
    limits: Limits,
    ticket: u64,
    metrics: Option<Metrics>,
    metrics_at: Option<Instant>,
}

#[derive(Debug, Default)]
pub struct IndependentControl {
    gate: SafetyGate,
    engines: BTreeMap<EngineId, Slot>,
}

impl IndependentControl {
    pub fn register(&mut self, id: EngineId, capability: Capability, limits: Limits)
        -> Result<(), ControlError>
    {
        if self.engines.contains_key(&id) { return Err(ControlError::DuplicateEngine); }
        match (&id, capability) {
            (EngineId::Cpu, Capability::Cpu { .. }) => {}
            (EngineId::Gpu(key), Capability::Gpu { .. }) if !key.trim().is_empty() => {}
            _ => return Err(ControlError::InvalidLimits),
        }
        Self::validate_limits(capability, limits)?;
        self.engines.insert(id, Slot { capability, limits, requested: false,
            state: State::Stopped, ticket: 0, metrics: None, metrics_at: None });
        Ok(())
    }

    fn validate_limits(cap: Capability, limits: Limits) -> Result<(), ControlError> {
        match (cap, limits) {
            (Capability::Cpu { max_threads }, Limits::Cpu { threads })
                if threads > 0 && threads <= max_threads => Ok(()),
            (Capability::Gpu { qualified: false, .. }, Limits::Gpu { .. })
                => Err(ControlError::Unsupported),
            (Capability::Gpu { qualified: true, duty_control_verified }, Limits::Gpu { duty_percent })
                if (1..=100).contains(&duty_percent)
                    && (duty_percent == 100 || duty_control_verified) => Ok(()),
            (Capability::Gpu { qualified: true, duty_control_verified: false }, Limits::Gpu { duty_percent })
                if (1..100).contains(&duty_percent) => Err(ControlError::Unsupported),
            _ => Err(ControlError::InvalidLimits),
        }
    }

    fn slot_mut(&mut self, id: &EngineId) -> Result<&mut Slot, ControlError> {
        self.engines.get_mut(id).ok_or(ControlError::UnknownEngine)
    }

    /// Loss of any safety attestation disarms every device. Recovery alone cannot restart them.
    pub fn update_gate(&mut self, gate: SafetyGate) {
        self.gate = gate;
        if !gate.permits_start() { self.stop_all(); }
    }

    /// Changing one device's requested state leaves every other device untouched.
    pub fn request(&mut self, id: &EngineId, enabled: bool) -> Result<(), ControlError> {
        if enabled && !self.gate.permits_start() { return Err(ControlError::GateClosed); }
        let slot = self.slot_mut(id)?;
        if enabled && matches!(slot.state, State::Faulted | State::StopFailed | State::StopRequired) {
            return Err(ControlError::FaultNeedsAcknowledgement);
        }
        // A stop intent is sticky until the native owner confirms it has joined.
        if enabled && (slot.state == State::Stopping
            || (matches!(slot.state, State::Starting | State::Running) && !slot.requested)) {
            return Err(ControlError::Busy);
        }
        slot.requested = enabled;
        Ok(())
    }

    /// Atomic complete selection. Validate all devices before changing any request.
    /// A saved selection is never applied implicitly: the caller must be an explicit
    /// authenticated operator action with a current safety attestation.
    pub fn request_selection(&mut self, selected: &[EngineId]) -> Result<(), ControlError> {
        let set: BTreeSet<&EngineId> = selected.iter().collect();
        if set.len() != selected.len() { return Err(ControlError::DuplicateEngine); }
        if !set.is_empty() && !self.gate.permits_start() { return Err(ControlError::GateClosed); }
        for id in &set {
            let slot = self.engines.get(*id).ok_or(ControlError::UnknownEngine)?;
            if matches!(slot.state, State::Faulted | State::StopFailed | State::StopRequired) {
                return Err(ControlError::FaultNeedsAcknowledgement);
            }
            if slot.state == State::Stopping
                || (matches!(slot.state, State::Starting | State::Running) && !slot.requested) {
                return Err(ControlError::Busy);
            }
        }
        for (id, slot) in &mut self.engines { slot.requested = set.contains(id); }
        Ok(())
    }

    pub fn stop_all(&mut self) {
        for slot in self.engines.values_mut() { slot.requested = false; }
    }

    /// One explicit CPU start. No second queued message and no partial limit
    /// change if the owner is busy, the gate closed or a limit is invalid.
    pub fn request_cpu_start(&mut self, threads: u16) -> Result<(), ControlError> {
        if !self.gate.permits_start() { return Err(ControlError::GateClosed); }
        let slot = self.slot_mut(&EngineId::Cpu)?;
        if slot.state != State::Stopped || slot.requested { return Err(ControlError::Busy); }
        if slot.ticket == u64::MAX { return Err(ControlError::CounterOverflow); }
        let limits = Limits::Cpu { threads };
        Self::validate_limits(slot.capability, limits)?;
        slot.limits = limits;
        slot.requested = true;
        Ok(())
    }

    /// Limits cannot be silently changed while a device is owned by a live worker.
    pub fn configure(&mut self, id: &EngineId, limits: Limits) -> Result<(), ControlError> {
        let slot = self.slot_mut(id)?;
        if slot.state != State::Stopped || slot.requested { return Err(ControlError::Busy); }
        Self::validate_limits(slot.capability, limits)?;
        slot.limits = limits;
        Ok(())
    }

    /// Native owner consumes each emitted command exactly once and returns an outcome.
    pub fn reconcile(&mut self) -> Result<Vec<Command>, ControlError> {
        let permit = self.gate.permits_start();
        let mut commands = Vec::new();
        // Preflight prevents partially applying a transition if a ticket cannot advance.
        for slot in self.engines.values() {
            let transition = (slot.state == State::Stopped && slot.requested && permit)
                || (slot.state == State::Running && (!slot.requested || !permit))
                || slot.state == State::StopRequired;
            if transition && slot.ticket == u64::MAX { return Err(ControlError::CounterOverflow); }
        }
        for (engine, slot) in &mut self.engines {
            if slot.state == State::Stopped && slot.requested && permit {
                slot.ticket += 1;
                slot.state = State::Starting;
                slot.metrics = None;
                slot.metrics_at = None;
                commands.push(Command::Start { engine: engine.clone(), ticket: slot.ticket, limits: slot.limits });
            } else if (slot.state == State::Running && (!slot.requested || !permit))
                || slot.state == State::StopRequired
            {
                slot.ticket += 1;
                slot.state = State::Stopping;
                commands.push(Command::Stop { engine: engine.clone(), ticket: slot.ticket });
            }
        }
        Ok(commands)
    }

    pub fn confirm_start(&mut self, id: &EngineId, ticket: u64, outcome: StartOutcome)
        -> Result<(), ControlError>
    {
        let permit = self.gate.permits_start();
        let slot = self.slot_mut(id)?;
        if slot.ticket != ticket { return Err(ControlError::StaleTicket); }
        if slot.state != State::Starting { return Err(ControlError::WrongTransition); }
        match outcome {
            StartOutcome::Running if permit && slot.requested => slot.state = State::Running,
            StartOutcome::Running => { slot.requested = false; slot.state = State::StopRequired; },
            StartOutcome::FailedAndGone => { slot.requested = false; slot.state = State::Faulted; }
            StartOutcome::OwnershipUncertain => { slot.requested = false; slot.state = State::StopRequired; }
        }
        Ok(())
    }

    pub fn confirm_stop(&mut self, id: &EngineId, ticket: u64, outcome: StopOutcome)
        -> Result<(), ControlError>
    {
        let slot = self.slot_mut(id)?;
        if slot.ticket != ticket { return Err(ControlError::StaleTicket); }
        if slot.state != State::Stopping { return Err(ControlError::WrongTransition); }
        slot.requested = false;
        slot.state = match outcome { StopOutcome::Joined => State::Stopped, StopOutcome::Uncertain => State::StopFailed };
        Ok(())
    }

    /// A device-local failure never implicitly changes another device's request.
    pub fn report_fault(&mut self, id: &EngineId, ticket: u64) -> Result<(), ControlError> {
        let slot = self.slot_mut(id)?;
        if slot.ticket != ticket { return Err(ControlError::StaleTicket); }
        if !matches!(slot.state, State::Running | State::Starting) { return Err(ControlError::WrongTransition); }
        slot.requested = false;
        // A starting owner must finish its start attestation before a stop is issued.
        if slot.state == State::Running { slot.state = State::StopRequired; }
        Ok(())
    }

    /// Only a fresh explicit owner proof permits clearing an uncertain stop.
    pub fn acknowledge_gone(&mut self, id: &EngineId, ticket: u64) -> Result<(), ControlError> {
        let slot = self.slot_mut(id)?;
        if slot.ticket != ticket { return Err(ControlError::StaleTicket); }
        if !matches!(slot.state, State::Faulted | State::StopFailed) { return Err(ControlError::WrongTransition); }
        slot.requested = false;
        slot.state = State::Stopped;
        slot.metrics = None;
        slot.metrics_at = None;
        Ok(())
    }

    pub fn retry_stop(&mut self, id: &EngineId) -> Result<(), ControlError> {
        let slot = self.slot_mut(id)?;
        if slot.state != State::StopFailed { return Err(ControlError::WrongTransition); }
        slot.state = State::StopRequired;
        Ok(())
    }

    pub fn record_metrics(&mut self, id: &EngineId, ticket: u64, sample: Metrics)
        -> Result<(), ControlError>
    {
        self.record_metrics_at(id, ticket, sample, Instant::now())
    }

    /// The trusted owner supplies its local monotonic observation time. The
    /// external UI cannot supply it. Out-of-order observations are rejected.
    pub fn record_metrics_at(&mut self, id: &EngineId, ticket: u64, sample: Metrics, at: Instant)
        -> Result<(), ControlError>
    {
        let slot = self.slot_mut(id)?;
        if slot.metrics_at.is_some_and(|previous| at < previous) {
            return Err(ControlError::InvalidTelemetry);
        }
        if slot.ticket != ticket { return Err(ControlError::StaleTicket); }
        if slot.state != State::Running { return Err(ControlError::WrongTransition); }
        if !sample.valid() || slot.metrics.is_some_and(|previous|
            sample.hashes < previous.hashes || sample.submitted < previous.submitted
                || sample.confirmed_blue < previous.confirmed_blue)
        { return Err(ControlError::InvalidTelemetry); }
        slot.metrics = Some(sample);
        slot.metrics_at = Some(at);
        Ok(())
    }

    pub fn snapshot(&self, id: &EngineId) -> Option<Snapshot> {
        self.engines.get(id).map(|s| Snapshot { requested: s.requested, state: s.state,
            limits: s.limits, ticket: s.ticket, metrics: s.metrics })
    }

    /// Per-engine live rate is unknown if the owner, sample or safety gate is stale.
    pub fn live_hashrate_at(&self, id: &EngineId, now: Instant, max_age: Duration) -> Option<f64> {
        if !self.gate.permits_start() { return None; }
        let slot = self.engines.get(id)?;
        if slot.state != State::Running || !slot.requested { return None; }
        let age = now.checked_duration_since(slot.metrics_at?)?;
        if age > max_age { return None; }
        slot.metrics?.hashrate_hs
    }

    /// A read-only snapshot for presentation. No state transition, device
    /// discovery or hardware action occurs here. Caller supplies freshness
    /// of the owner observation in addition to the internal safety gate.
    pub fn device_observations_at(&self, now: Instant, max_age: Duration, current_owner: bool)
        -> Vec<DeviceObservation>
    {
        self.engines.iter().map(|(id, slot)| {
            let age = slot.metrics_at.and_then(|at| now.checked_duration_since(at));
            let current = current_owner && self.gate.permits_start() && slot.requested
                && slot.state == State::Running && age.is_some_and(|v| v <= max_age);
            DeviceObservation {
                id: id.clone(), requested: slot.requested, state: slot.state,
                limits: slot.limits, capability: slot.capability, ticket: slot.ticket,
                live_metrics: if current { slot.metrics } else { None },
                sample_age: if current { age } else { None },
            }
        }).collect()
    }

    pub fn combined_live_hashrate(&self) -> Option<f64> {
        self.combined_live_hashrate_at(Instant::now(), Duration::from_secs(6))
    }

    /// Do not present a partial, transitional or stale measurement as the total.
    pub fn combined_live_hashrate_at(&self, now: Instant, max_age: Duration) -> Option<f64> {
        if !self.gate.permits_start() || self.engines.values().any(|s|
            matches!(s.state, State::Starting | State::StopRequired | State::Stopping | State::StopFailed)
                || (s.state == State::Running && !s.requested)
        ) { return None; }
        let mut active = self.engines.iter().filter(|(_,s)| s.state == State::Running).peekable();
        active.peek()?;
        let mut total = 0.0;
        for (id,_) in active { total += self.live_hashrate_at(id,now,max_age)?; }
        total.is_finite().then_some(total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn gpu() -> EngineId { EngineId::Gpu("GPU-fixture-A".into()) }
    fn ready() -> SafetyGate { SafetyGate { network_allowed:true, identity_verified:true,
        synchronized:true, observation_fresh:true, bridge_ready:true, operator_session:true } }
    fn controller() -> IndependentControl {
        let mut c=IndependentControl::default();
        c.register(EngineId::Cpu,Capability::Cpu{max_threads:12},Limits::Cpu{threads:4}).unwrap();
        c.register(gpu(),Capability::Gpu{qualified:true,duty_control_verified:true},Limits::Gpu{duty_percent:80}).unwrap();
        c.update_gate(ready()); c
    }
    fn ticket(c: &IndependentControl,id:&EngineId)->u64{c.snapshot(id).unwrap().ticket}
    fn start(c:&mut IndependentControl,id:&EngineId) {
        c.request(id,true).unwrap(); assert!(matches!(c.reconcile().unwrap().as_slice(),[Command::Start{..}]));
        c.confirm_start(id,ticket(c,id),StartOutcome::Running).unwrap();
    }
    #[test] fn default_off_and_no_auto_start() {
        let mut c=controller(); assert!(c.reconcile().unwrap().is_empty());
        assert_eq!(c.snapshot(&EngineId::Cpu).unwrap().state,State::Stopped);
        assert!(!c.snapshot(&gpu()).unwrap().requested);
    }
    #[test] fn cpu_only() {
        let mut c=controller(); start(&mut c,&EngineId::Cpu);
        assert_eq!(c.snapshot(&gpu()).unwrap().state,State::Stopped);
    }
    #[test] fn gpu_only() {
        let mut c=controller(); start(&mut c,&gpu());
        assert_eq!(c.snapshot(&EngineId::Cpu).unwrap().state,State::Stopped);
    }
    #[test] fn both_then_stop_cpu_without_stopping_gpu() {
        let mut c=controller(); c.request(&EngineId::Cpu,true).unwrap(); c.request(&gpu(),true).unwrap();
        assert_eq!(c.reconcile().unwrap().len(),2); assert!(c.reconcile().unwrap().is_empty());
        for id in [EngineId::Cpu,gpu()] {c.confirm_start(&id,ticket(&c,&id),StartOutcome::Running).unwrap();}
        c.request(&EngineId::Cpu,false).unwrap(); let cmds=c.reconcile().unwrap();
        assert!(matches!(cmds.as_slice(),[Command::Stop{engine:EngineId::Cpu,..}]));
        c.confirm_stop(&EngineId::Cpu,ticket(&c,&EngineId::Cpu),StopOutcome::Joined).unwrap();
        assert_eq!(c.snapshot(&gpu()).unwrap().state,State::Running);
    }
    #[test] fn both_then_stop_gpu_without_stopping_cpu() {
        let mut c=controller();start(&mut c,&EngineId::Cpu);start(&mut c,&gpu());c.request(&gpu(),false).unwrap();
        assert!(matches!(c.reconcile().unwrap().as_slice(),[Command::Stop{engine:EngineId::Gpu(_),..}]));
        c.confirm_stop(&gpu(),ticket(&c,&gpu()),StopOutcome::Joined).unwrap();
        assert_eq!(c.snapshot(&EngineId::Cpu).unwrap().state,State::Running);
    }
    #[test] fn selection_is_not_attestation() {
        let mut c=controller();c.request(&gpu(),true).unwrap();c.reconcile().unwrap();
        assert_eq!(c.snapshot(&gpu()).unwrap().state,State::Starting);
        assert_eq!(c.combined_live_hashrate(),None);
    }
    #[test] fn all_safety_bits_required() {
        let mut c=controller();
        for gate in [SafetyGate{network_allowed:false,..ready()},SafetyGate{identity_verified:false,..ready()},
            SafetyGate{synchronized:false,..ready()},SafetyGate{observation_fresh:false,..ready()},
            SafetyGate{bridge_ready:false,..ready()},SafetyGate{operator_session:false,..ready()}] {
            c.update_gate(gate);assert_eq!(c.request(&gpu(),true),Err(ControlError::GateClosed));assert!(c.reconcile().unwrap().is_empty());
        }
    }
    #[test] fn sync_loss_stops_both_no_automatic_resume() {
        let mut c=controller();start(&mut c,&EngineId::Cpu);start(&mut c,&gpu());
        c.update_gate(SafetyGate{synchronized:false,..ready()});assert_eq!(c.reconcile().unwrap().len(),2);
        c.update_gate(ready());for id in [EngineId::Cpu,gpu()] {c.confirm_stop(&id,ticket(&c,&id),StopOutcome::Joined).unwrap();}
        assert!(c.reconcile().unwrap().is_empty());
    }
    #[test] fn stop_during_start_waits_for_attested_owner() {
        let mut c=controller();c.request(&gpu(),true).unwrap();c.reconcile().unwrap();c.request(&gpu(),false).unwrap();
        assert!(c.reconcile().unwrap().is_empty());c.confirm_start(&gpu(),ticket(&c,&gpu()),StartOutcome::Running).unwrap();
        assert!(matches!(c.reconcile().unwrap().as_slice(),[Command::Stop{..}]));
    }
    #[test] fn no_restart_before_stop_join() {
        let mut c=controller();start(&mut c,&gpu());c.request(&gpu(),false).unwrap();c.reconcile().unwrap();
        assert_eq!(c.request(&gpu(),true),Err(ControlError::Busy));
        c.confirm_stop(&gpu(),ticket(&c,&gpu()),StopOutcome::Joined).unwrap();start(&mut c,&gpu());
    }
    #[test] fn gpu_fault_does_not_stop_cpu() {
        let mut c=controller();start(&mut c,&EngineId::Cpu);start(&mut c,&gpu());
        c.report_fault(&gpu(),ticket(&c,&gpu())).unwrap();assert_eq!(c.reconcile().unwrap().len(),1);
        c.confirm_stop(&gpu(),ticket(&c,&gpu()),StopOutcome::Joined).unwrap();
        assert_eq!(c.snapshot(&EngineId::Cpu).unwrap().state,State::Running);
        assert!(!c.snapshot(&gpu()).unwrap().requested);
    }
    #[test] fn uncertain_stop_requires_proof_and_no_duplicate_start() {
        let mut c=controller();start(&mut c,&gpu());c.request(&gpu(),false).unwrap();c.reconcile().unwrap();
        c.confirm_stop(&gpu(),ticket(&c,&gpu()),StopOutcome::Uncertain).unwrap();
        assert_eq!(c.request(&gpu(),true),Err(ControlError::FaultNeedsAcknowledgement));
        c.retry_stop(&gpu()).unwrap();assert!(matches!(c.reconcile().unwrap().as_slice(),[Command::Stop{..}]));
        c.confirm_stop(&gpu(),ticket(&c,&gpu()),StopOutcome::Joined).unwrap();assert!(c.reconcile().unwrap().is_empty());
    }
    #[test] fn uncertain_start_requires_stop() {
        let mut c=controller();c.request(&gpu(),true).unwrap();c.reconcile().unwrap();
        c.confirm_start(&gpu(),ticket(&c,&gpu()),StartOutcome::OwnershipUncertain).unwrap();
        assert!(matches!(c.reconcile().unwrap().as_slice(),[Command::Stop{..}]));
    }
    #[test] fn stale_ticket_rejected() {
        let mut c=controller();start(&mut c,&gpu());let old=ticket(&c,&gpu());c.request(&gpu(),false).unwrap();c.reconcile().unwrap();
        assert_eq!(c.confirm_stop(&gpu(),old,StopOutcome::Joined),Err(ControlError::StaleTicket));
    }
    #[test] fn capability_and_limits_validation() {
        let mut c=controller();
        assert_eq!(c.configure(&EngineId::Cpu,Limits::Cpu{threads:13}),Err(ControlError::InvalidLimits));
        assert_eq!(c.configure(&EngineId::Cpu,Limits::Cpu{threads:0}),Err(ControlError::InvalidLimits));
        assert_eq!(c.register(EngineId::Gpu("B".into()),Capability::Gpu{qualified:false,duty_control_verified:false},Limits::Gpu{duty_percent:100}),Err(ControlError::Unsupported));
        assert_eq!(c.register(EngineId::Gpu("C".into()),Capability::Gpu{qualified:true,duty_control_verified:false},Limits::Gpu{duty_percent:80}),Err(ControlError::Unsupported));
        assert!(c.register(EngineId::Gpu("C".into()),Capability::Gpu{qualified:true,duty_control_verified:false},Limits::Gpu{duty_percent:100}).is_ok());
    }
    #[test] fn multi_device_independent_selection() {
        let mut c=controller();let second=EngineId::Gpu("B".into());
        c.register(second.clone(),Capability::Gpu{qualified:true,duty_control_verified:true},Limits::Gpu{duty_percent:50}).unwrap();
        start(&mut c,&gpu());start(&mut c,&second);c.request(&second,false).unwrap();
        assert!(matches!(c.reconcile().unwrap().as_slice(),[Command::Stop{engine,..}] if engine==&second));
        assert_eq!(c.snapshot(&gpu()).unwrap().state,State::Running);
    }
    #[test] fn distinct_metrics_and_unknown_total() {
        let mut c=controller();start(&mut c,&EngineId::Cpu);start(&mut c,&gpu());
        c.record_metrics(&EngineId::Cpu,ticket(&c,&EngineId::Cpu),Metrics{hashes:100,submitted:2,confirmed_blue:1,hashrate_hs:Some(10.0)}).unwrap();
        assert_eq!(c.combined_live_hashrate(),None);
        c.record_metrics(&gpu(),ticket(&c,&gpu()),Metrics{hashes:200,submitted:3,confirmed_blue:2,hashrate_hs:Some(20.0)}).unwrap();
        assert_eq!(c.combined_live_hashrate(),Some(30.0));
        assert_eq!(c.snapshot(&EngineId::Cpu).unwrap().metrics.unwrap().hashes,100);
        assert_eq!(c.snapshot(&gpu()).unwrap().metrics.unwrap().hashes,200);
    }
    #[test] fn invalid_telemetry_rejected() {
        let mut c=controller();start(&mut c,&gpu());let t=ticket(&c,&gpu());
        assert_eq!(c.record_metrics(&gpu(),t,Metrics{hashes:1,submitted:0,confirmed_blue:1,hashrate_hs:Some(1.0)}),Err(ControlError::InvalidTelemetry));
        assert_eq!(c.record_metrics(&gpu(),t,Metrics{hashes:1,submitted:0,confirmed_blue:0,hashrate_hs:Some(f64::NAN)}),Err(ControlError::InvalidTelemetry));
        c.record_metrics(&gpu(),t,Metrics{hashes:2,submitted:0,confirmed_blue:0,hashrate_hs:Some(1.0)}).unwrap();
        assert_eq!(c.record_metrics(&gpu(),t,Metrics{hashes:1,submitted:0,confirmed_blue:0,hashrate_hs:Some(1.0)}),Err(ControlError::InvalidTelemetry));
    }
    #[test] fn master_stop_and_live_limit_changes() {
        let mut c=controller();start(&mut c,&gpu());start(&mut c,&EngineId::Cpu);
        assert_eq!(c.configure(&EngineId::Cpu,Limits::Cpu{threads:1}),Err(ControlError::Busy));
        c.stop_all();assert_eq!(c.reconcile().unwrap().len(),2);
    }

    #[test] fn full_selection_is_atomic() {
        let mut c=controller();
        c.request_selection(&[EngineId::Cpu,gpu()]).unwrap();
        assert_eq!(c.reconcile().unwrap().len(),2);
        assert_eq!(c.request_selection(&[EngineId::Gpu("unregistered".into())]),Err(ControlError::UnknownEngine));
        assert!(c.snapshot(&EngineId::Cpu).unwrap().requested && c.snapshot(&gpu()).unwrap().requested);
        assert_eq!(c.request_selection(&[EngineId::Cpu,EngineId::Cpu]),Err(ControlError::DuplicateEngine));
        assert!(c.snapshot(&EngineId::Cpu).unwrap().requested && c.snapshot(&gpu()).unwrap().requested);
    }
    #[test] fn full_selection_cannot_start_partial_on_closed_gate() {
        let mut c=controller();c.update_gate(SafetyGate{synchronized:false,..ready()});
        assert_eq!(c.request_selection(&[EngineId::Cpu,gpu()]),Err(ControlError::GateClosed));
        assert!(!c.snapshot(&EngineId::Cpu).unwrap().requested && !c.snapshot(&gpu()).unwrap().requested);
        assert!(c.reconcile().unwrap().is_empty());
    }
    #[test] fn full_selection_can_stop_only_one_running_engine() {
        let mut c=controller();start(&mut c,&EngineId::Cpu);start(&mut c,&gpu());
        c.request_selection(&[gpu()]).unwrap();
        assert!(matches!(c.reconcile().unwrap().as_slice(),[Command::Stop{engine:EngineId::Cpu,..}]));
        assert_eq!(c.snapshot(&gpu()).unwrap().state,State::Running);
    }
    #[test] fn stale_and_out_of_order_rates_are_unknown_or_rejected() {
        let mut c=controller();start(&mut c,&gpu());let t=ticket(&c,&gpu());
        let at=Instant::now();let sample=Metrics{hashes:200,submitted:3,confirmed_blue:2,hashrate_hs:Some(20.0)};
        c.record_metrics_at(&gpu(),t,sample,at).unwrap();
        assert_eq!(c.live_hashrate_at(&gpu(),at+Duration::from_secs(6),Duration::from_secs(6)),Some(20.0));
        assert_eq!(c.combined_live_hashrate_at(at+Duration::from_secs(7),Duration::from_secs(6)),None);
        c.record_metrics_at(&gpu(),t,sample,at+Duration::from_secs(1)).unwrap();
        assert_eq!(c.record_metrics_at(&gpu(),t,sample,at),Err(ControlError::InvalidTelemetry));
    }
    #[test] fn no_total_when_other_engine_has_unresolved_transition() {
        let mut c=controller();start(&mut c,&gpu());let at=Instant::now();
        c.record_metrics_at(&gpu(),ticket(&c,&gpu()),Metrics{hashes:200,submitted:3,confirmed_blue:2,hashrate_hs:Some(20.0)},at).unwrap();
        c.request(&EngineId::Cpu,true).unwrap();c.reconcile().unwrap();
        assert_eq!(c.live_hashrate_at(&gpu(),at,Duration::from_secs(6)),Some(20.0));
        assert_eq!(c.combined_live_hashrate_at(at,Duration::from_secs(6)),None);
    }
    #[test]
    fn v67_gate_recovery_cannot_cancel_pending_stop() {
        let mut c = controller();
        start(&mut c, &gpu());
        let at = Instant::now();
        c.record_metrics_at(&gpu(), ticket(&c, &gpu()),
            Metrics { hashes: 10, submitted: 0, confirmed_blue: 0, hashrate_hs: Some(5.0) }, at).unwrap();
        c.update_gate(SafetyGate { synchronized: false, ..ready() });
        c.update_gate(ready());
        assert_eq!(c.live_hashrate_at(&gpu(), at, Duration::from_secs(6)), None);
        assert_eq!(c.combined_live_hashrate_at(at, Duration::from_secs(6)), None);
        assert!(c.device_observations_at(at, Duration::from_secs(6), true)
            .iter().all(|d| d.live_metrics.is_none()));
        assert_eq!(c.request(&gpu(), true), Err(ControlError::Busy));
        assert_eq!(c.request_selection(&[gpu()]), Err(ControlError::Busy));
        assert!(matches!(c.reconcile().unwrap().as_slice(), [Command::Stop { .. }]));
        c.confirm_stop(&gpu(), ticket(&c, &gpu()), StopOutcome::Joined).unwrap();
        assert!(c.reconcile().unwrap().is_empty());
    }

    #[test]
    fn v67_late_start_ack_after_manual_stop_requires_join() {
        let mut c = controller();
        c.request(&gpu(), true).unwrap();
        c.reconcile().unwrap();
        let t = ticket(&c, &gpu());
        c.request(&gpu(), false).unwrap();
        c.confirm_start(&gpu(), t, StartOutcome::Running).unwrap();
        assert_eq!(c.snapshot(&gpu()).unwrap().state, State::StopRequired);
        assert!(matches!(c.reconcile().unwrap().as_slice(), [Command::Stop { .. }]));
        assert_eq!(c.confirm_start(&gpu(), t, StartOutcome::Running), Err(ControlError::StaleTicket));
        c.confirm_stop(&gpu(), ticket(&c, &gpu()), StopOutcome::Joined).unwrap();
        assert!(c.reconcile().unwrap().is_empty());
    }

    #[test]
    fn v67_manual_stop_cannot_be_withdrawn_before_reconcile() {
        let mut c = controller();
        start(&mut c, &gpu());
        c.request(&gpu(), false).unwrap();
        assert_eq!(c.request(&gpu(), true), Err(ControlError::Busy));
        assert_eq!(c.request_selection(&[gpu()]), Err(ControlError::Busy));
        assert!(matches!(c.reconcile().unwrap().as_slice(), [Command::Stop { .. }]));
    }

    #[test] fn lost_safety_suppresses_rate_before_stop_ack() {
        let mut c=controller();start(&mut c,&gpu());let at=Instant::now();
        c.record_metrics_at(&gpu(),ticket(&c,&gpu()),Metrics{hashes:200,submitted:3,confirmed_blue:2,hashrate_hs:Some(20.0)},at).unwrap();
        c.update_gate(SafetyGate{observation_fresh:false,..ready()});
        assert_eq!(c.live_hashrate_at(&gpu(),at,Duration::from_secs(6)),None);
        assert_eq!(c.combined_live_hashrate_at(at,Duration::from_secs(6)),None);
        assert_eq!(c.reconcile().unwrap().len(),1);
    }
}
