//! Read-only device observations. This is a serialization/validation contract,
//! not an IPC endpoint, hardware discovery service or worker controller.
//! An existing authenticated local owner must supply the scope and receive
//! timestamp. JSON, a PID or a claimed epoch alone is NOT authentication.
use crate::independent_miner_control::{Capability, EngineId, Limits, State};
use crate::independent_miner_mailbox::OwnerObservation;
use crate::independent_miner_session::{Network, OwnerScope};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet,time::{Duration,Instant}};

pub const MAX_FRAME_BYTES: usize = 16_384;
pub const MAX_DEVICES: usize = 17;
pub const MAX_FRAME_AGE: Duration = Duration::from_secs(3);
pub const MAX_SAMPLE_AGE: Duration = Duration::from_secs(6);

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum FrameError {
    InvalidScope, InvalidSequence, InvalidFrame, InvalidDevice,
    InvalidMetric, Oversized, Stale, ClockRegression, Codec,
}

#[derive(Debug,Clone,Copy,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum DeviceState { Stopped, Starting, Running, StopRequired, Stopping, Faulted, StopFailed }
impl From<State> for DeviceState {
    fn from(s:State)->Self { match s {
        State::Stopped=>Self::Stopped, State::Starting=>Self::Starting,
        State::Running=>Self::Running, State::StopRequired=>Self::StopRequired,
        State::Stopping=>Self::Stopping, State::Faulted=>Self::Faulted, State::StopFailed=>Self::StopFailed
    }}
}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum Backend { Cpu, Gpu }

/// u64 counters use canonical decimal strings to preserve exact JS values.
#[derive(Debug,Clone,PartialEq,Serialize,Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct DeviceMetric {
    pub hashes:String,
    pub submitted:String,
    pub confirmed_blue:String,
    pub hashrate_hs:Option<f64>,
    pub sample_age_ms:u32,
}
#[derive(Debug,Clone,PartialEq,Serialize,Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct DeviceStatus {
    pub device_id:String,
    pub backend:Backend,
    /// Last owner-attested state; not a claim of current device liveness.
    pub last_state:DeviceState,
    pub requested:bool,
    pub ticket:String,
    pub threads:Option<u16>,
    pub max_threads:Option<u16>,
    pub compute_duty_percent:Option<u8>,
    pub duty_control_verified:Option<bool>,
    pub live:Option<DeviceMetric>,
}
#[derive(Debug,Clone,PartialEq,Serialize,Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct DeviceFrame {
    pub version:u8,
    pub network:String,
    pub worker_pid:u32,
    pub bridge_epoch:String,
    pub sequence:String,
    pub session_open:bool,
    pub measurements_current:bool,
    /// Only registered engine coverage, never a hardware inventory claim.
    pub devices:Vec<DeviceStatus>,
}
#[derive(Debug,Clone,PartialEq,Serialize)]
#[serde(rename_all="camelCase")]
pub struct ReceivedView {
    pub frame:DeviceFrame,
    pub combined_live_hashrate_hs:Option<f64>,
}
fn network_name(n:Network)->&'static str {match n{
    Network::Mainnet=>"mainnet",Network::Testnet10=>"testnet10",Network::Testnet13=>"testnet13"
}}
fn decimal(s:&str)->Option<u64>{
    if s.is_empty() || s.len()>20 || !s.bytes().all(|b|b.is_ascii_digit()) { return None; }
    let value=s.parse::<u64>().ok()?;
    (value.to_string()==s).then_some(value)
}
fn age_ms(d:Duration)->u32 {u32::try_from(d.as_millis()).unwrap_or(u32::MAX)}
fn valid_scope(s:OwnerScope)->bool{
    s.worker_pid!=0 && s.bridge_epoch!=0 && s.network!=Network::Mainnet
}
fn valid_gpu_id(id:&str)->bool{
    !id.is_empty() && id.len()<=64 && id.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'-'|b'_'|b'.'|b':'))
}

