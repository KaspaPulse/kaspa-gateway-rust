//! Hardware-to-control registration and read-only CPU capacity checks.
//! This module never starts a worker, changes affinity, opens CUDA, performs RPC, or mines.
use crate::independent_miner_control::{Capability, ControlError, EngineId, IndependentControl, Limits};
use std::collections::BTreeSet;

/// Protocol and UI limit, not a measured thermal or CPU utilization limit.
pub const MAX_CPU_THREADS:u16=256;

/// Never silently increase an owner budget or manufacture a capacity on error.
pub fn cpu_thread_ceiling(observed:u16,available:Option<usize>)->Option<u16>{
    let n=available?;
    if n==0||observed==0{return None;}
    Some(usize::from(observed.min(MAX_CPU_THREADS)).min(n) as u16)
}

/// Conservative scheduling estimate. Windows additionally intersects the
/// estimate with the read-only process affinity mask; an ambiguous/failed
/// affinity query does not authorize mining. This is not a job quota, thermal
/// budget, or measured CPU percentage. No affinity or priority is modified.
pub fn current_process_cpu_capacity()->Option<usize>{
    let estimate=std::thread::available_parallelism().ok()?.get();
    #[cfg(windows)]
    {
        #[link(name="kernel32")]
        unsafe extern "system" {
            fn GetCurrentProcess()->*mut std::ffi::c_void;
            fn GetProcessAffinityMask(process:*mut std::ffi::c_void, process_mask:*mut usize, system_mask:*mut usize)->i32;
        }
        let mut process_mask=0usize;
        let mut system_mask=0usize;
        // SAFETY: pseudo-handle refers to this process; both output pointers
        // refer to initialized local pointer-width values. No handle is opened.
        let ok=unsafe{GetProcessAffinityMask(GetCurrentProcess(),&mut process_mask,&mut system_mask)};
        if ok==0||process_mask==0||system_mask==0||process_mask&!system_mask!=0{return None;}
        Some(estimate.min(process_mask.count_ones() as usize))
    }
    #[cfg(not(windows))]
    {Some(estimate)}
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObservedGpu {
    /// Stable NVIDIA UUID from the trusted read-only inventory provider.
    pub uuid: String,
    pub name: String,
    pub compute_major: u8,
    pub compute_minor: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObservedHardware {
    pub cpu_logical_threads: u16,
    pub gpus: Vec<ObservedGpu>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InventoryError {
    InvalidCpu,
    InvalidGpuId,
    DuplicateGpu,
    TooManyGpus,
    Control(ControlError),
}

impl From<ControlError> for InventoryError {
    fn from(value: ControlError) -> Self { Self::Control(value) }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QualifiedInventory {
    pub registered: Vec<EngineId>,
    pub rejected_gpu_ids: Vec<String>,
}

/// Canonical physical NVIDIA UUID, not an enumeration index or display name.
/// MIG/other identifier forms are intentionally not qualified by this backend.
pub fn canonical_nvidia_uuid(value: &str) -> Option<String> {
    let suffix = value.strip_prefix("GPU-")?;
    if suffix.len()!=36 || !suffix.bytes().enumerate().all(|(i,b)|
        if matches!(i,8|13|18|23) { b==b'-' } else { b.is_ascii_hexdigit() }) {
        return None;
    }
    Some(format!("GPU-{}",suffix.to_ascii_lowercase()))
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct NvidiaProbeRow {
    pub uuid: String,
    pub name: String,
    pub compute_major: u8,
    pub compute_minor: u8,
    pub temperature_c: Option<f64>,
    pub utilization_percent: Option<f64>,
    pub memory_used_mib: Option<u64>,
    pub memory_total_mib: Option<u64>,
    pub power_w: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NvidiaProbeError { InvalidOutput, InvalidRow, DuplicateIndex, DuplicateUuid, TooManyDevices }

/// Parse the exact nine-column nvidia-smi read-only query. Never drop a
/// malformed row or truncate the device list: doing so could falsely qualify
/// a multi-device machine for the current single-device CUDA backend.
pub fn parse_complete_nvidia_inventory(bytes: &[u8]) -> Result<Vec<NvidiaProbeRow>, NvidiaProbeError> {
    if bytes.len()>16_384 { return Err(NvidiaProbeError::InvalidOutput); }
    let text=std::str::from_utf8(bytes).map_err(|_| NvidiaProbeError::InvalidOutput)?;
    let mut indexes=BTreeSet::new();
    let mut ids=BTreeSet::new();
    let mut rows=Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() { continue; }
        if rows.len()>=16 { return Err(NvidiaProbeError::TooManyDevices); }
        let p:Vec<_>=line.split(',').map(str::trim).collect();
        if p.len()!=9 || p.iter().any(|s|s.chars().any(char::is_control)) {
            return Err(NvidiaProbeError::InvalidRow);
        }
        let index=p[0].parse::<u32>().map_err(|_| NvidiaProbeError::InvalidRow)?;
        let uuid=canonical_nvidia_uuid(p[1]).ok_or(NvidiaProbeError::InvalidRow)?;
        let name=p[2];
        if name.is_empty()||name.len()>128 { return Err(NvidiaProbeError::InvalidRow); }
        let (major,minor)=p[3].split_once('.').ok_or(NvidiaProbeError::InvalidRow)?;
        let compute_major=major.parse::<u8>().map_err(|_| NvidiaProbeError::InvalidRow)?;
        let compute_minor=minor.parse::<u8>().map_err(|_| NvidiaProbeError::InvalidRow)?;
        if !indexes.insert(index) { return Err(NvidiaProbeError::DuplicateIndex); }
        if !ids.insert(uuid.clone()) { return Err(NvidiaProbeError::DuplicateUuid); }
        let number=|raw:&str| raw.parse::<f64>().ok().filter(|v|v.is_finite()&&*v>=0.0);
        let integer=|raw:&str| raw.parse::<u64>().ok();
        let memory_total_mib=integer(p[7]);
        let memory_used_mib=integer(p[6]).filter(|used|memory_total_mib.is_none_or(|total|*used<=total));
        rows.push(NvidiaProbeRow {
            uuid,name:name.replace([';', '=']," "),compute_major,compute_minor,
            temperature_c:number(p[4]),utilization_percent:number(p[5]).filter(|v|*v<=100.0),
            memory_used_mib,memory_total_mib,power_w:number(p[8]),
        });
    }
    Ok(rows)
}

/// Current pinned CUDA kernel is SM75 and the current native backend requires
/// exactly one NVIDIA GPU. This is a qualification fact, not a start request.
fn gpu_supported(gpu: &ObservedGpu, gpu_count: usize) -> bool {
    gpu_count == 1 && gpu.compute_major == 7 && gpu.compute_minor == 5
}

pub fn register_observed_hardware(
    control: &mut IndependentControl,
    hardware: &ObservedHardware,
) -> Result<QualifiedInventory, InventoryError> {
    if hardware.cpu_logical_threads == 0 { return Err(InventoryError::InvalidCpu); }
    if hardware.gpus.len() > 16 { return Err(InventoryError::TooManyGpus); }

    let mut ids = BTreeSet::new();
    for gpu in &hardware.gpus {
        let uuid=canonical_nvidia_uuid(&gpu.uuid).ok_or(InventoryError::InvalidGpuId)?;
        if !ids.insert(uuid) { return Err(InventoryError::DuplicateGpu); }
    }
    // Inventory registration is a fresh-owner operation. Reject any existing
    // registration before mutating the control; never leave a partial CPU/GPU set.
    if !control.device_observations_at(std::time::Instant::now(),std::time::Duration::ZERO,false).is_empty() {
        return Err(InventoryError::Control(ControlError::DuplicateEngine));
    }

    let mut registered = Vec::new();
    let mut rejected_gpu_ids = Vec::new();

    control.register(
        EngineId::Cpu,
        Capability::Cpu { max_threads: hardware.cpu_logical_threads.min(MAX_CPU_THREADS) },
        Limits::Cpu { threads: 1 },
    )?;
    registered.push(EngineId::Cpu);

    for gpu in &hardware.gpus {
        let uuid=canonical_nvidia_uuid(&gpu.uuid).ok_or(InventoryError::InvalidGpuId)?;
        if !gpu_supported(gpu, hardware.gpus.len()) {
            rejected_gpu_ids.push(uuid);
            continue;
        }
        let id = EngineId::Gpu(uuid);
        control.register(
            id.clone(),
            Capability::Gpu { qualified: true, duty_control_verified: false },
            Limits::Gpu { duty_percent: 100 },
        )?;
        registered.push(id);
    }

    Ok(QualifiedInventory { registered, rejected_gpu_ids })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::independent_miner_control::{SafetyGate, State};
    use std::time::{Duration, Instant};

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
    fn v68_cpu_capacity_is_bounded_and_never_assumed() {
        assert_eq!(cpu_thread_ceiling(16,Some(12)),Some(12));
        assert_eq!(cpu_thread_ceiling(8,Some(16)),Some(8));
        assert_eq!(cpu_thread_ceiling(512,Some(1024)),Some(MAX_CPU_THREADS));
        assert_eq!(cpu_thread_ceiling(16,None),None);
        assert_eq!(cpu_thread_ceiling(16,Some(0)),None);
        assert_eq!(cpu_thread_ceiling(0,Some(16)),None);
        // Host-specific query may be unavailable (e.g. multi-group affinity).
        if let Some(capacity)=current_process_cpu_capacity(){
            assert!(capacity>0);
            assert!(capacity<=std::thread::available_parallelism().unwrap().get());
        }
    }

    #[test]
    fn v68_cpu_registration_respects_the_protocol_thread_ceiling() {
        let mut hardware=asus();
        hardware.cpu_logical_threads=512;
        let mut control=IndependentControl::default();
        register_observed_hardware(&mut control,&hardware).unwrap();
        let view=control.device_observations_at(Instant::now(),Duration::ZERO,false);
        assert_eq!(view.iter().find(|d|d.id==EngineId::Cpu).unwrap().capability,Capability::Cpu{max_threads:256});
    }

    #[test]
    fn actual_asus_facts_register_cpu_and_sm75_gpu_without_starting() {
        let mut control = IndependentControl::default();
        let result = register_observed_hardware(&mut control, &asus()).unwrap();
        assert_eq!(result.registered, vec![
            EngineId::Cpu,
            EngineId::Gpu("GPU-470e9dbb-3b60-dba7-b2ba-153671dc6f09".into()),
        ]);
        assert!(result.rejected_gpu_ids.is_empty());
        let view = control.device_observations_at(Instant::now(), Duration::from_secs(1), false);
        assert_eq!(view.len(), 2);
        assert!(view.iter().all(|d| d.state == State::Stopped && !d.requested));
        assert!(control.reconcile().unwrap().is_empty());
    }

    #[test]
    fn registration_does_not_bypass_closed_safety_gate() {
        let mut control = IndependentControl::default();
        register_observed_hardware(&mut control, &asus()).unwrap();
        assert_eq!(control.request(&EngineId::Cpu, true), Err(ControlError::GateClosed));
        assert_eq!(
            control.request(&EngineId::Gpu("GPU-470e9dbb-3b60-dba7-b2ba-153671dc6f09".into()), true),
            Err(ControlError::GateClosed)
        );
        assert!(control.reconcile().unwrap().is_empty());
    }

    #[test]
    fn explicit_open_gate_can_select_both_but_only_emits_pure_commands() {
        let mut control = IndependentControl::default();
        register_observed_hardware(&mut control, &asus()).unwrap();
        control.update_gate(SafetyGate {
            network_allowed: true, identity_verified: true, synchronized: true,
            observation_fresh: true, bridge_ready: true, operator_session: true,
        });
        control.request_selection(&[
            EngineId::Cpu,
            EngineId::Gpu("GPU-470e9dbb-3b60-dba7-b2ba-153671dc6f09".into()),
        ]).unwrap();
        let commands = control.reconcile().unwrap();
        assert_eq!(commands.len(), 2);
        // No worker adapter exists here: emitted commands are inert control-plane values.
        assert!(commands.iter().any(|c| matches!(c, crate::independent_miner_control::Command::Start { engine: EngineId::Cpu, .. })));
        assert!(commands.iter().any(|c| matches!(c, crate::independent_miner_control::Command::Start { engine: EngineId::Gpu(id), .. } if id == "GPU-470e9dbb-3b60-dba7-b2ba-153671dc6f09")));
    }

    #[test]
    fn non_sm75_gpu_is_rejected_from_registered_control_set() {
        let mut h = asus(); h.gpus[0].compute_minor = 6;
        let mut control = IndependentControl::default();
        let result = register_observed_hardware(&mut control, &h).unwrap();
        assert_eq!(result.registered, vec![EngineId::Cpu]);
        assert_eq!(result.rejected_gpu_ids, vec!["GPU-470e9dbb-3b60-dba7-b2ba-153671dc6f09"]);
    }

    #[test]
    fn current_single_gpu_backend_does_not_falsely_qualify_multi_gpu_inventory() {
        let mut h = asus();
        h.gpus.push(ObservedGpu {
            uuid: "GPU-11111111-2222-3333-4444-555555555555".into(),
            name: "fixture".into(), compute_major: 7, compute_minor: 5,
        });
        let mut control = IndependentControl::default();
        let result = register_observed_hardware(&mut control, &h).unwrap();
        assert_eq!(result.registered, vec![EngineId::Cpu]);
        assert_eq!(result.rejected_gpu_ids.len(), 2);
    }

    fn probe_row(index:u32,uuid:&str)->String {
        format!("{index}, {uuid}, RTX fixture, 7.5, 45, 12, 100, 8192, N/A")
    }

    #[test]
    fn v68_full_probe_never_truncates_or_silently_drops_devices() {
        let h=asus(); let uuid=&h.gpus[0].uuid;
        let first=probe_row(0,uuid);
        let second=probe_row(1,"GPU-11111111-2222-3333-4444-555555555555");
        assert_eq!(parse_complete_nvidia_inventory(first.as_bytes()).unwrap().len(),1);
        assert_eq!(parse_complete_nvidia_inventory(format!("{first}\n{second}").as_bytes()).unwrap().len(),2);
        assert_eq!(parse_complete_nvidia_inventory(format!("{first}\ninvalid row").as_bytes()),Err(NvidiaProbeError::InvalidRow));
        assert_eq!(parse_complete_nvidia_inventory(format!("{first}\n{}",probe_row(0,"GPU-11111111-2222-3333-4444-555555555555")).as_bytes()),Err(NvidiaProbeError::DuplicateIndex));
        assert_eq!(parse_complete_nvidia_inventory(format!("{first}\n{}",probe_row(1,uuid)).as_bytes()),Err(NvidiaProbeError::DuplicateUuid));
        let many=(0..17).map(|i|probe_row(i,&format!("GPU-{:08x}-2222-3333-4444-555555555555",i))).collect::<Vec<_>>().join("\n");
        assert_eq!(parse_complete_nvidia_inventory(many.as_bytes()),Err(NvidiaProbeError::TooManyDevices));
        assert_eq!(parse_complete_nvidia_inventory(&[0xff]),Err(NvidiaProbeError::InvalidOutput));
        assert_eq!(parse_complete_nvidia_inventory(first.as_bytes()).unwrap()[0].power_w,None);
    }

    #[test]
    fn v68_reject_non_uuid_and_case_aliases_before_registration() {
        let mut h=asus();
        h.gpus[0].uuid="GPU-not-a-uuid".into();
        let mut c=IndependentControl::default();
        assert_eq!(register_observed_hardware(&mut c,&h),Err(InventoryError::InvalidGpuId));
        assert!(c.snapshot(&EngineId::Cpu).is_none());
        let mut h=asus();
        let mut duplicate=h.gpus[0].clone();
        duplicate.uuid=format!("GPU-{}",duplicate.uuid[4..].to_ascii_uppercase());
        h.gpus.push(duplicate);
        assert_eq!(register_observed_hardware(&mut c,&h),Err(InventoryError::DuplicateGpu));
        assert!(c.snapshot(&EngineId::Cpu).is_none());
    }

    #[test]
    fn v68_inventory_collision_never_leaves_partial_cpu_registration() {
        let h=asus();
        let id=EngineId::Gpu(h.gpus[0].uuid.clone());
        let mut c=IndependentControl::default();
        c.register(id.clone(),Capability::Gpu{qualified:true,duty_control_verified:false},Limits::Gpu{duty_percent:100}).unwrap();
        assert_eq!(register_observed_hardware(&mut c,&h),Err(InventoryError::Control(ControlError::DuplicateEngine)));
        assert!(c.snapshot(&EngineId::Cpu).is_none());
        assert!(c.snapshot(&id).is_some());
    }

    #[test]
    fn invalid_or_duplicate_identity_fails_closed() {
        let mut h = asus(); h.gpus[0].uuid = "bad;uuid".into();
        assert_eq!(register_observed_hardware(&mut IndependentControl::default(), &h), Err(InventoryError::InvalidGpuId));
        let mut h = asus(); h.gpus.push(h.gpus[0].clone());
        assert_eq!(register_observed_hardware(&mut IndependentControl::default(), &h), Err(InventoryError::DuplicateGpu));
    }
}