impl DeviceFrame {
    pub fn project(observation:&OwnerObservation,sequence:u64)->Result<Self,FrameError>{
        let scope=observation.scope;
        if !valid_scope(scope){return Err(FrameError::InvalidScope);}
        if sequence==0{return Err(FrameError::InvalidSequence);}
        if observation.devices.len()>MAX_DEVICES{return Err(FrameError::Oversized);}
        let current=observation.session_open && observation.safety.permits_start();
        let mut devices=Vec::with_capacity(observation.devices.len());
        for d in &observation.devices {
            let (id,backend,threads,max_threads,duty,verified)=match (&d.id,d.capability,d.limits){
                (EngineId::Cpu,Capability::Cpu{max_threads},Limits::Cpu{threads})=>
                    ("cpu".to_string(),Backend::Cpu,Some(threads),Some(max_threads),None,None),
                (EngineId::Gpu(id),Capability::Gpu{qualified:true,duty_control_verified},Limits::Gpu{duty_percent})
                    if valid_gpu_id(id)=>
                    (format!("gpu:{id}"),Backend::Gpu,None,None,Some(duty_percent),Some(duty_control_verified)),
                _=>return Err(FrameError::InvalidDevice)
            };
            let live=if current && d.requested && d.state==State::Running {
                match (d.live_metrics,d.sample_age){
                    (Some(m),Some(age)) if age<=MAX_SAMPLE_AGE=>Some(DeviceMetric{
                        hashes:m.hashes.to_string(),submitted:m.submitted.to_string(),
                        confirmed_blue:m.confirmed_blue.to_string(),hashrate_hs:m.hashrate_hs,
                        sample_age_ms:age_ms(age)
                    }),
                    _=>None
                }
            }else{None};
            devices.push(DeviceStatus{device_id:id,backend,last_state:d.state.into(),requested:d.requested,
                ticket:d.ticket.to_string(),threads,max_threads,compute_duty_percent:duty,duty_control_verified:verified,live});
        }
        let f=Self{version:2,network:network_name(scope.network).into(),worker_pid:scope.worker_pid,
            bridge_epoch:scope.bridge_epoch.to_string(),sequence:sequence.to_string(),
            session_open:observation.session_open,measurements_current:current,devices};
        f.validate(scope)?;
        Ok(f)
    }
    fn validate(&self,expected:OwnerScope)->Result<u64,FrameError>{
        if self.version!=2{return Err(FrameError::InvalidFrame);}
        if !valid_scope(expected)||self.worker_pid!=expected.worker_pid
            ||self.network!=network_name(expected.network)||decimal(&self.bridge_epoch)!=Some(expected.bridge_epoch){
            return Err(FrameError::InvalidScope);
        }
        let seq=decimal(&self.sequence).filter(|v|*v>0).ok_or(FrameError::InvalidSequence)?;
        if self.measurements_current && !self.session_open{return Err(FrameError::InvalidFrame);}
        if self.devices.len()>MAX_DEVICES{return Err(FrameError::Oversized);}
        let mut seen=BTreeSet::new();
        for d in &self.devices{
            if !seen.insert(&d.device_id){return Err(FrameError::InvalidDevice);}
            let ticket=decimal(&d.ticket).ok_or(FrameError::InvalidDevice)?;
            if ticket==0 && d.last_state!=DeviceState::Stopped{return Err(FrameError::InvalidDevice);}
            match d.backend{
                Backend::Cpu=>{
                    if d.device_id!="cpu"||d.compute_duty_percent.is_some()||d.duty_control_verified.is_some()
                        ||!matches!((d.threads,d.max_threads),(Some(a),Some(b)) if a>0 && a<=b){
                        return Err(FrameError::InvalidDevice);
                    }
                }
                Backend::Gpu=>{
                    if expected.network!=Network::Testnet10||d.threads.is_some()||d.max_threads.is_some()
                        ||!d.device_id.strip_prefix("gpu:").is_some_and(valid_gpu_id)
                        ||!matches!((d.compute_duty_percent,d.duty_control_verified),(Some(100),Some(_))|(Some(1..=99),Some(true))){
                        return Err(FrameError::InvalidDevice);
                    }
                }
            }
            if let Some(m)=&d.live{
                if !self.measurements_current||!d.requested||d.last_state!=DeviceState::Running
                    ||u64::from(m.sample_age_ms)>MAX_SAMPLE_AGE.as_millis() as u64
                    ||decimal(&m.hashes).is_none()
                    ||!matches!((decimal(&m.confirmed_blue),decimal(&m.submitted)),(Some(a),Some(b)) if a<=b)
                    ||m.hashrate_hs.is_some_and(|v|!v.is_finite()||v<0.0){
                    return Err(FrameError::InvalidMetric);
                }
            }
        }
        Ok(seq)
    }
    pub fn encode(&self,expected:OwnerScope)->Result<Vec<u8>,FrameError>{
        self.validate(expected)?;
        let bytes=serde_json::to_vec(self).map_err(|_|FrameError::Codec)?;
        if bytes.len()>MAX_FRAME_BYTES{return Err(FrameError::Oversized);}
        Ok(bytes)
    }
    fn decode(bytes:&[u8],expected:OwnerScope)->Result<(Self,u64),FrameError>{
        if bytes.len()>MAX_FRAME_BYTES{return Err(FrameError::Oversized);}
        let value:Self=serde_json::from_slice(bytes).map_err(|_|FrameError::Codec)?;
        let seq=value.validate(expected)?;
        Ok((value,seq))
    }
    fn complete_rate(&self)->Option<f64>{
        if !self.session_open||!self.measurements_current||self.devices.iter().any(|d|
            matches!(d.last_state,DeviceState::Starting|DeviceState::StopRequired|DeviceState::Stopping|DeviceState::StopFailed)
                || (d.last_state==DeviceState::Running&&!d.requested)){
            return None;
        }
        let mut any=false;
        let mut sum=0.0;
        for d in self.devices.iter().filter(|d|d.last_state==DeviceState::Running){
            any=true;sum+=d.live.as_ref()?.hashrate_hs?;
        }
        (any&&sum.is_finite()).then_some(sum)
    }
}

/// A read-only cache for the authenticated owner's status consumer.
/// Must be newly constructed on an independently verified owner change.
/// Receiving JSON never grants permission to operate a device.
pub struct StatusReceiver {
    expected:OwnerScope,
    last_sequence:u64,
    last_received:Option<Instant>,
    cached:Option<DeviceFrame>,
}
impl StatusReceiver {
    pub fn new(expected:OwnerScope)->Result<Self,FrameError>{
        if !valid_scope(expected){return Err(FrameError::InvalidScope);}
        Ok(Self{expected,last_sequence:0,last_received:None,cached:None})
    }
    pub fn invalidate(&mut self){self.cached=None;}
    /// received_at is the trusted local ingestion timestamp, not part of JSON.
    pub fn receive(&mut self,bytes:&[u8],received_at:Instant)->Result<(),FrameError>{
        if self.last_received.is_some_and(|last|received_at<last){
            self.invalidate();return Err(FrameError::ClockRegression);
        }
        let (frame,seq)=match DeviceFrame::decode(bytes,self.expected){
            Ok(v)=>v,Err(e)=>{self.invalidate();return Err(e);}
        };
        if seq<=self.last_sequence{self.invalidate();return Err(FrameError::InvalidSequence);}
        self.last_sequence=seq;
        self.last_received=Some(received_at);
        self.cached=Some(frame);
        Ok(())
    }
    pub fn view(&self,now:Instant)->Option<ReceivedView>{
        let elapsed=now.checked_duration_since(self.last_received?)?;
        if elapsed>MAX_FRAME_AGE{return None;}
        let mut frame=self.cached.clone()?;
        for d in &mut frame.devices{
            if let Some(m)=&mut d.live{
                let age=Duration::from_millis(u64::from(m.sample_age_ms)).saturating_add(elapsed);
                if age>MAX_SAMPLE_AGE{d.live=None;}else{m.sample_age_ms=age_ms(age);}
            }
        }
        let total=frame.complete_rate();
        Some(ReceivedView{frame,combined_live_hashrate_hs:total})
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use crate::independent_miner_control::{DeviceObservation,Metrics,SafetyGate};
    fn scope()->OwnerScope{OwnerScope{network:Network::Testnet10,bridge_epoch:9007199254740993,worker_pid:123}}
    fn gate()->SafetyGate{SafetyGate{network_allowed:true,identity_verified:true,synchronized:true,observation_fresh:true,bridge_ready:true,operator_session:true}}
    fn cpu(rate:Option<f64>,age:Duration)->DeviceObservation{
        DeviceObservation{id:EngineId::Cpu,requested:true,state:State::Running,limits:Limits::Cpu{threads:2},
            capability:Capability::Cpu{max_threads:12},ticket:1,live_metrics:Some(Metrics{hashes:9007199254740993,submitted:4,confirmed_blue:3,hashrate_hs:rate}),sample_age:Some(age)}
    }
    fn gpu(id:&str,rate:Option<f64>)->DeviceObservation{
        DeviceObservation{id:EngineId::Gpu(id.into()),requested:true,state:State::Running,
            limits:Limits::Gpu{duty_percent:100},capability:Capability::Gpu{qualified:true,duty_control_verified:false},
            ticket:2,live_metrics:Some(Metrics{hashes:100,submitted:2,confirmed_blue:1,hashrate_hs:rate}),
            sample_age:Some(Duration::ZERO)}
    }
    fn sample()->OwnerObservation{OwnerObservation{scope:scope(),session_open:true,safety:gate(),
        devices:vec![cpu(Some(12.5),Duration::ZERO),gpu("fixture-a",Some(80.0)),gpu("fixture-b",Some(7.5))],
        combined_live_hashrate_hs:Some(999.0)}}
    fn frame(seq:u64)->DeviceFrame{DeviceFrame::project(&sample(),seq).unwrap()}
    fn bytes(seq:u64)->Vec<u8>{frame(seq).encode(scope()).unwrap()}
    fn accept(f:&DeviceFrame)->Result<ReceivedView,FrameError>{let now=Instant::now();let mut r=StatusReceiver::new(scope())?;r.receive(&f.encode(scope())?,now)?;r.view(now).ok_or(FrameError::Stale)}
    #[test]fn round_trip_and_exact_counters(){let v=accept(&frame(1)).unwrap();assert_eq!(v.frame.devices.len(),3);assert_eq!(v.frame.bridge_epoch,"9007199254740993");assert_eq!(v.frame.devices[0].live.as_ref().unwrap().hashes,"9007199254740993");assert_eq!(v.combined_live_hashrate_hs,Some(100.0));}
    #[test]fn total_is_recomputed_and_never_partial(){let mut f=frame(1);f.devices[1].live=None;assert_eq!(accept(&f).unwrap().combined_live_hashrate_hs,None);}
    #[test]fn known_zero_distinct_from_unknown(){let mut f=frame(1);for d in &mut f.devices{d.live.as_mut().unwrap().hashrate_hs=Some(0.0);}assert_eq!(accept(&f).unwrap().combined_live_hashrate_hs,Some(0.0));f.devices[0].live.as_mut().unwrap().hashrate_hs=None;assert_eq!(accept(&f).unwrap().combined_live_hashrate_hs,None);}
    #[test]fn session_and_gate_loss_hide_metrics(){let mut o=sample();o.session_open=false;let f=DeviceFrame::project(&o,1).unwrap();assert!(f.devices.iter().all(|d|d.live.is_none()));assert_eq!(accept(&f).unwrap().combined_live_hashrate_hs,None);o.session_open=true;o.safety.synchronized=false;assert!(DeviceFrame::project(&o,2).unwrap().devices.iter().all(|d|d.live.is_none()));}
    #[test]fn exact_scope_required(){let now=Instant::now();let mut r=StatusReceiver::new(OwnerScope{bridge_epoch:1,..scope()}).unwrap();assert_eq!(r.receive(&bytes(1),now),Err(FrameError::InvalidScope));assert!(r.view(now).is_none());}
    #[test]fn rejects_duplicate_or_backward_sequence(){let now=Instant::now();let mut r=StatusReceiver::new(scope()).unwrap();r.receive(&bytes(3),now).unwrap();assert_eq!(r.receive(&bytes(3),now),Err(FrameError::InvalidSequence));assert!(r.view(now).is_none());assert_eq!(r.receive(&bytes(2),now),Err(FrameError::InvalidSequence));r.receive(&bytes(4),now).unwrap();assert!(r.view(now).is_some());}
    #[test]fn receive_clock_regression_invalidates(){let t=Instant::now();let mut r=StatusReceiver::new(scope()).unwrap();r.receive(&bytes(1),t+Duration::from_secs(1)).unwrap();assert_eq!(r.receive(&bytes(2),t),Err(FrameError::ClockRegression));assert!(r.view(t+Duration::from_secs(1)).is_none());}
    #[test]fn expires_frame_and_adds_sample_age(){let t=Instant::now();let mut f=frame(1);f.devices[0].live.as_mut().unwrap().sample_age_ms=5000;let mut r=StatusReceiver::new(scope()).unwrap();r.receive(&f.encode(scope()).unwrap(),t).unwrap();let v=r.view(t+Duration::from_secs(2)).unwrap();assert!(v.frame.devices[0].live.is_none());assert_eq!(v.frame.devices[1].live.as_ref().unwrap().sample_age_ms,2000);assert!(v.combined_live_hashrate_hs.is_none());assert!(r.view(t+Duration::from_secs(4)).is_none());}
    #[test]fn malformed_or_large_frame_never_retains_current(){let t=Instant::now();let mut r=StatusReceiver::new(scope()).unwrap();r.receive(&bytes(1),t).unwrap();assert_eq!(r.receive(b"{}",t),Err(FrameError::Codec));assert!(r.view(t).is_none());assert_eq!(r.receive(&vec![0;MAX_FRAME_BYTES+1],t),Err(FrameError::Oversized));}
    #[test]fn strict_fields_and_decimal_values(){let t=Instant::now();let mut r=StatusReceiver::new(scope()).unwrap();let mut j=serde_json::to_value(frame(1)).unwrap();j["unexpected"]=serde_json::json!(true);assert_eq!(r.receive(&serde_json::to_vec(&j).unwrap(),t),Err(FrameError::Codec));let mut f=frame(1);f.devices[0].live.as_mut().unwrap().hashes="01".into();assert_eq!(f.encode(scope()),Err(FrameError::InvalidMetric));}
    #[test]fn rejects_duplicate_invalid_or_wrong_network_devices(){let mut f=frame(1);f.devices[1]=f.devices[0].clone();assert_eq!(f.encode(scope()),Err(FrameError::InvalidDevice));let mut f=frame(1);f.devices[1].device_id="gpu:invalid;id".into();assert_eq!(f.encode(scope()),Err(FrameError::InvalidDevice));let mut o=sample();o.scope.network=Network::Testnet13;assert_eq!(DeviceFrame::project(&o,1),Err(FrameError::InvalidDevice));}
    #[test]fn rejects_bad_metrics_and_unqualified_limits(){let mut f=frame(1);f.devices[0].live.as_mut().unwrap().confirmed_blue="9".into();assert_eq!(f.encode(scope()),Err(FrameError::InvalidMetric));let mut f=frame(1);f.devices[0].live.as_mut().unwrap().hashrate_hs=Some(f64::NAN);assert_eq!(f.encode(scope()),Err(FrameError::InvalidMetric));let mut f=frame(1);f.devices[1].compute_duty_percent=Some(80);assert_eq!(f.encode(scope()),Err(FrameError::InvalidDevice));}
    #[test]fn unresolved_stop_and_start_do_not_claim_total(){for state in [DeviceState::Starting,DeviceState::Stopping,DeviceState::StopRequired,DeviceState::StopFailed]{let mut f=frame(1);f.devices[0].last_state=state;f.devices[0].live=None;assert_eq!(accept(&f).unwrap().combined_live_hashrate_hs,None);}}
    #[test]
    fn v67_stop_requested_suppresses_live_metrics_at_wire_boundary() {
        let mut observation=sample();
        observation.devices[0].requested=false;
        let projected=DeviceFrame::project(&observation,1).unwrap();
        assert!(projected.devices[0].live.is_none());
        assert_eq!(accept(&projected).unwrap().combined_live_hashrate_hs,None);
        let mut invalid=frame(2);
        invalid.devices[0].requested=false;
        assert_eq!(invalid.encode(scope()),Err(FrameError::InvalidMetric));
        let at=Instant::now();
        let mut receiver=StatusReceiver::new(scope()).unwrap();
        receiver.receive(&bytes(1),at).unwrap();
        let forged=serde_json::to_vec(&invalid).unwrap();
        assert_eq!(receiver.receive(&forged,at),Err(FrameError::InvalidMetric));
        assert!(receiver.view(at).is_none());
    }
    #[test]fn invalidation_preserves_replay_watermark(){let t=Instant::now();let mut r=StatusReceiver::new(scope()).unwrap();r.receive(&bytes(1),t).unwrap();r.invalidate();assert!(r.view(t).is_none());assert_eq!(r.receive(&bytes(1),t),Err(FrameError::InvalidSequence));r.receive(&bytes(2),t).unwrap();assert!(r.view(t).is_some());}
}