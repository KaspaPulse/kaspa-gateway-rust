#[path="local_miner_raw_logs.rs"]
mod local_miner_raw_logs;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};
use sysinfo::{Pid, ProcessesToUpdate, System};

static KGW_CONTROLLER: OnceLock<Arc<kaspa_gateway_rk_node::KgwServiceController>> = OnceLock::new();
static KGW_RAW_PROCESS_LOG_SEQUENCE_V1: AtomicU64 = AtomicU64::new(1);
const KGW_RAW_PROCESS_LOG_BUFFER_LIMIT_V1: usize = 4096;
pub(crate) const KGW_NODE_CHILD_STARTUP_CONTRACT_TIMEOUT_MS_V1: u64 = 90_000;
pub(crate) const KGW_NODE_PARENT_STARTUP_ATTESTATION_TIMEOUT_MS_V1: u64 = 100_000;
pub(crate) const KGW_BRIDGE_PARENT_STARTUP_ATTESTATION_TIMEOUT_MS_V1: u64 =
    kaspa_gateway_rk_bridge::KGW_BRIDGE_CHILD_STARTUP_CONTRACT_TIMEOUT_MS + 9_000;
pub(crate) const KGW_CHILD_OFFICIAL_SHUTDOWN_BUDGET_MS_V1: u64 = 45_000;
pub(crate) const KGW_PARENT_GRACEFUL_STOP_TIMEOUT_MS_V1: u64 = 55_000;
const KGW_RUNTIME_OWNER_LEASE_VERSION_V1: u8 = 1;
const KGW_RUNTIME_OWNER_RECONCILIATION_TIMEOUT_MS_V1: u64 = 50_000;
const KGW_RUNTIME_OWNER_STARTING_GRACE_MS_V1: u64 = 10_000;
const _: () = assert!(
    KGW_NODE_PARENT_STARTUP_ATTESTATION_TIMEOUT_MS_V1
        > KGW_NODE_CHILD_STARTUP_CONTRACT_TIMEOUT_MS_V1
);
const _: () =
    assert!(KGW_PARENT_GRACEFUL_STOP_TIMEOUT_MS_V1 > KGW_CHILD_OFFICIAL_SHUTDOWN_BUDGET_MS_V1);

pub(crate) fn kgw_worker_owns_official_node_core_v1(role: &str, node_mode: &str) -> bool {
    role == "node"
        || (role == "bridge"
            && matches!(
                node_mode.trim().to_ascii_lowercase().as_str(),
                "inprocess" | "inproc" | "official-inprocess-node" | "inprocess-node"
            ))
}

pub(crate) fn kgw_child_official_shutdown_budget_ms_v1(role: &str, node_mode: &str) -> Option<u64> {
    if kgw_worker_owns_official_node_core_v1(role, node_mode) {
        None
    } else {
        Some(KGW_CHILD_OFFICIAL_SHUTDOWN_BUDGET_MS_V1)
    }
}

pub(crate) fn kgw_parent_graceful_stop_timeout_ms_v1(role: &str, node_mode: &str) -> Option<u64> {
    if kgw_worker_owns_official_node_core_v1(role, node_mode) {
        None
    } else {
        Some(KGW_PARENT_GRACEFUL_STOP_TIMEOUT_MS_V1)
    }
}

fn controller() -> &'static Arc<kaspa_gateway_rk_node::KgwServiceController> {
    KGW_CONTROLLER.get_or_init(kaspa_gateway_rk_node::KgwServiceController::spawn)
}

type KgwObservationV1 = kaspa_gateway_rk_bridge::observation::RuntimeObservation;

/// One read-only cache belongs to one captured child stderr pipe. It is
/// allocated per child (not indexed by a reusable PID or network). A retired
/// pipe has no reference to its replacement's cache.
#[derive(Debug)]
struct KgwOwnedObservationV1 {
    role: String,
    network: String,
    pid: u32,
    inner: Mutex<KgwObservationSlotV1>,
}
#[derive(Debug, Default)]
struct KgwObservationSlotV1 {
    closed: bool,
    latest: Option<(std::time::Instant, KgwObservationV1)>,
}
impl KgwOwnedObservationV1 {
    fn new(role: &str, network: &str, pid: u32) -> Self {
        Self { role: role.into(), network: network.into(), pid,
            inner: Mutex::new(KgwObservationSlotV1::default()) }
    }

    /// Returns true only for a reserved internal stderr frame. Invalid
    /// reserved frames are consumed and invalidate current telemetry. Ordinary
    /// native output is neither modified nor removed.
    fn capture(&self, stream: &str, line: &str, now: std::time::Instant) -> bool {
        use kaspa_gateway_rk_bridge::observation::OBSERVATION_PREFIX;
        if stream != "stderr" { return false; }
        let Some(json) = line.strip_prefix(OBSERVATION_PREFIX) else { return false; };
        if let Ok(mut slot) = self.inner.lock() {
            if slot.closed { return true; }
            let next = if line.len() <= 16_384 {
                serde_json::from_str::<KgwObservationV1>(json).ok()
                    .filter(|v| self.valid(v))
            } else { None };
            if slot.latest.as_ref().is_some_and(|(at, _)| now < *at) {
                slot.latest = None;
            } else {
                slot.latest = next.map(|v| (now, v));
            }
        }
        true
    }

    fn valid(&self, v: &KgwObservationV1) -> bool {
        v.version == 1 && v.role == self.role && v.network == self.network
            && self.pid != 0 && v.worker_pid == self.pid
            && (v.rpc_ready || v.synced.is_none())
            && v.miner_backend.as_deref().is_none_or(|name| matches!(name, "cpu" | "cuda"))
            && (!v.cpu_enabled || self.role == "bridge")
            && (v.cpu_enabled || (v.miner_backend.is_none()
                && v.cpu_hashes_tried.is_none() && v.cpu_blocks_submitted.is_none()
                && v.cpu_blocks_confirmed_blue.is_none() && v.cpu_hashrate_hs.is_none()))
            && !matches!((v.cpu_blocks_confirmed_blue, v.cpu_blocks_submitted),
                (Some(blue), Some(submitted)) if blue > submitted)
            && v.cpu_hashrate_hs.is_none_or(|rate| v.cpu_enabled && v.rpc_ready
                && v.synced == Some(true) && rate.is_finite() && rate >= 0.0)
    }

    fn close(&self) {
        if let Ok(mut slot) = self.inner.lock() {
            slot.closed = true;
            slot.latest = None;
        }
    }

    fn snapshot(&self, now: std::time::Instant) -> Option<KgwObservationV1> {
        let slot = self.inner.lock().ok()?;
        if slot.closed { return None; }
        let (at, value) = slot.latest.as_ref()?;
        (now.checked_duration_since(*at)? < std::time::Duration::from_secs(10))
            .then(|| value.clone())
    }
}

fn kgw_semantic_readiness_from_observation_v1(
    running: bool,
    observation: Option<&kaspa_gateway_rk_bridge::observation::RuntimeObservation>,
) -> &'static str {
    if !running {
        return "FAILED";
    }

    let Some(value) = observation else {
        return "AWAITING_OBSERVATION";
    };

    if !value.rpc_ready {
        return "RPC_UNAVAILABLE";
    }

    match value.synced {
        Some(true) => "READY",
        Some(false) => "SYNCING",
        None => "SYNC_UNKNOWN",
    }
}

fn kgw_observation_fields_v1(running: bool, value: Option<&KgwObservationV1>) -> String {
    if !running {
        return "observation_state=stopped;rpc_ready=unknown;synced=unknown".into();
    }
    let Some(value) = value else {
        return "observation_state=unavailable;rpc_ready=unknown;synced=unknown".into();
    };
    let number = |n: Option<u64>| n.map(|v| v.to_string()).unwrap_or_else(|| "unknown".into());
    format!(
        "observation_state=fresh;rpc_ready={};synced={};virtual_daa_score={};miner_backend={};cpu_enabled={};cpu_hashes_tried={};cpu_blocks_submitted={};cpu_blocks_confirmed_blue={};cpu_hashrate_hs={};observation_error={}",
        value.rpc_ready,
        value
            .synced
            .map(|v| v.to_string())
            .unwrap_or_else(|| "unknown".into()),
        number(value.virtual_daa_score),
        value.miner_backend.as_deref().unwrap_or("none"),
        value.cpu_enabled,
        number(value.cpu_hashes_tried),
        number(value.cpu_blocks_submitted),
        number(value.cpu_blocks_confirmed_blue),
        value
            .cpu_hashrate_hs
            .map(|v| format!("{v:.2}"))
            .unwrap_or_else(|| "unknown".into()),
        value
            .error
            .as_deref()
            .map(kgw_worker_stop_field_v1)
            .unwrap_or_else(|| "none".into())
    )
}

#[derive(Debug)]
struct KgwParallelSelfWorker {
    role: String,
    network: String,
    appdir: String,

    node_mode: String,
    node_kind: String,
    bridge_kind: String,
    child: Child,
    spawned_pid: u32,
    worker_start_time: u64,
    worker_executable: String,
    parent_pid: u32,
    parent_start_time: u64,
    parent_executable: String,
    rpc_endpoint: String,
    p2p_listen: Option<String>,
    stratum_listen: String,
    stop_request_path: std::path::PathBuf,
    stop_outcome_path: std::path::PathBuf,
    reader_handles: Vec<std::thread::JoinHandle<()>>,
    observation: Arc<KgwOwnedObservationV1>,
    independent_owner: Option<kaspa_gateway_rk_bridge::independent_miner_owner::ReadOnlyOwnerBinding>,
    independent_owner_error: Option<String>,
    #[cfg(windows)]
    independent_pipe: Option<Arc<kaspa_gateway_rk_bridge::independent_miner_winpipe::ParentPipe>>,
    // Keeps the registry-owned buffer alive with the runtime owner; insertion
    // remains exclusive to `kgw_worker_spawn_reader`.
    _raw_logs: KgwRawProcessLogBufferV1,
    started_ms: u128,
    exit_logged: bool,
    readiness_evidence: String,
    #[cfg(windows)]
    operator_restore_settings: Option<kaspa_gateway_rk_node::NodeSettings>,
    terminal_error: Option<String>,
    lease_path: std::path::PathBuf,
    lease_worker_path: std::path::PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct KgwRuntimeOwnerLeaseV1 {
    version: u8,
    runtime_role: String,
    network: String,
    appdir: String,
    node_mode: String,
    parent_pid: u32,
    parent_start_time: u64,
    parent_executable: String,
    published_ms: u128,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct KgwRuntimeOwnerWorkerV1 {
    version: u8,
    runtime_role: String,
    network: String,
    parent_pid: u32,
    parent_start_time: u64,
    parent_executable: String,
    worker_pid: u32,
    worker_start_time: u64,
    worker_executable: String,
    published_ms: u128,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KgwProcessIdentityV1 {
    pub(crate) pid: u32,
    pub(crate) start_time: u64,
    pub(crate) executable: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KgwParentLifetimeEventV1 {
    StopRequested,
    ParentLost,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct KgwStartupControlMessageV1 {
    pub(crate) version: u8,
    pub(crate) outcome: String,
    pub(crate) runtime_role: String,
    pub(crate) network: String,
    pub(crate) evidence: Option<String>,
    pub(crate) error: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct KgwStopRequestMessageV1<'a> {
    version: u8,
    command: &'a str,
    runtime_role: &'a str,
    network: &'a str,
    worker_pid: u32,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct KgwStopOutcomeMessageV1 {
    pub(crate) version: u8,
    pub(crate) outcome: String,
    pub(crate) runtime_role: String,
    pub(crate) network: String,
    pub(crate) worker_pid: u32,
    pub(crate) all_owned_components_terminal: bool,
    pub(crate) evidence: Option<String>,
    pub(crate) error: Option<String>,
}

#[derive(Debug)]
pub(crate) enum KgwValidatedStopOutcomeV1 {
    Stopped(String),
    Failed {
        error: String,
        all_owned_components_terminal: bool,
    },
}

#[derive(Debug)]
struct KgwWorkerStopResultV1 {
    line: String,
    graceful: bool,
    forced: bool,
    stop_failed: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KgwRuntimeRawLogEntryV1 {
    pub sequence: u64,
    pub network: String,
    pub source: String,
    pub runtime_role: String,
    pub bridge_instance_id: Option<String>,
    pub stream: String,
    pub received_ms: u64,
    pub raw_text: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KgwRuntimeDiagnosticRecordV1 {
    pub diagnostic_event: String,
    pub network: String,
    pub source: String,
    pub runtime_role: String,
    pub bridge_instance_id: Option<String>,
    pub received_ms: u64,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KgwRuntimeLogsReportV1 {
    pub version: String,
    pub network: Option<String>,
    pub runtime_role: Option<String>,
    pub bridge_instance_id: Option<String>,
    pub source: String,
    pub buffer_limit: usize,
    pub entries: Vec<KgwRuntimeRawLogEntryV1>,
    pub diagnostics: Vec<KgwRuntimeDiagnosticRecordV1>,
}

static KGW_PARALLEL_SELF_WORKERS: OnceLock<Mutex<HashMap<String, KgwParallelSelfWorker>>> =
    OnceLock::new();
// A stop can wait for the official node to flush RocksDB. Expose a truthful
// transition to status readers without forcing or shortening that shutdown.
static KGW_WORKER_STOPPING_V1: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();

struct KgwWorkerStoppingGuardV1 {
    keys: Vec<String>,
}

impl Drop for KgwWorkerStoppingGuardV1 {
    fn drop(&mut self) {
        if let Ok(mut stopping) = kgw_worker_stopping_registry_v1().lock() {
            for key in &self.keys {
                stopping.remove(key);
            }
        }
    }
}

fn kgw_worker_stopping_registry_v1() -> &'static Mutex<HashMap<String, String>> {
    KGW_WORKER_STOPPING_V1.get_or_init(|| Mutex::new(HashMap::new()))
}

fn kgw_mark_workers_stopping_v1(
    workers: &HashMap<String, KgwParallelSelfWorker>,
    keys: &[String],
) -> Result<KgwWorkerStoppingGuardV1, String> {
    let mut stopping = kgw_worker_stopping_registry_v1()
        .lock()
        .map_err(|_| "self-worker stopping registry lock failed".to_string())?;
    for key in keys {
        let worker = workers
            .get(key)
            .ok_or_else(|| format!("worker disappeared before Stop transition;key={key}"))?;
        stopping.insert(
            key.clone(),
            format!(
                "parallel-owned-self-worker status;role={};network={};pid={};running=unknown;runtime_state=stopping;stop_confirmed=false;registry_busy=true;same_exe=true;message=Owned official shutdown in progress",
                worker.role, worker.network, worker.spawned_pid
            ),
        );
    }
    Ok(KgwWorkerStoppingGuardV1 {
        keys: keys.to_vec(),
    })
}

fn kgw_worker_stopping_status_v1(
    network: Option<&str>,
    runtime_role: Option<&str>,
) -> Option<String> {
    let key = kgw_worker_key(
        runtime_role?.trim().to_ascii_lowercase().as_str(),
        network?.trim().to_ascii_lowercase().as_str(),
    );
    kgw_worker_stopping_registry_v1()
        .try_lock()
        .ok()?
        .get(&key)
        .cloned()
}
type KgwRawProcessLogBufferV1 = Arc<Mutex<VecDeque<KgwRuntimeRawLogEntryV1>>>;
static KGW_RAW_PROCESS_LOG_BUFFERS_V1: OnceLock<Mutex<HashMap<String, KgwRawProcessLogBufferV1>>> =
    OnceLock::new();
static KGW_RUNTIME_DIAGNOSTICS_V1: OnceLock<Mutex<HashMap<String, KgwRuntimeDiagnosticRecordV1>>> =
    OnceLock::new();

fn kgw_parallel_self_workers() -> &'static Mutex<HashMap<String, KgwParallelSelfWorker>> {
    KGW_PARALLEL_SELF_WORKERS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn kgw_raw_process_log_buffers_v1() -> &'static Mutex<HashMap<String, KgwRawProcessLogBufferV1>> {
    KGW_RAW_PROCESS_LOG_BUFFERS_V1.get_or_init(|| Mutex::new(HashMap::new()))
}

fn kgw_runtime_diagnostics_v1() -> &'static Mutex<HashMap<String, KgwRuntimeDiagnosticRecordV1>> {
    KGW_RUNTIME_DIAGNOSTICS_V1.get_or_init(|| Mutex::new(HashMap::new()))
}

fn kgw_runtime_terminal_diagnostic_v1(
    role: &str,
    network: &str,
    message: impl Into<String>,
) -> KgwRuntimeDiagnosticRecordV1 {
    KgwRuntimeDiagnosticRecordV1 {
        diagnostic_event: "kgw_runtime_terminal_failure_v1".to_string(),
        network: network.to_string(),
        source: "self-worker-supervision".to_string(),
        runtime_role: role.to_string(),
        bridge_instance_id: None,
        received_ms: kgw_worker_now_ms_u64(),
        message: message.into(),
    }
}

fn kgw_runtime_record_terminal_diagnostic_v1(
    role: &str,
    network: &str,
    message: impl Into<String>,
) {
    if let Ok(mut diagnostics) = kgw_runtime_diagnostics_v1().lock() {
        diagnostics.insert(
            kgw_worker_key(role, network),
            kgw_runtime_terminal_diagnostic_v1(role, network, message),
        );
    }
}

fn kgw_runtime_clear_terminal_diagnostic_v1(role: &str, network: &str) {
    if let Ok(mut diagnostics) = kgw_runtime_diagnostics_v1().lock() {
        diagnostics.remove(&kgw_worker_key(role, network));
    }
}

#[cfg(test)]
fn kgw_worker_uses_test_command() -> bool {
    std::env::var_os("KGW_TEST_SELF_WORKER_COMMAND").is_some()
        || std::env::var_os("KGW_TEST_SELF_WORKER_FAIL_COMMAND").is_some()
        || std::env::var_os("KGW_TEST_SELF_WORKER_DELAYED_FAIL_COMMAND").is_some()
        || std::env::var_os("KGW_TEST_SELF_WORKER_MISSING_COMMAND").is_some()
}

#[cfg(not(test))]
fn kgw_worker_uses_test_command() -> bool {
    false
}

fn kgw_worker_now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or_default()
}

fn kgw_worker_now_ms_u64() -> u64 {
    u64::try_from(kgw_worker_now_ms()).unwrap_or(u64::MAX)
}

fn kgw_runtime_owner_lease_directory_v1() -> std::path::PathBuf {
    if let Ok(root) = kaspa_gateway_config::default_user_data_dir() {
        root.join("runtime-ownership")
    } else {
        kgw_safe_runtime_appdir_root().join(".runtime-ownership")
    }
}

fn kgw_runtime_owner_lease_path_v1(role: &str, network: &str) -> std::path::PathBuf {
    kgw_runtime_owner_lease_directory_v1().join(format!("{role}-{network}.json"))
}

fn kgw_runtime_owner_worker_path_v1(
    lease_path: &std::path::Path,
    parent: &KgwProcessIdentityV1,
) -> std::path::PathBuf {
    let stem = lease_path
        .file_stem()
        .and_then(std::ffi::OsStr::to_str)
        .unwrap_or("runtime-owner");
    lease_path.with_file_name(format!(
        "{stem}.{}-{}.worker.json",
        parent.pid, parent.start_time
    ))
}

pub(crate) fn kgw_process_identity_for_worker_v1(pid: u32) -> Result<KgwProcessIdentityV1, String> {
    let pid = Pid::from_u32(pid);
    let mut system = System::new();
    system.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
    let process = system
        .process(pid)
        .ok_or_else(|| format!("process identity unavailable;pid={}", pid.as_u32()))?;
    let executable = process
        .exe()
        .filter(|path| !path.as_os_str().is_empty())
        .ok_or_else(|| format!("process executable unavailable;pid={}", pid.as_u32()))?;
    let canonical = executable.canonicalize().map_err(|error| {
        format!(
            "canonicalize process executable failed;pid={};path={};error={error}",
            pid.as_u32(),
            executable.display()
        )
    })?;

    Ok(KgwProcessIdentityV1 {
        pid: pid.as_u32(),
        start_time: process.start_time(),
        executable: canonical.to_string_lossy().to_string(),
    })
}

fn kgw_runtime_owner_read_lease_v1(
    path: &std::path::Path,
) -> Result<KgwRuntimeOwnerLeaseV1, String> {
    let payload = std::fs::read(path).map_err(|error| {
        format!(
            "read runtime owner lease failed {}: {error}",
            path.display()
        )
    })?;
    serde_json::from_slice(&payload).map_err(|error| {
        format!(
            "parse runtime owner lease failed {}: {error}",
            path.display()
        )
    })
}

fn kgw_runtime_owner_read_worker_v1(
    path: &std::path::Path,
) -> Result<KgwRuntimeOwnerWorkerV1, String> {
    let payload = std::fs::read(path).map_err(|error| {
        format!(
            "read runtime owner worker identity failed {}: {error}",
            path.display()
        )
    })?;
    serde_json::from_slice(&payload).map_err(|error| {
        format!(
            "parse runtime owner worker identity failed {}: {error}",
            path.display()
        )
    })
}

fn kgw_runtime_owner_remove_lease_v1(path: &std::path::Path) {
    let _ = std::fs::remove_file(path);
}

fn kgw_runtime_owner_remove_files_v1(lease_path: &std::path::Path, worker_path: &std::path::Path) {
    let _ = std::fs::remove_file(worker_path);
    kgw_runtime_owner_remove_lease_v1(lease_path);
}

#[cfg(test)]
#[allow(dead_code)] // Exercised by the path-included integration-test target.
fn kgw_runtime_owner_lease_matches_identity_v1(
    lease: &KgwRuntimeOwnerLeaseV1,
    worker: &KgwRuntimeOwnerWorkerV1,
    role: &str,
    network: &str,
    appdir: &str,
    current_executable: &str,
    worker_identity: &KgwProcessIdentityV1,
) -> bool {
    lease.version == KGW_RUNTIME_OWNER_LEASE_VERSION_V1
        && lease.runtime_role == role
        && lease.network == network
        && lease.appdir == appdir
        && worker.version == KGW_RUNTIME_OWNER_LEASE_VERSION_V1
        && worker.runtime_role == role
        && worker.network == network
        && worker.parent_pid == lease.parent_pid
        && worker.parent_start_time == lease.parent_start_time
        && worker.parent_executable == lease.parent_executable
        && worker.worker_pid == worker_identity.pid
        && worker.worker_start_time == worker_identity.start_time
        && worker.worker_executable == worker_identity.executable
        && worker.worker_executable == current_executable
}

#[cfg(test)]
#[allow(dead_code)] // Exercised by the path-included integration-test target.
pub(crate) fn kgw_runtime_owner_lease_identity_matches_for_test_v1(
    lease: &KgwRuntimeOwnerLeaseV1,
    worker: &KgwRuntimeOwnerWorkerV1,
    role: &str,
    network: &str,
    appdir: &str,
    current_executable: &str,
    worker_identity: &KgwProcessIdentityV1,
) -> bool {
    kgw_runtime_owner_lease_matches_identity_v1(
        lease,
        worker,
        role,
        network,
        appdir,
        current_executable,
        worker_identity,
    )
}

#[cfg(test)]
#[allow(dead_code)] // Exercised by the path-included integration-test target.
pub(crate) fn kgw_runtime_owner_lease_fixture_v1(
    role: &str,
    network: &str,
    appdir: &str,
    node_mode: &str,
    parent_identity: &KgwProcessIdentityV1,
    worker_identity: &KgwProcessIdentityV1,
) -> (KgwRuntimeOwnerLeaseV1, KgwRuntimeOwnerWorkerV1) {
    let lease = KgwRuntimeOwnerLeaseV1 {
        version: KGW_RUNTIME_OWNER_LEASE_VERSION_V1,
        runtime_role: role.to_string(),
        network: network.to_string(),
        appdir: appdir.to_string(),
        node_mode: node_mode.to_string(),
        parent_pid: parent_identity.pid,
        parent_start_time: parent_identity.start_time,
        parent_executable: parent_identity.executable.clone(),
        published_ms: kgw_worker_now_ms(),
    };
    let worker = KgwRuntimeOwnerWorkerV1 {
        version: KGW_RUNTIME_OWNER_LEASE_VERSION_V1,
        runtime_role: role.to_string(),
        network: network.to_string(),
        parent_pid: parent_identity.pid,
        parent_start_time: parent_identity.start_time,
        parent_executable: parent_identity.executable.clone(),
        worker_pid: worker_identity.pid,
        worker_start_time: worker_identity.start_time,
        worker_executable: worker_identity.executable.clone(),
        published_ms: kgw_worker_now_ms(),
    };
    (lease, worker)
}

#[cfg(test)]
#[allow(dead_code)] // Exercised by the path-included integration-test target.
pub(crate) fn kgw_runtime_owner_reconcile_for_test_v1(
    role: &str,
    network: &str,
    appdir: &str,
) -> Result<Option<String>, String> {
    kgw_runtime_owner_reconcile_stale_lease_v1(role, network, appdir)
}

#[cfg(test)]
#[allow(dead_code)] // Exercised by the path-included integration-test target.
pub(crate) fn kgw_runtime_owner_reserve_for_test_v1(
    path: &std::path::Path,
    lease: &KgwRuntimeOwnerLeaseV1,
) -> Result<(), String> {
    kgw_runtime_owner_reserve_lease_v1(path, lease)
}

#[cfg(test)]
#[allow(dead_code)] // Exercised by the path-included integration-test target.
pub(crate) fn kgw_runtime_owner_publish_worker_for_test_v1(
    lease_path: &std::path::Path,
    parent: &KgwProcessIdentityV1,
    worker: &KgwProcessIdentityV1,
) -> Result<std::path::PathBuf, String> {
    kgw_runtime_owner_update_spawned_lease_v1(lease_path, parent, worker)
}

#[cfg(test)]
#[allow(dead_code)] // Exercised by the path-included integration-test target.
pub(crate) fn kgw_runtime_owner_worker_path_for_test_v1(
    lease_path: &std::path::Path,
    parent: &KgwProcessIdentityV1,
) -> std::path::PathBuf {
    kgw_runtime_owner_worker_path_v1(lease_path, parent)
}

fn kgw_runtime_owner_reconcile_stale_lease_v1(
    role: &str,
    network: &str,
    _appdir: &str,
) -> Result<Option<String>, String> {
    let path = kgw_runtime_owner_lease_path_v1(role, network);
    kgw_runtime_owner_prepare_directory_v1(&path)?;
    match std::fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            return Err(format!(
                "start_blocked=true;start_allowed=false;block_reason=runtime-owner-lease-untrusted;runtime_role={role};network={network};message=Ownership metadata is not a trusted regular file. No process was signaled."
            ));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(format!(
                "inspect runtime owner lease failed {}: {error}",
                path.display()
            ));
        }
    }
    let lease = kgw_runtime_owner_read_lease_v1(&path)?;
    let worker_path = kgw_runtime_owner_worker_path_v1(
        &path,
        &KgwProcessIdentityV1 {
            pid: lease.parent_pid,
            start_time: lease.parent_start_time,
            executable: lease.parent_executable.clone(),
        },
    );
    if lease.version != KGW_RUNTIME_OWNER_LEASE_VERSION_V1
        || lease.runtime_role != role
        || lease.network != network
    {
        return Err(format!(
            "start_blocked=true;start_allowed=false;block_reason=runtime-owner-lease-identity-mismatch;runtime_role={role};network={network};message=Stale ownership metadata does not match the requested exact owner. No process was signaled."
        ));
    }

    let parent_alive = kgw_process_identity_for_worker_v1(lease.parent_pid).is_ok_and(|identity| {
        identity.start_time == lease.parent_start_time
            && identity.executable == lease.parent_executable
    });
    if parent_alive {
        return Err(format!(
            "start_blocked=true;start_allowed=false;block_reason=runtime-owner-lease-active;runtime_role={role};network={network};parent_pid={};message=Another exact desktop owner is active.",
            lease.parent_pid
        ));
    }

    let deadline = std::time::Instant::now()
        + std::time::Duration::from_millis(KGW_RUNTIME_OWNER_RECONCILIATION_TIMEOUT_MS_V1);
    loop {
        let observed = match kgw_runtime_owner_read_lease_v1(&path) {
            Ok(observed) => observed,
            Err(_error) if !path.exists() => {
                return Ok(Some(format!(
                    "reconciliation=orphan-terminated;role={role};network={network}"
                )));
            }
            Err(error) => return Err(error),
        };
        if observed.parent_pid != lease.parent_pid
            || observed.parent_start_time != lease.parent_start_time
            || observed.parent_executable != lease.parent_executable
        {
            return Err(format!(
                "start_blocked=true;start_allowed=false;block_reason=runtime-owner-lease-changed;runtime_role={role};network={network};message=Ownership metadata changed during reconciliation. No process was signaled."
            ));
        }

        let worker_metadata = match std::fs::symlink_metadata(&worker_path) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
                return Err(format!(
                    "start_blocked=true;start_allowed=false;block_reason=runtime-owner-worker-untrusted;runtime_role={role};network={network};message=Worker ownership metadata is not a trusted regular file. No process was signaled."
                ));
            }
            Ok(metadata) => Some(metadata),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => {
                return Err(format!(
                    "inspect runtime owner worker identity failed {}: {error}",
                    worker_path.display()
                ));
            }
        };
        if worker_metadata.is_none() {
            let starting_deadline_ms = observed
                .published_ms
                .saturating_add(u128::from(KGW_RUNTIME_OWNER_STARTING_GRACE_MS_V1));
            if kgw_worker_now_ms() >= starting_deadline_ms {
                kgw_runtime_owner_remove_files_v1(&path, &worker_path);
                return Ok(Some(format!(
                    "reconciliation=removed-abandoned-start;role={role};network={network};parent_pid={}",
                    observed.parent_pid
                )));
            }
        } else {
            let worker = kgw_runtime_owner_read_worker_v1(&worker_path)?;
            if worker.version != KGW_RUNTIME_OWNER_LEASE_VERSION_V1
                || worker.runtime_role != role
                || worker.network != network
                || worker.parent_pid != observed.parent_pid
                || worker.parent_start_time != observed.parent_start_time
                || worker.parent_executable != observed.parent_executable
                || worker.worker_pid == 0
                || worker.worker_executable != observed.parent_executable
            {
                return Err(format!(
                    "start_blocked=true;start_allowed=false;block_reason=runtime-owner-worker-identity-mismatch;runtime_role={role};network={network};message=Worker ownership metadata does not match the immutable reservation. No process was signaled."
                ));
            }
            let exact_worker_alive = kgw_process_identity_for_worker_v1(worker.worker_pid)
                .is_ok_and(|identity| {
                    identity.start_time == worker.worker_start_time
                        && identity.executable == worker.worker_executable
                });
            if !exact_worker_alive {
                kgw_runtime_owner_remove_files_v1(&path, &worker_path);
                return Ok(Some(format!(
                    "reconciliation=removed-terminal-lease;role={role};network={network};worker_pid={}",
                    worker.worker_pid
                )));
            }
        }

        if std::time::Instant::now() >= deadline {
            return Err(format!(
                "start_blocked=true;start_allowed=false;block_reason=orphan-terminality-unproven;runtime_role={role};network={network};message=Exact prior worker did not terminate within the reconciliation window. No unrelated process was targeted."
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}

fn kgw_runtime_owner_prepare_directory_v1(lease_path: &std::path::Path) -> Result<(), String> {
    if let Some(parent) = lease_path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            format!(
                "create runtime owner lease directory failed {}: {error}",
                parent.display()
            )
        })?;
        let metadata = std::fs::symlink_metadata(parent).map_err(|error| {
            format!(
                "inspect runtime owner lease directory failed {}: {error}",
                parent.display()
            )
        })?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(format!(
                "runtime owner lease directory is not a trusted directory: {}",
                parent.display()
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700)).map_err(
                |error| {
                    format!(
                        "restrict runtime owner lease directory failed {}: {error}",
                        parent.display()
                    )
                },
            )?;
        }
    }
    Ok(())
}

struct KgwRuntimeOwnerReservationGuardV1 {
    lease_path: std::path::PathBuf,
    worker_path: Option<std::path::PathBuf>,
    armed: bool,
}

impl KgwRuntimeOwnerReservationGuardV1 {
    fn new(path: std::path::PathBuf) -> Self {
        Self {
            lease_path: path,
            worker_path: None,
            armed: true,
        }
    }

    fn set_worker_path(&mut self, path: std::path::PathBuf) {
        self.worker_path = Some(path);
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for KgwRuntimeOwnerReservationGuardV1 {
    fn drop(&mut self) {
        if self.armed {
            if let Some(worker_path) = &self.worker_path {
                kgw_runtime_owner_remove_files_v1(&self.lease_path, worker_path);
            } else {
                kgw_runtime_owner_remove_lease_v1(&self.lease_path);
            }
        }
    }
}

fn kgw_runtime_owner_reserve_lease_v1(
    lease_path: &std::path::Path,
    lease: &KgwRuntimeOwnerLeaseV1,
) -> Result<(), String> {
    kgw_runtime_owner_prepare_directory_v1(lease_path)?;
    let payload = serde_json::to_vec(lease)
        .map_err(|error| format!("serialize runtime owner lease failed: {error}"))?;
    let mut options = std::fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = match options.open(lease_path) {
        Ok(file) => file,
        Err(error) => {
            return Err(format!(
                "reserve runtime owner lease failed {}: {error}",
                lease_path.display()
            ));
        }
    };
    if let Err(error) = file.write_all(&payload).and_then(|()| file.sync_all()) {
        let _ = std::fs::remove_file(lease_path);
        return Err(format!(
            "write runtime owner lease reservation failed {}: {error}",
            lease_path.display()
        ));
    }
    Ok(())
}

fn kgw_runtime_owner_update_spawned_lease_v1(
    lease_path: &std::path::Path,
    expected_parent: &KgwProcessIdentityV1,
    worker: &KgwProcessIdentityV1,
) -> Result<std::path::PathBuf, String> {
    let file_metadata = std::fs::symlink_metadata(lease_path).map_err(|error| {
        format!(
            "inspect runtime owner reservation failed {}: {error}",
            lease_path.display()
        )
    })?;
    if file_metadata.file_type().is_symlink() || !file_metadata.is_file() {
        return Err("runtime owner reservation is not a trusted regular file".to_string());
    }
    let payload = std::fs::read(lease_path)
        .map_err(|error| format!("read spawned runtime owner lease failed: {error}"))?;
    let lease: KgwRuntimeOwnerLeaseV1 = serde_json::from_slice(&payload)
        .map_err(|error| format!("parse spawned runtime owner lease failed: {error}"))?;
    if lease.parent_pid != expected_parent.pid
        || lease.parent_start_time != expected_parent.start_time
        || lease.parent_executable != expected_parent.executable
    {
        return Err(
            "runtime owner reservation identity changed before spawn publication".to_string(),
        );
    }
    let published = KgwRuntimeOwnerWorkerV1 {
        version: KGW_RUNTIME_OWNER_LEASE_VERSION_V1,
        runtime_role: lease.runtime_role,
        network: lease.network,
        parent_pid: lease.parent_pid,
        parent_start_time: lease.parent_start_time,
        parent_executable: lease.parent_executable,
        worker_pid: worker.pid,
        worker_start_time: worker.start_time,
        worker_executable: worker.executable.clone(),
        published_ms: kgw_worker_now_ms(),
    };
    let payload = serde_json::to_vec(&published)
        .map_err(|error| format!("serialize spawned runtime owner identity failed: {error}"))?;
    let worker_path = kgw_runtime_owner_worker_path_v1(lease_path, expected_parent);
    static WORKER_IDENTITY_SEQUENCE: AtomicU64 = AtomicU64::new(1);
    let temporary = worker_path.with_extension(format!(
        "{}-{}-{}.writing",
        std::process::id(),
        kgw_worker_now_ms(),
        WORKER_IDENTITY_SEQUENCE.fetch_add(1, Ordering::SeqCst)
    ));
    {
        let mut options = std::fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary).map_err(|error| {
            format!(
                "create runtime owner worker identity failed {}: {error}",
                temporary.display()
            )
        })?;
        file.write_all(&payload).map_err(|error| {
            format!(
                "write runtime owner worker identity failed {}: {error}",
                temporary.display()
            )
        })?;
        file.sync_all().map_err(|error| {
            format!(
                "sync runtime owner worker identity failed {}: {error}",
                temporary.display()
            )
        })?;
    }
    #[cfg(unix)]
    let publish_result = std::fs::hard_link(&temporary, &worker_path);
    #[cfg(windows)]
    let publish_result = std::fs::rename(&temporary, &worker_path);
    #[cfg(not(any(unix, windows)))]
    let publish_result = Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "atomic worker identity publication is unsupported on this platform",
    ));
    if let Err(error) = publish_result {
        let _ = std::fs::remove_file(&temporary);
        return Err(format!(
            "publish runtime owner worker identity failed {}: {error}",
            worker_path.display()
        ));
    }
    let _ = std::fs::remove_file(&temporary);
    Ok(worker_path)
}

fn kgw_worker_next_raw_log_sequence_v1() -> u64 {
    KGW_RAW_PROCESS_LOG_SEQUENCE_V1.fetch_add(1, Ordering::SeqCst)
}

#[cfg(test)]
thread_local! {
    static KGW_START_TRACE_TEST_ENABLED_V1: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(crate) struct KgwStartTraceTestGuardV1 {
    previous: bool,
}

#[cfg(test)]
impl Drop for KgwStartTraceTestGuardV1 {
    fn drop(&mut self) {
        KGW_START_TRACE_TEST_ENABLED_V1.with(|enabled| enabled.set(self.previous));
    }
}

#[cfg(test)]
pub(crate) fn kgw_start_trace_test_enable_v1() -> KgwStartTraceTestGuardV1 {
    let previous = KGW_START_TRACE_TEST_ENABLED_V1.with(|enabled| {
        let previous = enabled.get();
        enabled.set(true);
        previous
    });

    KgwStartTraceTestGuardV1 { previous }
}

pub(crate) fn kgw_start_trace_enabled_v1() -> bool {
    #[cfg(test)]
    if KGW_START_TRACE_TEST_ENABLED_V1.with(|enabled| enabled.get()) {
        return true;
    }

    match std::env::var("KGW_START_TRACE") {
        Ok(value) => matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ),
        Err(_) => false,
    }
}

fn kgw_start_trace_json_escape_v1(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 16);

    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch.is_control() => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }

    out
}

/// Shared by native startup traces, application logs and the diagnostics IPC.
/// A sensitive value may span tokens or embedded JSON. Suppress its entire
/// field instead of copying the tail of a quoted or multi-line credential.
pub(crate) fn kgw_diagnostic_sensitive_v1(value: &str) -> bool {
    if value.len() > 64 * 1024 {
        return true;
    }
    // Treat URL userinfo and query/fragment payloads as private regardless
    // of provider-specific parameter names. Include JSON-escaped slashes.
    if (value.contains("://") || value.contains(r":\/\/")) && value.contains(['@', '?', '#']) {
        return true;
    }
    let lower = value.to_ascii_lowercase();
    if lower.contains("sk-proj-")
        || lower.split(|ch: char| !ch.is_ascii_alphanumeric()).any(|word| {
            matches!(word, "auth" | "pwd" | "seed")
        })
    {
        return true;
    }
    let key: String = lower
        .bytes()
        .filter(u8::is_ascii_alphanumeric)
        .map(char::from)
        .collect();
    [
        "apikey", "accesskey", "clientkey", "privatekey", "securesetting",
        "kgwdpapiv1", "bearer", "authorization", "cookie", "password",
        "passwd", "passphrase", "token", "secret", "mnemonic", "seedphrase",
        "seedwords", "recoveryphrase", "credential", "authheader", "rpcpass",
    ]
    .iter()
    .any(|marker| key.contains(*marker))
}

fn kgw_start_trace_clean_field_v1(value: &str, fallback: &str) -> String {
    if kgw_diagnostic_sensitive_v1(value) {
        return "[redacted]".into();
    }
    let clean = value
        .chars()
        .map(|ch| {
            if ch == '\r' || ch == '\n' || ch.is_control() {
                ' '
            } else {
                ch
            }
        })
        .collect::<String>()
        .trim()
        .to_string();

    if clean.is_empty() {
        return fallback.to_string();
    }

    clean.chars().take(160).collect()
}

fn kgw_start_trace_safe_details_v1(value: &str) -> String {
    if kgw_diagnostic_sensitive_v1(value) {
        return "{\"redacted\":true,\"reason\":\"sensitive-field\"}".to_string();
    }
    let lowered = value.to_ascii_lowercase();
    if lowered.contains("private")
        || lowered.contains("mnemonic")
        || lowered.contains("wallet")
        || lowered.contains("address")
    {
        return "{\"redacted\":true,\"reason\":\"sensitive-field\"}".to_string();
    }

    let clean = value
        .chars()
        .map(|ch| {
            if ch == '\r' || ch == '\n' || ch.is_control() {
                ' '
            } else {
                ch
            }
        })
        .collect::<String>();

    clean.chars().take(1200).collect()
}

pub(crate) fn kgw_start_trace_format_v1(
    source: &str,
    stage: &str,
    network: &str,
    action: &str,
    result: &str,
    details: Option<&str>,
) -> String {
    let source = kgw_start_trace_clean_field_v1(source, "native");
    let stage = kgw_start_trace_clean_field_v1(stage, "unknown");
    let network = kgw_start_trace_clean_field_v1(network, "unknown");
    let action = kgw_start_trace_clean_field_v1(action, "unknown");
    let result = kgw_start_trace_clean_field_v1(result, "unknown");
    let details = details.map(kgw_start_trace_safe_details_v1);

    let mut line = format!(
        "[KGW_START_TRACE] {{\"timestamp\":{},\"source\":\"{}\",\"stage\":\"{}\",\"network\":\"{}\",\"action\":\"{}\",\"result\":\"{}\"",
        kgw_worker_now_ms(),
        kgw_start_trace_json_escape_v1(&source),
        kgw_start_trace_json_escape_v1(&stage),
        kgw_start_trace_json_escape_v1(&network),
        kgw_start_trace_json_escape_v1(&action),
        kgw_start_trace_json_escape_v1(&result)
    );

    if let Some(details) = details {
        line.push_str(",\"details\":\"");
        line.push_str(&kgw_start_trace_json_escape_v1(&details));
        line.push('"');
    }

    line.push('}');
    line
}

#[cfg(test)]
static KGW_START_TRACE_TEST_LINES_V1: OnceLock<Mutex<Vec<String>>> = OnceLock::new();

#[cfg(test)]
#[allow(dead_code)]
pub(crate) fn kgw_start_trace_test_take_lines_v1() -> Vec<String> {
    let sink = KGW_START_TRACE_TEST_LINES_V1.get_or_init(|| Mutex::new(Vec::new()));
    match sink.lock() {
        Ok(mut guard) => std::mem::take(&mut *guard),
        Err(_) => Vec::new(),
    }
}

pub(crate) fn kgw_start_trace_emit_v1(
    source: &str,
    stage: &str,
    network: &str,
    action: &str,
    result: &str,
    details: Option<&str>,
) {
    if !kgw_start_trace_enabled_v1() {
        return;
    }

    let line = kgw_start_trace_format_v1(source, stage, network, action, result, details);
    eprintln!("{line}");

    #[cfg(test)]
    {
        let sink = KGW_START_TRACE_TEST_LINES_V1.get_or_init(|| Mutex::new(Vec::new()));
        if let Ok(mut guard) = sink.lock() {
            guard.push(line);
        }
    }
}

fn kgw_worker_key(role: &str, network: &str) -> String {
    format!(
        "{}:{}",
        role.trim().to_ascii_lowercase(),
        network.trim().to_ascii_lowercase()
    )
}

fn kgw_worker_replace_raw_log_buffer_v1(
    role: &str,
    network: &str,
) -> Result<KgwRawProcessLogBufferV1, String> {
    let buffer = Arc::new(Mutex::new(VecDeque::new()));
    let mut buffers = kgw_raw_process_log_buffers_v1()
        .lock()
        .map_err(|_| "raw process log buffer registry lock failed".to_string())?;
    buffers.insert(kgw_worker_key(role, network), Arc::clone(&buffer));
    Ok(buffer)
}

fn kgw_worker_clean_optional_identifier_v1(value: Option<String>) -> Option<String> {
    let clean = value?
        .chars()
        .filter(|ch| !ch.is_control() && *ch != '\0' && *ch != '\r' && *ch != '\n')
        .collect::<String>()
        .trim()
        .to_string();

    if clean.is_empty() {
        None
    } else {
        Some(clean.chars().take(128).collect())
    }
}

fn kgw_worker_push_raw_log(
    logs: &Arc<Mutex<VecDeque<KgwRuntimeRawLogEntryV1>>>,
    entry: KgwRuntimeRawLogEntryV1,
) {
    if let Ok(mut guard) = logs.lock() {
        if guard.len() >= KGW_RAW_PROCESS_LOG_BUFFER_LIMIT_V1 {
            guard.pop_front();
        }

        guard.push_back(entry);
    }
}

fn kgw_worker_raw_log_entry_v1(
    role: &str,
    network: &str,
    stream: &str,
    line: String,
) -> KgwRuntimeRawLogEntryV1 {
    KgwRuntimeRawLogEntryV1 {
        sequence: kgw_worker_next_raw_log_sequence_v1(),
        network: network.to_string(),
        source: "self-worker".to_string(),
        runtime_role: role.to_string(),
        // The official Bridge library exposes process-wide output and no
        // structural listener attribution. Keep this field unset rather than
        // inventing per-instance provenance from the active UI selection.
        bridge_instance_id: None,
        stream: stream.to_string(),
        received_ms: kgw_worker_now_ms_u64(),
        raw_text: line,
    }
}

#[cfg(test)]
#[allow(dead_code)] // Used by path-included integration tests; unused in the library test target.
pub(crate) fn kgw_raw_log_entry_for_test_v1(
    sequence: u64,
    network: &str,
    runtime_role: &str,
    bridge_instance_id: Option<&str>,
    stream: &str,
    raw_text: &str,
) -> KgwRuntimeRawLogEntryV1 {
    KgwRuntimeRawLogEntryV1 {
        sequence,
        network: network.to_string(),
        source: "self-worker".to_string(),
        runtime_role: runtime_role.to_string(),
        bridge_instance_id: bridge_instance_id.map(str::to_string),
        stream: stream.to_string(),
        received_ms: 1,
        raw_text: raw_text.to_string(),
    }
}

#[cfg(test)]
#[allow(dead_code)] // Used by path-included integration tests; unused in the library test target.
pub(crate) fn kgw_raw_log_text_from_entries_for_test_v1(
    mut entries: Vec<KgwRuntimeRawLogEntryV1>,
) -> String {
    entries.sort_by_key(|entry| entry.sequence);
    entries
        .into_iter()
        .map(|entry| entry.raw_text)
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn kgw_worker_safe_child_line_v1(line: &str) -> String {
    let clean = line
        .chars()
        .map(|ch| {
            if ch == '\r' || ch == '\n' || ch.is_control() {
                ' '
            } else {
                ch
            }
        })
        .collect::<String>();

    let mut redacted = Vec::new();
    let mut redact_next = false;

    for token in clean.split_whitespace() {
        let lower = token.to_ascii_lowercase();

        if redact_next {
            redacted.push("[redacted-sensitive-value]".to_string());
            redact_next = false;
            continue;
        }

        if matches!(
            lower.as_str(),
            "--internal-cpu-miner-address"
                | "--wallet"
                | "--wallet-address"
                | "--private-key"
                | "--token"
                | "--secret"
                | "--mnemonic"
        ) {
            redacted.push(token.to_string());
            redact_next = true;
            continue;
        }

        if lower.starts_with("kaspa:")
            || lower.starts_with("kaspatest:")
            || lower.starts_with("kaspadev:")
            || lower.starts_with("kaspareg:")
        {
            redacted.push("[redacted-wallet-address]".to_string());
            continue;
        }

        if let Some((key, _value)) = token.split_once('=') {
            let key_lower = key.to_ascii_lowercase();
            if key_lower.contains("token")
                || key_lower.contains("secret")
                || key_lower.contains("private")
                || key_lower.contains("mnemonic")
                || key_lower == "wallet"
                || key_lower == "wallet_address"
                || key_lower == "wallet-address"
                || key_lower == "internal_cpu_miner_address"
                || key_lower == "internal-cpu-miner-address"
            {
                redacted.push(format!("{key}=[redacted-sensitive-value]"));
                continue;
            }
        }

        redacted.push(token.to_string());
    }

    if redacted.is_empty() {
        String::new()
    } else {
        redacted.join(" ")
    }
}

pub(crate) fn kgw_worker_format_child_mirror_line_v1(
    role: &str,
    network: &str,
    bridge_instance_id: Option<&str>,
    stream: &str,
    child_pid: u32,
    line: &str,
) -> String {
    let prefix = if stream == "stdout" {
        "[KGW_CHILD_STDOUT]"
    } else {
        "[KGW_CHILD_STDERR]"
    };
    let safe_line = kgw_worker_safe_child_line_v1(line);
    let bridge_instance_json = bridge_instance_id
        .filter(|value| !value.trim().is_empty())
        .map(|value| format!("\"{}\"", kgw_start_trace_json_escape_v1(value.trim())))
        .unwrap_or_else(|| "null".to_string());

    format!(
        "{} {{\"timestamp\":{},\"eventKind\":\"diagnostic_transport_record\",\"network\":\"{}\",\"runtimeRole\":\"{}\",\"bridgeInstanceId\":{},\"pid\":{},\"stage\":\"diagnostic_transport.child.{}\",\"stream\":\"{}\",\"action\":\"start\",\"result\":\"line\",\"safeText\":\"{}\"}}",
        prefix,
        kgw_worker_now_ms(),
        kgw_start_trace_json_escape_v1(network),
        kgw_start_trace_json_escape_v1(role),
        bridge_instance_json,
        child_pid,
        kgw_start_trace_json_escape_v1(stream),
        kgw_start_trace_json_escape_v1(stream),
        kgw_start_trace_json_escape_v1(&safe_line)
    )
}

fn kgw_start_trace_capture_test_line_v1(_line: &str) {
    #[cfg(test)]
    {
        let sink = KGW_START_TRACE_TEST_LINES_V1.get_or_init(|| Mutex::new(Vec::new()));
        if let Ok(mut guard) = sink.lock() {
            guard.push(_line.to_string());
        }
    }
}

fn kgw_worker_argument_names_for_trace_v1(command: &Command) -> Vec<String> {
    let mut names = Vec::new();
    let mut previous_flag: Option<String> = None;

    for arg in command.get_args() {
        let text = arg.to_string_lossy().to_string();

        if text.starts_with("--") {
            previous_flag = Some(text.clone());
            names.push(text);
            continue;
        }

        let placeholder = match previous_flag.as_deref() {
            Some("--kgw-self-worker") => "<runtime-role>",
            Some("--network") => "<network>",
            Some("--appdir") => "<database-directory>",
            Some("--rpc") => "<rpc-endpoint>",
            Some("--listen") => "<p2p-listen>",
            Some("--stratum") => "<stratum-endpoint>",
            Some("--node-mode") => "<node-mode>",
            Some("--bridge-config") => "<bridge-config-path>",
            Some("--effective-bridge-settings-path") => "<effective-bridge-settings-path>",
            Some("--bridge-instance-listen") => "<bridge-instance-listen>",
            Some("--internal-cpu-miner-address") => "<redacted-wallet-address>",
            Some("--internal-cpu-miner-threads") => "<thread-count>",
            Some("--internal-cpu-miner-throttle-ms") => "<throttle-ms>",
            Some("--internal-cpu-miner-template-poll-ms") => "<template-poll-ms>",
            Some("--desktop-parent-pid") => "<parent-pid>",
            Some("--desktop-parent-start-time") => "<parent-start-time>",
            Some("--desktop-parent-executable") => "<parent-executable>",
            Some("--exact") => "<test-name>",
            Some(flag) if flag.starts_with("--") => "<argument>",
            _ => "<argument>",
        };

        names.push(placeholder.to_string());
        previous_flag = None;
    }

    names
}

pub(crate) fn kgw_validate_live_smoke_parent_settings_v1(
    network: &str,
    appdir: &str,
    rpc: &str,
    p2p_listen: Option<&str>,
) -> Result<kaspa_gateway_rk_node::NodeSettings, String> {
    let mut settings = kaspa_gateway_rk_node::NodeSettings::from_strings(
        network.to_string(),
        "integrated-as-daemon".to_string(),
        "disable".to_string(),
    )
    .map_err(|error| error.to_string())?;
    if matches!(settings.network, kaspa_gateway_rk_node::KgwNetwork::Testnet13 | kaspa_gateway_rk_node::KgwNetwork::Testnet14) {
        return Err("live smoke parent does not start experimental networks".to_string());
    }
    let appdir_path = std::path::Path::new(appdir);
    if !appdir_path.is_absolute()
        || appdir.trim().is_empty()
        || appdir.contains('\0')
        || appdir.contains('\n')
        || appdir.contains('\r')
    {
        return Err("live smoke app directory must be a safe absolute path".to_string());
    }
    let validate_loopback_endpoint = |label: &str, value: &str| -> Result<(), String> {
        let (host, port) = value
            .rsplit_once(':')
            .ok_or_else(|| format!("{label} must contain host and port"))?;
        if !matches!(host, "127.0.0.1" | "localhost" | "[::1]") {
            return Err(format!("{label} must bind to loopback"));
        }
        let port = port
            .parse::<u16>()
            .map_err(|error| format!("{label} port is invalid: {error}"))?;
        if port == 0 {
            return Err(format!("{label} port cannot be zero"));
        }
        Ok(())
    };
    validate_loopback_endpoint("live smoke RPC", rpc)?;
    if let Some(listen) = p2p_listen {
        validate_loopback_endpoint("live smoke P2P", listen)?;
    }

    let mut effective_node = settings.effective_node.clone();
    effective_node.rpc_listen = rpc.to_string();
    effective_node.p2p_listen = p2p_listen.map(str::to_string);
    settings
        .apply_effective_node_settings(effective_node)
        .map_err(|error| error.to_string())?;
    settings.app_dir_name = appdir.to_string();
    Ok(settings)
}

fn kgw_worker_endpoint_port_v1(endpoint: &str) -> Option<u16> {
    endpoint
        .rsplit(':')
        .next()
        .and_then(|value| value.trim().parse::<u16>().ok())
}

fn kgw_worker_node_mode_for_trace_v1(role: &str, bridge_node_mode: &str) -> String {
    if role == "node" {
        "same-exe-self-worker".to_string()
    } else {
        bridge_node_mode.to_string()
    }
}

fn kgw_worker_spawn_plan_details_v1(
    role: &str,
    network: &str,
    node_mode: &str,
    settings: &kaspa_gateway_rk_node::NodeSettings,
    command: &Command,
    uses_test_command: bool,
    has_bridge_config_path: bool,
) -> String {
    let executable_path = command.get_program().to_string_lossy().to_string();
    let working_directory = command
        .get_current_dir()
        .map(|path| path.to_string_lossy().to_string())
        .or_else(|| {
            std::env::current_dir()
                .ok()
                .map(|path| path.to_string_lossy().to_string())
        })
        .unwrap_or_else(|| "unknown".to_string());

    serde_json::json!({
        "runtimeRole": role,
        "network": network,
        "nodeMode": node_mode,
        "sameExecutable": true,
        "externalKaspadExe": false,
        "usesTestCommand": uses_test_command,
        "hasBridgeConfigPath": has_bridge_config_path,
        "executablePath": executable_path,
        "workingDirectory": working_directory,
        "argumentNames": kgw_worker_argument_names_for_trace_v1(command),
        "databaseDirectory": settings.app_dir_name,
        "rpcPort": kgw_worker_endpoint_port_v1(&settings.rpc_endpoint),
        "stratumPort": kgw_worker_endpoint_port_v1(&settings.stratum_listen),
    })
    .to_string()
}

fn kgw_worker_apply_current_dir_v1(command: &mut Command) {
    if let Ok(current_dir) = std::env::current_dir() {
        command.current_dir(current_dir);
    }
}

fn kgw_worker_startup_control_path_v1(role: &str, network: &str) -> std::path::PathBuf {
    static STARTUP_CONTROL_SEQUENCE: AtomicU64 = AtomicU64::new(1);
    let nonce = kgw_worker_now_ms();
    let sequence = STARTUP_CONTROL_SEQUENCE.fetch_add(1, Ordering::SeqCst);
    std::env::temp_dir()
        .join("KaspaGateway")
        .join("startup-control")
        .join(format!(
            "{}-{}-{}-{nonce}-{sequence}.json",
            role,
            network,
            std::process::id()
        ))
}

fn kgw_worker_stop_control_paths_v1(
    role: &str,
    network: &str,
) -> (std::path::PathBuf, std::path::PathBuf) {
    static STOP_CONTROL_SEQUENCE: AtomicU64 = AtomicU64::new(1);
    let nonce = kgw_worker_now_ms();
    let sequence = STOP_CONTROL_SEQUENCE.fetch_add(1, Ordering::SeqCst);
    let stem = format!(
        "{}-{}-{}-{nonce}-{sequence}",
        role,
        network,
        std::process::id()
    );
    let parent = std::env::temp_dir()
        .join("KaspaGateway")
        .join("stop-control");
    (
        parent.join(format!("{stem}-request.json")),
        parent.join(format!("{stem}-outcome.json")),
    )
}

fn kgw_worker_effective_node_settings_path_v1(role: &str, network: &str) -> std::path::PathBuf {
    static EFFECTIVE_SETTINGS_SEQUENCE: AtomicU64 = AtomicU64::new(1);
    let nonce = kgw_worker_now_ms();
    let sequence = EFFECTIVE_SETTINGS_SEQUENCE.fetch_add(1, Ordering::SeqCst);
    std::env::temp_dir()
        .join("KaspaGateway")
        .join("effective-node-settings")
        .join(format!(
            "{}-{}-{}-{nonce}-{sequence}.json",
            role,
            network,
            std::process::id()
        ))
}

fn kgw_worker_effective_bridge_settings_path_v1(role: &str, network: &str) -> std::path::PathBuf {
    static EFFECTIVE_SETTINGS_SEQUENCE: AtomicU64 = AtomicU64::new(1);
    let nonce = kgw_worker_now_ms();
    let sequence = EFFECTIVE_SETTINGS_SEQUENCE.fetch_add(1, Ordering::SeqCst);
    std::env::temp_dir()
        .join("KaspaGateway")
        .join("effective-bridge-settings")
        .join(format!(
            "{}-{}-{}-{nonce}-{sequence}.json",
            role,
            network,
            std::process::id()
        ))
}

fn kgw_worker_atomic_write_json_v1<T: Serialize>(
    path: &std::path::Path,
    value: &T,
) -> Result<(), String> {
    let payload = serde_json::to_vec(value)
        .map_err(|error| format!("serialize control message failed: {error}"))?;
    static CONTROL_WRITE_SEQUENCE: AtomicU64 = AtomicU64::new(1);
    let temporary = path.with_extension(format!(
        "{}-{}-{}.writing",
        std::process::id(),
        kgw_worker_now_ms(),
        CONTROL_WRITE_SEQUENCE.fetch_add(1, Ordering::SeqCst)
    ));

    {
        let mut options = std::fs::OpenOptions::new();
        options.create_new(true).write(true).append(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary).map_err(|error| {
            format!(
                "create control message failed {}: {error}",
                temporary.display()
            )
        })?;
        file.write_all(&payload).map_err(|error| {
            format!(
                "write control message failed {}: {error}",
                temporary.display()
            )
        })?;
        file.sync_all().map_err(|error| {
            format!(
                "sync control message failed {}: {error}",
                temporary.display()
            )
        })?;
    }

    std::fs::rename(&temporary, path).map_err(|error| {
        let _ = std::fs::remove_file(&temporary);
        format!("publish control message failed {}: {error}", path.display())
    })
}

fn kgw_worker_control_directory_v1(path: &std::path::Path) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("control path has no parent: {}", path.display()))?;
    std::fs::create_dir_all(parent).map_err(|error| {
        format!(
            "create runtime control directory failed {}: {error}",
            parent.display()
        )
    })?;
    let metadata = std::fs::symlink_metadata(parent).map_err(|error| {
        format!(
            "inspect runtime control directory failed {}: {error}",
            parent.display()
        )
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(format!(
            "runtime control directory is not a trusted directory: {}",
            parent.display()
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700)).map_err(
            |error| {
                format!(
                    "restrict runtime control directory failed {}: {error}",
                    parent.display()
                )
            },
        )?;
    }
    Ok(())
}

fn kgw_worker_remove_stop_control_v1(worker: &KgwParallelSelfWorker) {
    for path in [&worker.stop_request_path, &worker.stop_outcome_path] {
        let _ = std::fs::remove_file(path);
    }
}

fn kgw_worker_remove_stop_request_v1(worker: &KgwParallelSelfWorker) {
    let _ = std::fs::remove_file(&worker.stop_request_path);
}

fn kgw_worker_finalize_ownership_v1(worker: &mut KgwParallelSelfWorker) {
    #[cfg(windows)]
    if let Some(pipe) = worker.independent_pipe.take() { pipe.close(); }
    kgw_runtime_owner_remove_files_v1(&worker.lease_path, &worker.lease_worker_path);
    kgw_worker_remove_stop_control_v1(worker);
}

fn kgw_worker_read_stop_outcome_v1(
    path: &std::path::Path,
) -> Result<KgwStopOutcomeMessageV1, String> {
    let payload = std::fs::read(path)
        .map_err(|error| format!("read stop outcome failed {}: {error}", path.display()))?;
    serde_json::from_slice(&payload)
        .map_err(|error| format!("parse stop outcome failed {}: {error}", path.display()))
}

pub(crate) fn kgw_worker_validate_stop_outcome_v1(
    message: KgwStopOutcomeMessageV1,
    role: &str,
    network: &str,
    worker_pid: u32,
) -> Result<KgwValidatedStopOutcomeV1, String> {
    if message.version != 1 {
        return Err(format!(
            "stop attestation protocol version mismatch;expected=1;actual={}",
            message.version
        ));
    }
    if message.runtime_role != role
        || message.network != network
        || message.worker_pid != worker_pid
    {
        return Err(format!(
            "stop attestation identity mismatch;expected_role={role};actual_role={};expected_network={network};actual_network={};expected_pid={worker_pid};actual_pid={}",
            message.runtime_role, message.network, message.worker_pid
        ));
    }

    match message.outcome.as_str() {
        "STOPPED" => {
            if !message.all_owned_components_terminal {
                return Err(format!(
                    "stop attestation STOPPED lacks terminal ownership proof;role={role};network={network};pid={worker_pid}"
                ));
            }
            message
                .evidence
                .filter(|evidence| !evidence.trim().is_empty())
                .map(KgwValidatedStopOutcomeV1::Stopped)
                .ok_or_else(|| {
                    format!(
                        "stop attestation STOPPED is missing evidence;role={role};network={network};pid={worker_pid}"
                    )
                })
        }
        "FAILED" => {
            let error = message
                .error
                .filter(|error| !error.trim().is_empty())
                .ok_or_else(|| {
                    format!(
                        "stop attestation FAILED is missing an error;role={role};network={network};pid={worker_pid}"
                    )
                })?;
            Ok(KgwValidatedStopOutcomeV1::Failed {
                error: format!(
                    "official graceful shutdown failed;role={role};network={network};pid={worker_pid};error={error}"
                ),
                all_owned_components_terminal: message.all_owned_components_terminal,
            })
        }
        other => Err(format!(
            "stop attestation outcome is invalid;role={role};network={network};pid={worker_pid};outcome={other}"
        )),
    }
}

fn kgw_worker_read_startup_control_v1(
    path: &std::path::Path,
) -> Result<KgwStartupControlMessageV1, String> {
    let payload = std::fs::read(path)
        .map_err(|error| format!("read startup control failed {}: {error}", path.display()))?;
    serde_json::from_slice(&payload)
        .map_err(|error| format!("parse startup control failed {}: {error}", path.display()))
}

pub(crate) fn kgw_worker_validate_startup_attestation_v1(
    message: KgwStartupControlMessageV1,
    role: &str,
    network: &str,
) -> Result<String, String> {
    if message.version != 1 {
        return Err(format!(
            "startup attestation protocol version mismatch;expected=1;actual={}",
            message.version
        ));
    }

    if message.runtime_role != role || message.network != network {
        return Err(format!(
            "startup attestation identity mismatch;expected_role={};actual_role={};expected_network={};actual_network={}",
            role, message.runtime_role, network, message.network
        ));
    }

    match message.outcome.as_str() {
        "READY" => message
            .evidence
            .filter(|evidence| !evidence.trim().is_empty())
            .ok_or_else(|| {
                format!(
                    "startup attestation READY is missing evidence;role={};network={}",
                    role, network
                )
            }),
        "FAILED" => Err(format!(
            "role startup failed;role={};network={};error={}",
            role,
            network,
            message
                .error
                .unwrap_or_else(|| "self-worker reported FAILED without an error".to_string())
        )),
        other => Err(format!(
            "startup attestation outcome is invalid;role={};network={};outcome={other}",
            role, network
        )),
    }
}

fn kgw_worker_remove_startup_control_v1(path: &std::path::Path) {
    let _ = std::fs::remove_file(path);
}

fn kgw_worker_wait_for_startup_attestation_v1(
    child: &mut Child,
    path: &std::path::Path,
    role: &str,
    network: &str,
    logs: &Arc<Mutex<VecDeque<KgwRuntimeRawLogEntryV1>>>,
) -> Result<String, String> {
    let timeout_ms = std::env::var("KGW_TEST_STARTUP_ATTESTATION_TIMEOUT_MS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(match role {
            "bridge" => KGW_BRIDGE_PARENT_STARTUP_ATTESTATION_TIMEOUT_MS_V1,
            _ => KGW_NODE_PARENT_STARTUP_ATTESTATION_TIMEOUT_MS_V1,
        });
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);

    loop {
        if path.is_file() {
            let message = kgw_worker_read_startup_control_v1(path);
            kgw_worker_remove_startup_control_v1(path);
            return kgw_worker_validate_startup_attestation_v1(message?, role, network);
        }

        if let Some(exit_status) = child.try_wait().map_err(|error| error.to_string())? {
            kgw_worker_remove_startup_control_v1(path);
            let captured = logs
                .lock()
                .map(|guard| {
                    guard
                        .iter()
                        .map(|entry| kgw_worker_safe_child_line_v1(&entry.raw_text))
                        .collect::<Vec<_>>()
                        .join(" | ")
                })
                .unwrap_or_else(|_| "worker log lock failed".to_string());
            let exit_code = exit_status
                .code()
                .map_or_else(|| "unknown".to_string(), |code| code.to_string());
            return Err(format!(
                "self-worker exited before role readiness;role={};network={};status={};exit_code={};logs={}",
                role, network, exit_status, exit_code, captured
            ));
        }

        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            kgw_worker_remove_startup_control_v1(path);
            return Err(format!(
                "role startup attestation timed out;role={};network={};timeout_ms={timeout_ms}",
                role, network
            ));
        }

        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}

fn kgw_worker_spawn_reader<R>(
    role: String,
    network: String,
    bridge_instance_id: Option<String>,
    stream: String,
    child_pid: u32,
    reader: R,
    logs: Arc<Mutex<VecDeque<KgwRuntimeRawLogEntryV1>>>,
    observation: Arc<KgwOwnedObservationV1>,
) -> std::thread::JoinHandle<()>
where
    R: std::io::Read + Send + 'static,
{
    // This reader receives only its own child's private observation slot.
    let miner_logs=local_miner_raw_logs::attach(&role,&network,&stream,child_pid);
    std::thread::spawn(move || {
        let buffered = BufReader::new(reader);

        for line in buffered.lines() {
            match line {
                Ok(line) => {
                    // Strict native Raw Node/Bridge Log: internal status frames
                    // are consumed by the control channel and never published
                    // to the raw buffer, live UI, log copy, or exported text.
                    if observation.capture(&stream, &line, std::time::Instant::now()) {
                        continue;
                    }
                    if miner_logs.as_ref().is_some_and(|h|local_miner_raw_logs::capture(h,&line)){continue;}
                    if kgw_start_trace_enabled_v1() {
                        let mirror = kgw_worker_format_child_mirror_line_v1(
                            &role,
                            &network,
                            bridge_instance_id.as_deref(),
                            &stream,
                            child_pid,
                            &line,
                        );
                        eprintln!("{mirror}");
                        kgw_start_trace_capture_test_line_v1(&mirror);
                    }

                    let entry = kgw_worker_raw_log_entry_v1(&role, &network, &stream, line);
                    kgw_worker_push_raw_log(&logs, entry);
                }
                Err(_error) => {
                    kgw_start_trace_emit_v1(
                        "native",
                        "native.diagnostic_transport_reader_error",
                        &network,
                        "read-child-line",
                        "error",
                        Some(&format!(
                            "{{\"eventKind\":\"diagnostic_transport_record\",\"runtimeRole\":\"{}\",\"stream\":\"{}\",\"pid\":{},\"error\":\"{}\"}}",
                            kgw_start_trace_json_escape_v1(&role),
                            kgw_start_trace_json_escape_v1(&stream),
                            child_pid,
                            kgw_start_trace_json_escape_v1(&_error.to_string())
                        )),
                    );
                    break;
                }
            }
        }
        // Dropping the lease marks only this local miner source as ended, retaining its raw text.
        drop(miner_logs);
        // EOF/error on the observation pipe invalidates telemetry immediately.
        // A stdout reader ending cannot alter the stderr observation slot.
        if stream == "stderr" {
            observation.close();
        }
    })
}

fn kgw_worker_join_readers_v1(reader_handles: Vec<std::thread::JoinHandle<()>>) {
    for reader_handle in reader_handles {
        let _ = reader_handle.join();
    }
}

#[cfg(test)]
#[allow(dead_code)] // Used by path-included integration tests.
pub(crate) fn kgw_capture_raw_pipe_for_test_v1<R>(
    role: &str,
    network: &str,
    stream: &str,
    reader: R,
    logs: KgwRawProcessLogBufferV1,
) -> std::thread::JoinHandle<()>
where
    R: std::io::Read + Send + 'static,
{
    kgw_worker_spawn_reader(
        role.to_string(),
        network.to_string(),
        None,
        stream.to_string(),
        1,
        reader,
        logs,
        Arc::new(KgwOwnedObservationV1::new(role, network, 1)),
    )
}

#[cfg(test)]
#[allow(dead_code)] // Used by path-included integration tests.
pub(crate) fn kgw_empty_raw_log_buffer_for_test_v1() -> KgwRawProcessLogBufferV1 {
    Arc::new(Mutex::new(VecDeque::new()))
}

#[cfg(test)]
#[allow(dead_code)] // Used by path-included integration tests.
pub(crate) fn kgw_raw_log_buffer_entries_for_test_v1(
    logs: &KgwRawProcessLogBufferV1,
) -> Vec<KgwRuntimeRawLogEntryV1> {
    logs.lock()
        .map(|entries| entries.iter().cloned().collect())
        .unwrap_or_default()
}

#[cfg(test)]
#[allow(dead_code)] // Used by path-included integration tests.
pub(crate) fn kgw_clear_raw_process_log_buffers_for_test_v1() {
    if let Ok(mut buffers) = kgw_raw_process_log_buffers_v1().lock() {
        buffers.clear();
    }
}

#[allow(clippy::too_many_arguments)]
fn kgw_worker_command(
    role: &str,
    network: &str,
    settings: &kaspa_gateway_rk_node::NodeSettings,
    startup_control_path: &std::path::Path,
    stop_request_path: &std::path::Path,
    stop_outcome_path: &std::path::Path,
    effective_node_settings_path: &std::path::Path,
    effective_bridge_settings_path: &std::path::Path,
    parent_identity: &KgwProcessIdentityV1,
) -> Result<Command, String> {
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let mut command = Command::new(exe);
    kgw_worker_apply_current_dir_v1(&mut command);

    #[cfg(test)]
    if let Some(path) = std::env::var_os("KGW_TEST_SELF_WORKER_MISSING_COMMAND") {
        let mut missing = Command::new(path);
        kgw_worker_apply_current_dir_v1(&mut missing);
        missing
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(Stdio::null());
        return Ok(missing);
    }

    #[cfg(test)]
    if let Some(fail_line) = std::env::var_os("KGW_TEST_SELF_WORKER_FAIL_COMMAND") {
        command
            .arg("--exact")
            .arg("integrated_runtime_commands::kgw_test_self_worker_fail")
            .arg("--nocapture")
            .env("KGW_TEST_SELF_WORKER_FAIL_CHILD", "1")
            .env("KGW_TEST_SELF_WORKER_FAIL_STDERR", fail_line)
            .env("KGW_TEST_SELF_WORKER_ROLE", role)
            .env("KGW_TEST_SELF_WORKER_NETWORK", network)
            .env("KGW_TEST_SELF_WORKER_CONTROL_PATH", startup_control_path)
            .env("KGW_TEST_SELF_WORKER_STOP_REQUEST_PATH", stop_request_path)
            .env("KGW_TEST_SELF_WORKER_STOP_OUTCOME_PATH", stop_outcome_path)
            .env(
                "KGW_TEST_SELF_WORKER_PARENT_PID",
                parent_identity.pid.to_string(),
            )
            .env(
                "KGW_TEST_SELF_WORKER_PARENT_START_TIME",
                parent_identity.start_time.to_string(),
            )
            .env(
                "KGW_TEST_SELF_WORKER_PARENT_EXECUTABLE",
                &parent_identity.executable,
            )
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(Stdio::null());
        return Ok(command);
    }

    #[cfg(test)]
    if let Some(fail_line) = std::env::var_os("KGW_TEST_SELF_WORKER_DELAYED_FAIL_COMMAND") {
        command
            .arg("--exact")
            .arg("integrated_runtime_commands::kgw_test_self_worker_delayed_fail")
            .arg("--nocapture")
            .env("KGW_TEST_SELF_WORKER_DELAYED_FAIL_CHILD", "1")
            .env("KGW_TEST_SELF_WORKER_DELAYED_FAIL_STDERR", fail_line)
            .env("KGW_TEST_SELF_WORKER_ROLE", role)
            .env("KGW_TEST_SELF_WORKER_NETWORK", network)
            .env("KGW_TEST_SELF_WORKER_CONTROL_PATH", startup_control_path)
            .env("KGW_TEST_SELF_WORKER_STOP_REQUEST_PATH", stop_request_path)
            .env("KGW_TEST_SELF_WORKER_STOP_OUTCOME_PATH", stop_outcome_path)
            .env(
                "KGW_TEST_SELF_WORKER_PARENT_PID",
                parent_identity.pid.to_string(),
            )
            .env(
                "KGW_TEST_SELF_WORKER_PARENT_START_TIME",
                parent_identity.start_time.to_string(),
            )
            .env(
                "KGW_TEST_SELF_WORKER_PARENT_EXECUTABLE",
                &parent_identity.executable,
            )
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(Stdio::null());
        return Ok(command);
    }

    #[cfg(test)]
    if std::env::var_os("KGW_TEST_SELF_WORKER_COMMAND").is_some() {
        command
            .arg("--exact")
            .arg("integrated_runtime_commands::kgw_test_self_worker_hold")
            // Exercise serial libtest framing regardless of the outer harness.
            .arg("--test-threads=1")
            .arg("--nocapture")
            .env("KGW_TEST_SELF_WORKER_CHILD", "1")
            .env("KGW_TEST_SELF_WORKER_ROLE", role)
            .env("KGW_TEST_SELF_WORKER_NETWORK", network)
            .env("KGW_TEST_SELF_WORKER_CONTROL_PATH", startup_control_path)
            .env("KGW_TEST_SELF_WORKER_STOP_REQUEST_PATH", stop_request_path)
            .env("KGW_TEST_SELF_WORKER_STOP_OUTCOME_PATH", stop_outcome_path)
            .env(
                "KGW_TEST_SELF_WORKER_PARENT_PID",
                parent_identity.pid.to_string(),
            )
            .env(
                "KGW_TEST_SELF_WORKER_PARENT_START_TIME",
                parent_identity.start_time.to_string(),
            )
            .env(
                "KGW_TEST_SELF_WORKER_PARENT_EXECUTABLE",
                &parent_identity.executable,
            )
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(Stdio::null());
        for key in [
            "KGW_TEST_SELF_WORKER_READY_DELAY_MS",
            "KGW_TEST_SELF_WORKER_STDOUT",
            "KGW_TEST_SELF_WORKER_STDERR",
            "KGW_TEST_SELF_WORKER_HANG_ON_STOP",
            "KGW_TEST_SELF_WORKER_TIMEOUT_ON_STOP",
            "KGW_TEST_SELF_WORKER_FAIL_ON_STOP",
            "KGW_TEST_SELF_WORKER_BRIDGE_LISTENER_FAIL_ON_STOP",
            "KGW_TEST_SELF_WORKER_EXIT_AFTER_READY_MS",
            "KGW_TEST_SELF_WORKER_EXIT_AFTER_READY_ACK_PATH",
            "KGW_TEST_SELF_WORKER_OWNED_NODE_STOP_MARKER_PATH",
        ] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        return Ok(command);
    }

    command
        .arg("--kgw-self-worker")
        .arg(role)
        .arg("--network")
        .arg(network)
        .arg("--appdir")
        .arg(&settings.app_dir_name)
        // Node-mode identity is part of the same-EXE child boundary. The
        // child independently rejects missing/unsupported values.
        .args(
            (role == "node")
                .then(|| ["--node-mode", settings.node_kind.as_str()])
                .into_iter()
                .flatten(),
        )
        .arg("--rpc")
        .arg(&settings.rpc_endpoint)
        .args(
            settings
                .p2p_listen
                .as_deref()
                .into_iter()
                .flat_map(|listen| ["--listen", listen]),
        )
        .arg("--startup-control-path")
        .arg(startup_control_path)
        .arg("--stop-request-path")
        .arg(stop_request_path)
        .arg("--stop-outcome-path")
        .arg(stop_outcome_path)
        .arg("--effective-node-settings-path")
        .arg(effective_node_settings_path)
        .arg("--effective-bridge-settings-path")
        .arg(effective_bridge_settings_path)
        .arg("--desktop-parent-pid")
        .arg(parent_identity.pid.to_string())
        .arg("--desktop-parent-start-time")
        .arg(parent_identity.start_time.to_string())
        .arg("--desktop-parent-executable")
        .arg(&parent_identity.executable)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null());

    #[cfg(all(windows, feature = "official-kaspa-runtime-mainline", not(test)))]
    crate::scoped_node_worker_v64::apply_parent_args(&mut command, role, settings)?;

    Ok(command)
}

#[cfg(test)]
#[allow(dead_code)] // Used by path-included integration tests; unused in the library test target.
pub(crate) fn kgw_worker_node_command_args_for_test_v1(
    role: &str,
    settings: &kaspa_gateway_rk_node::NodeSettings,
) -> Result<Vec<String>, String> {
    let normalized_role = role.trim().to_ascii_lowercase();
    let network = settings.network.as_str().to_string();
    let control_path = std::env::temp_dir()
        .join("KaspaGateway")
        .join("startup-control")
        .join("kgw-startup-control-args-test.json");
    let stop_request_path = std::env::temp_dir()
        .join("KaspaGateway")
        .join("stop-control")
        .join("kgw-stop-request-args-test.json");
    let stop_outcome_path = std::env::temp_dir()
        .join("KaspaGateway")
        .join("stop-control")
        .join("kgw-stop-outcome-args-test.json");
    let effective_node_settings_path = std::env::temp_dir()
        .join("KaspaGateway")
        .join("effective-node-settings")
        .join("kgw-effective-node-settings-args-test.json");
    let effective_bridge_settings_path = std::env::temp_dir()
        .join("KaspaGateway")
        .join("effective-bridge-settings")
        .join("kgw-effective-bridge-settings-args-test.json");
    let parent_identity = kgw_process_identity_for_worker_v1(std::process::id())?;
    let mut command = kgw_worker_command(
        &normalized_role,
        &network,
        settings,
        &control_path,
        &stop_request_path,
        &stop_outcome_path,
        &effective_node_settings_path,
        &effective_bridge_settings_path,
        &parent_identity,
    )?;

    if normalized_role == "node" {
        if settings.enable_utxo_index && !kgw_worker_uses_test_command() {
            command.arg("--utxoindex");
        }

        if settings.archival && !kgw_worker_uses_test_command() {
            command.arg("--archival");
        }
    }

    Ok(command
        .get_args()
        .map(|arg| arg.to_string_lossy().to_string())
        .collect())
}

#[cfg(test)]
mod node_worker_mode_roundtrip_tests {
    use super::*;

    #[test]
    fn same_exe_child_launch_carries_exact_node_mode_identity() {
        for kind in [
            "integrated-inproc",
            "integrated-as-daemon",
            "integrated-as-passive-sync",
        ] {
            let settings = kaspa_gateway_rk_node::NodeSettings::from_strings(
                "testnet10".into(),
                kind.into(),
                "disable".into(),
            )
            .expect("supported node mode");
            let args = kgw_worker_node_command_args_for_test_v1("node", &settings)
                .expect("node self-worker args");
            let position = args
                .iter()
                .position(|arg| arg == "--node-mode")
                .expect("mandatory node-mode identity");
            assert_eq!(args.get(position + 1).map(String::as_str), Some(kind));
        }
    }
}

fn kgw_worker_role_from_request(
    runtime_role: Option<&str>,
    settings: &kaspa_gateway_rk_node::NodeSettings,
) -> Result<String, String> {
    if let Some(role) = runtime_role {
        let role = role.trim().to_ascii_lowercase();
        if role == "node" || role == "bridge" {
            return Ok(role);
        }
        return Err("runtimeRole must be node or bridge".to_string());
    }

    if settings.bridge_kind != kaspa_gateway_rk_node::BridgeNodeKind::Disable
        && settings.node_kind == kaspa_gateway_rk_node::KaspadNodeKind::Remote
    {
        return Ok("bridge".to_string());
    }

    Ok("node".to_string())
}

/// Read-only Remote RPC identity probe, not a persistent RPC session.
/// Execute the bounded native network call away from the Tauri UI dispatcher.
#[tauri::command]
pub async fn kgw_probe_remote_rpc_v1(
    network: String,
    endpoint: String,
) -> Result<kaspa_gateway_rk_node::KgwRemoteRpcProbeReceiptV1, String> {
    let network =
        kaspa_gateway_rk_node::KgwNetwork::parse(&network).map_err(|error| error.to_string())?;
    tokio::task::spawn_blocking(move || {
        kaspa_gateway_rk_node::kgw_probe_remote_rpc_once_v1(network, &endpoint)
    })
    .await
    .map_err(|error| format!("Remote RPC probe worker failed: {error}"))?
    .map_err(|error| error.to_string())
}

fn kgw_validate_network_start_policy(
    network: kaspa_gateway_rk_node::KgwNetwork,
    experimental_network_opt_in: Option<bool>,
) -> Result<(), String> {
    if network == kaspa_gateway_rk_node::KgwNetwork::Testnet14 && experimental_network_opt_in != Some(true) {
        return Err("start_blocked=true;start_allowed=false;network=testnet14;block_reason=experimental-network-opt-in-required;message=Enable Testnet 14 explicitly in its network tab.".into());
    }
    if network == kaspa_gateway_rk_node::KgwNetwork::Testnet13
        && experimental_network_opt_in != Some(true)
    {
        return Err(
            "start_blocked=true;start_allowed=false;network=testnet13;block_reason=experimental-network-opt-in-required;message=Testnet 13 is experimental and disabled by default. Enable it explicitly in this network tab before starting."
                .to_string(),
        );
    }

    Ok(())
}

// Any desktop binary compiled with the E2E plugin is ALWAYS isolated.
// A missing opt-in environment variable must never silently permit wildcard
// Stratum/Prometheus bindings in the release-like WebDriver test binary.
fn kgw_bridge_test_loopback_required_v1() -> bool {
    cfg!(feature = "e2e-test")
        || std::env::var("KGW_E2E_REQUIRE_LOOPBACK_BRIDGE")
            .ok()
            .as_deref()
            == Some("1")
}

fn kgw_e2e_loopback_listener_v1(value: &str) -> Result<String, String> {
    let clean = value.trim();
    let port_text = clean.strip_prefix(':').unwrap_or(clean);
    if port_text.bytes().all(|byte| byte.is_ascii_digit()) {
        let port = port_text
            .parse::<u16>()
            .ok()
            .filter(|port| *port >= 1024)
            .ok_or_else(|| "E2E isolated listener requires a nonprivileged port".to_string())?;
        return Ok(format!("127.0.0.1:{port}"));
    }
    let address = clean
        .parse::<std::net::SocketAddr>()
        .map_err(|_| "E2E isolated listener requires an explicit numeric SocketAddr".to_string())?;
    if !address.ip().is_loopback() || address.port() < 1024 {
        return Err("E2E isolated listener must use loopback at a nonprivileged port".to_string());
    }
    Ok(address.to_string())
}

fn kgw_validate_isolated_bridge_e2e_settings_v1(
    settings: &kaspa_gateway_rk_node::NodeSettings,
) -> Result<(), String> {
    let effective = settings.effective_bridge.as_ref().ok_or_else(|| {
        "start_blocked=true;block_reason=bridge-e2e-effective-settings-missing".to_string()
    })?;
    let cpu_only = matches!(
        settings.network,
        kaspa_gateway_rk_node::KgwNetwork::Testnet10 | kaspa_gateway_rk_node::KgwNetwork::Testnet13
    );
    if cpu_only {
        if !effective.instances.is_empty() || !settings.stratum_listen.trim().is_empty() {
            return Err(
                "start_blocked=true;block_reason=bridge-e2e-cpu-only-listener-forbidden"
                    .to_string(),
            );
        }
        return Ok(());
    }

    kaspa_gateway_rk_bridge::validate_isolated_bridge_worker_listeners_v1(
        effective,
        &settings.stratum_listen,
    )
    .map_err(|error| {
        format!(
            "start_blocked=true;block_reason=bridge-e2e-effective-worker-mismatch;error={error}"
        )
    })
}

#[cfg(test)]
mod isolated_bridge_e2e_settings_tests {
    use super::*;

    fn settings_for(network: &str) -> kaspa_gateway_rk_node::NodeSettings {
        kaspa_gateway_rk_node::NodeSettings::from_strings(
            network.to_string(),
            "remote".to_string(),
            "official-external-node".to_string(),
        )
        .expect("valid bridge test settings")
    }

    #[test]
    fn e2e_feature_binary_never_relies_on_an_optional_environment_flag() {
        if cfg!(feature = "e2e-test") {
            assert!(kgw_bridge_test_loopback_required_v1());
            let mut settings = settings_for("mainnet");
            let mut effective = kaspa_gateway_rk_bridge::EffectiveBridgeSettings::for_network(
                kaspa_gateway_rk_bridge::BridgeRuntimeNetwork::Mainnet,
            );
            effective.instances[0].stratum_listen = "0.0.0.0:19566".into();
            effective.instances[0].prometheus_listen = Some("0.0.0.0:2113".into());
            settings.apply_effective_bridge_settings(effective).unwrap();
            assert!(kgw_validate_isolated_bridge_e2e_settings_v1(&settings).is_err());
        }
    }

    #[test]
    fn e2e_loopback_listener_normalizes_port_only_values() {
        assert_eq!(
            kgw_e2e_loopback_listener_v1("5556").unwrap(),
            "127.0.0.1:5556"
        );
        assert_eq!(
            kgw_e2e_loopback_listener_v1(":2113").unwrap(),
            "127.0.0.1:2113"
        );
        assert_eq!(
            kgw_e2e_loopback_listener_v1("127.0.0.1:5556").unwrap(),
            "127.0.0.1:5556"
        );
        assert!(kgw_e2e_loopback_listener_v1("0.0.0.0:5556").is_err());
    }

    #[test]
    fn cpu_only_testnet10_accepts_zero_external_listeners() {
        let mut settings = settings_for("testnet10");
        settings
            .apply_effective_bridge_settings(
                kaspa_gateway_rk_bridge::EffectiveBridgeSettings::for_network(
                    kaspa_gateway_rk_bridge::BridgeRuntimeNetwork::Testnet10,
                ),
            )
            .expect("valid CPU-only effective settings");
        assert!(settings.stratum_listen.is_empty());
        assert!(kgw_validate_isolated_bridge_e2e_settings_v1(&settings).is_ok());
    }

    #[test]
    fn mainnet_requires_explicit_loopback_socket_address() {
        let mut settings = settings_for("mainnet");
        let mut effective = kaspa_gateway_rk_bridge::EffectiveBridgeSettings::for_network(
            kaspa_gateway_rk_bridge::BridgeRuntimeNetwork::Mainnet,
        );
        effective.instances[0].stratum_listen = ":5556".to_string();
        settings
            .apply_effective_bridge_settings(effective)
            .expect("valid general bridge settings");
        assert!(kgw_validate_isolated_bridge_e2e_settings_v1(&settings).is_err());

        let mut effective = kaspa_gateway_rk_bridge::EffectiveBridgeSettings::for_network(
            kaspa_gateway_rk_bridge::BridgeRuntimeNetwork::Mainnet,
        );
        effective.instances[0].stratum_listen = "127.0.0.1:5556".to_string();
        settings
            .apply_effective_bridge_settings(effective)
            .expect("valid loopback bridge settings");
        assert!(kgw_validate_isolated_bridge_e2e_settings_v1(&settings).is_ok());
    }
}

fn kgw_runtime_listener_preflight_v1(
    role: &str,
    settings: &kaspa_gateway_rk_node::NodeSettings,
    bridge_node_mode: &str,
) -> Result<(), String> {
    if role == "bridge" {
        if kgw_bridge_test_loopback_required_v1() || settings.network == kaspa_gateway_rk_node::KgwNetwork::Testnet14 {
            kgw_validate_isolated_bridge_e2e_settings_v1(settings)?;
        } else if settings.network == kaspa_gateway_rk_node::KgwNetwork::Mainnet {
            // Production defaults to loopback. Private/Tailscale ASIC exposure
            // remains disabled until exact client ACL and firewall are qualified.
            let effective = settings.effective_bridge.as_ref().ok_or_else(|| {
                "start_blocked=true;block_reason=bridge-production-effective-settings-missing"
                    .to_string()
            })?;
            kaspa_gateway_rk_bridge::validate_bridge_live_exposure_v1(
                effective,
                &settings.stratum_listen,
                crate::kgw_single_asic_canary::approved_mainnet_single_asic_bind_v1(
                    &settings.stratum_listen,
                ),
            ).map_err(|error|format!(
                "start_blocked=true;block_reason=bridge-production-exposure-not-authorized;error={error}"
            ))?;
        }
    }
    let mut endpoints: Vec<(&str, String)> = Vec::new();
    if role == "node" || (role == "bridge" && bridge_node_mode == "inprocess") {
        endpoints.push(("gRPC", settings.rpc_endpoint.clone()));
        if let Some(endpoint) = &settings.effective_node.rpc_listen_borsh {
            endpoints.push(("Borsh RPC", endpoint.clone()));
        }
        if let Some(endpoint) = &settings.effective_node.rpc_listen_json {
            endpoints.push(("JSON RPC", endpoint.clone()));
        }
        let port = match settings.network {
            kaspa_gateway_rk_node::KgwNetwork::Mainnet => 16111,
            kaspa_gateway_rk_node::KgwNetwork::Testnet10 => 16211,
            kaspa_gateway_rk_node::KgwNetwork::Testnet13 => 16711,
            kaspa_gateway_rk_node::KgwNetwork::Testnet14 => 16811,
        };
        endpoints.push((
            "P2P",
            settings
                .p2p_listen
                .clone()
                .unwrap_or_else(|| format!("0.0.0.0:{port}")),
        ));
    }
    if role == "bridge"
        && let Some(bridge) = &settings.effective_bridge
    {
        for instance in &bridge.instances {
            endpoints.push(("Stratum", instance.stratum_listen.clone()));
            if let Some(endpoint) = &instance.prometheus_listen {
                endpoints.push(("Prometheus", endpoint.clone()));
            }
        }
    }
    let mut reservations = Vec::new();
    for (label, endpoint) in endpoints {
        // The opt-in isolated Bridge E2E mode must never reserve a wildcard or
        // non-loopback listener. The native worker still needs its own guard.
        if role == "bridge"
            && matches!(label, "Stratum" | "Prometheus")
            && kgw_bridge_test_loopback_required_v1()
        {
            let address: std::net::SocketAddr = endpoint.parse().map_err(|_| {
                format!("start_blocked=true;block_reason=bridge-e2e-listener-not-numeric-loopback;listener={label}")
            })?;
            if !address.ip().is_loopback() || address.port() < 1024 {
                return Err(format!(
                    "start_blocked=true;block_reason=bridge-e2e-listener-not-loopback;listener={label}"
                ));
            }
        }
        let endpoint = if endpoint.starts_with(':') {
            format!("0.0.0.0{endpoint}")
        } else {
            endpoint
        };
        let listener = std::net::TcpListener::bind(&endpoint).map_err(|error| format!(
            "start_blocked=true;block_reason=listener-unavailable;network={};runtime_role={role};listener={label};endpoint={endpoint};error={error};message=Choose nonconflicting listener endpoints or stop the owner using this port. TN10 and TN13 share the official default RPC ports.",
            settings.network.as_str()
        ))?;
        reservations.push(listener);
    }
    // Native runtime binding/readiness remains authoritative after this early check.
    drop(reservations);
    Ok(())
}

#[cfg(all(windows, feature="v72-native-route",not(test)))]
#[path="native_v72.rs"] mod native_v72;
fn kgw_worker_start(
    role: &str,
    settings: &kaspa_gateway_rk_node::NodeSettings,
    bridge_instance_id: Option<String>,
    bridge_config_path: Option<String>,
    independent_control: bool,
) -> Result<String, String> {
#[cfg(all(windows, feature="v72-native-route",not(test)))]
let _transition=native_v72::TRANSITION.lock().map_err(|_|"native transition failed")?;
#[cfg(all(windows, feature="v72-native-route",not(test)))]
if let Some(line)=native_v72::start(role,settings)?{return Ok(line)}

    let network = settings.network.as_str().to_string();
    let role = role.trim().to_ascii_lowercase();
    let key = kgw_worker_key(&role, &network);
    // Approved existing stores cannot be opened while an external kaspad owner exists.
    #[cfg(windows)]
    if (role=="node" || settings.bridge_kind==kaspa_gateway_rk_node::BridgeNodeKind::OfficialInProcessNode) && kgw_existing_node_selection_v49(&network)?.is_some(){
        let system=System::new_all();
        if system.processes().values().any(|p|p.name().to_string_lossy().eq_ignore_ascii_case("kaspad.exe")){
            return Err("External kaspad process exists; stop it gracefully before adopting its existing store".into());
        }
    }
    let bridge_node_mode =
        if settings.bridge_kind == kaspa_gateway_rk_node::BridgeNodeKind::OfficialInProcessNode {
            "inprocess"
        } else {
            "external"
        };
    let trace_node_mode = kgw_worker_node_mode_for_trace_v1(&role, bridge_node_mode);
    // Listener selection is management metadata only. Upstream Bridge logging
    // is process-wide and offers no structural record-to-listener attribution.
    let _ = bridge_instance_id;
    let has_bridge_config_path = bridge_config_path
        .as_deref()
        .map(str::trim)
        .is_some_and(|value| !value.is_empty());
    let mut reconciliation_evidence = Vec::new();
    if let Some(evidence) =
        kgw_runtime_owner_reconcile_stale_lease_v1(&role, &network, &settings.app_dir_name)?
    {
        reconciliation_evidence.push(evidence);
    }
    if role == "bridge" && bridge_node_mode == "inprocess" {
        if let Some(evidence) =
            kgw_runtime_owner_reconcile_stale_lease_v1("node", &network, &settings.app_dir_name)?
        {
            reconciliation_evidence.push(evidence);
        }
    } else if role == "node" {
        let bridge_lease_path = kgw_runtime_owner_lease_path_v1("bridge", &network);
        if bridge_lease_path.is_file()
            && kgw_runtime_owner_read_lease_v1(&bridge_lease_path)
                .is_ok_and(|lease| lease.node_mode == "inprocess")
            && let Some(evidence) = kgw_runtime_owner_reconcile_stale_lease_v1(
                "bridge",
                &network,
                &settings.app_dir_name,
            )?
        {
            reconciliation_evidence.push(evidence);
        }
    }

    kgw_start_trace_emit_v1(
        "native",
        "native.runtime_owner_check_started",
        &network,
        "start",
        "checking",
        Some(&format!(
            "{{\"runtimeRole\":\"{}\",\"nodeMode\":\"{}\"}}",
            role, trace_node_mode
        )),
    );

    let mut workers = kgw_parallel_self_workers()
        .lock()
        .map_err(|_| "parallel self-worker lock failed".to_string())?;

    if role == "bridge" && bridge_node_mode == "inprocess" {
        let node_key = kgw_worker_key("node", &network);
        let mut remove_stale_node = false;

        if let Some(existing) = workers.get_mut(&node_key) {
            let running = existing
                .child
                .try_wait()
                .map_err(|error| error.to_string())?
                .is_none();

            if running {
                kgw_start_trace_emit_v1(
                    "native",
                    "native.runtime_owner_checked",
                    &network,
                    "start",
                    "blocked",
                    Some(&format!(
                        "{{\"runtimeRole\":\"bridge\",\"blockReason\":\"node-tab-owner-running\",\"existingPid\":{}}}",
                        existing.child.id()
                    )),
                );
                return Err(format!(
                    "start_blocked=true;start_allowed=false;runtime_role=bridge;network={};node_mode=inprocess;block_reason=node-tab-owner-running;message=Cannot start bridge in-process because the same-network node is already running. Stop the node first or use external bridge mode.;node_pid={};appdir={}",
                    network,
                    existing.child.id(),
                    existing.appdir
                ));
            }

            let _ = existing.child.wait();
            remove_stale_node = true;
        }

        if remove_stale_node && let Some(mut stale) = workers.remove(&node_key) {
            kgw_worker_finalize_ownership_v1(&mut stale);
        }
    }

    if role == "node" {
        let bridge_key = kgw_worker_key("bridge", &network);
        let mut remove_stale_bridge = false;

        if let Some(existing) = workers.get_mut(&bridge_key) {
            let running = existing
                .child
                .try_wait()
                .map_err(|error| error.to_string())?
                .is_none();

            if running && existing.node_mode == "inprocess" {
                kgw_start_trace_emit_v1(
                    "native",
                    "native.runtime_owner_checked",
                    &network,
                    "start",
                    "blocked",
                    Some(&format!(
                        "{{\"runtimeRole\":\"node\",\"blockReason\":\"bridge-inprocess-owner-running\",\"existingPid\":{}}}",
                        existing.child.id()
                    )),
                );
                return Err(format!(
                    "start_blocked=true;start_allowed=false;runtime_role=node;network={};node_mode=inprocess;block_reason=bridge-inprocess-owner-running;message=Cannot start node because bridge in-process owns this network. Stop the bridge first.;bridge_pid={};appdir={}",
                    network,
                    existing.child.id(),
                    existing.appdir
                ));
            }

            if !running {
                let _ = existing.child.wait();
                remove_stale_bridge = true;
            }
        }

        if remove_stale_bridge && let Some(mut stale) = workers.remove(&bridge_key) {
            kgw_worker_finalize_ownership_v1(&mut stale);
        }
    }

    if let Some(existing) = workers.get_mut(&key) {
        if existing
            .child
            .try_wait()
            .map_err(|error| error.to_string())?
            .is_none()
        {
            kgw_start_trace_emit_v1(
                "native",
                "native.runtime_owner_checked",
                &network,
                "start",
                "blocked",
                Some(&format!(
                    "{{\"runtimeRole\":\"{}\",\"blockReason\":\"duplicate-owner\",\"existingPid\":{},\"nodeMode\":\"{}\"}}",
                    existing.role,
                    existing.child.id(),
                    existing.node_mode
                )),
            );
            return Err(format!(
                "start_blocked=true;start_allowed=false;block_reason=duplicate-owner;runtime_role={};network={};pid={};appdir={};node_mode={};readiness=READY;readiness_evidence={};message=Process owner already exists for this network and role.",
                existing.role,
                existing.network,
                existing.child.id(),
                existing.appdir,
                existing.node_mode,
                existing.readiness_evidence
            ));
        }

        let _ = existing.child.wait();
        if let Some(mut stale) = workers.remove(&key) {
            kgw_worker_finalize_ownership_v1(&mut stale);
        }
    }

    // Serialize the entire cooperating worker-start transaction across Windows processes.
    // Nonblocking: never wait for another startup while holding the local registry.
    #[cfg(windows)]
    let _startup_reservation = crate::memory_pressure::reserve_startup()
        .map_err(|e|format!("start_blocked=true;start_allowed=false;block_reason=startup-reservation;message={e}"))?;
    // Fresh OS counters only. Hold new starts, never existing runtime or stop requests.
    #[cfg(windows)]
    let memory_workload = if role == "node" || bridge_node_mode == "inprocess" || settings.bridge_internal_cpu_miner {
        crate::memory_pressure::Workload::Heavy
    } else { crate::memory_pressure::Workload::Light };
    #[cfg(windows)]
    crate::memory_pressure::admit_now(memory_workload).map_err(|e|format!("start_blocked=true;start_allowed=false;block_reason=memory-pressure;message={e}"))?;
    kgw_runtime_listener_preflight_v1(&role, settings, bridge_node_mode)?;

    kgw_start_trace_emit_v1(
        "native",
        "native.runtime_owner_checked",
        &network,
        "start",
        "available",
        Some(&format!(
            "{{\"runtimeRole\":\"{}\",\"nodeMode\":\"{}\"}}",
            role, trace_node_mode
        )),
    );
    kgw_runtime_clear_terminal_diagnostic_v1(&role, &network);

    let startup_control_path = kgw_worker_startup_control_path_v1(&role, &network);
    let (stop_request_path, stop_outcome_path) = kgw_worker_stop_control_paths_v1(&role, &network);
    let effective_node_settings_path = kgw_worker_effective_node_settings_path_v1(&role, &network);
    let effective_bridge_settings_path =
        kgw_worker_effective_bridge_settings_path_v1(&role, &network);
    let lease_path = kgw_runtime_owner_lease_path_v1(&role, &network);
    let parent_identity = kgw_process_identity_for_worker_v1(std::process::id())?;
    let starting_lease = KgwRuntimeOwnerLeaseV1 {
        version: KGW_RUNTIME_OWNER_LEASE_VERSION_V1,
        runtime_role: role.clone(),
        network: network.clone(),
        appdir: settings.app_dir_name.clone(),
        node_mode: if role == "bridge" {
            bridge_node_mode.to_string()
        } else {
            trace_node_mode.clone()
        },
        parent_pid: parent_identity.pid,
        parent_start_time: parent_identity.start_time,
        parent_executable: parent_identity.executable.clone(),
        published_ms: kgw_worker_now_ms(),
    };
    kgw_runtime_owner_reserve_lease_v1(&lease_path, &starting_lease)?;
    let mut lease_guard = KgwRuntimeOwnerReservationGuardV1::new(lease_path.clone());
    kgw_worker_control_directory_v1(&startup_control_path)?;
    kgw_worker_remove_startup_control_v1(&startup_control_path);
    kgw_worker_control_directory_v1(&stop_request_path)?;
    for path in [&stop_request_path, &stop_outcome_path] {
        let _ = std::fs::remove_file(path);
    }
    kgw_worker_control_directory_v1(&effective_node_settings_path)?;
    let _ = std::fs::remove_file(&effective_node_settings_path);
    if role == "node" || bridge_node_mode == "inprocess" {
        kgw_worker_atomic_write_json_v1(&effective_node_settings_path, &settings.effective_node)?;
    }
    kgw_worker_control_directory_v1(&effective_bridge_settings_path)?;
    let _ = std::fs::remove_file(&effective_bridge_settings_path);
    if role == "bridge" {
        let effective_bridge = settings.effective_bridge.as_ref().ok_or_else(|| {
            "effective Bridge settings are required for the official Bridge runtime".to_string()
        })?;
        kgw_worker_atomic_write_json_v1(&effective_bridge_settings_path, effective_bridge)?;
    }
    struct EffectiveNodeSettingsFileGuard(std::path::PathBuf);
    impl Drop for EffectiveNodeSettingsFileGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let effective_settings_guard =
        EffectiveNodeSettingsFileGuard(effective_node_settings_path.clone());
    let effective_bridge_settings_guard =
        EffectiveNodeSettingsFileGuard(effective_bridge_settings_path.clone());
    let mut command = kgw_worker_command(
        &role,
        &network,
        settings,
        &startup_control_path,
        &stop_request_path,
        &stop_outcome_path,
        &effective_node_settings_path,
        &effective_bridge_settings_path,
        &parent_identity,
    )?;

    if role == "bridge" {
        // KGW_BRIDGE_NORMAL_LOG_DEFAULT_R130
        // Normal bridge runs must not default to verbose protocol DEBUG logs.
        // Developers can still opt in explicitly by setting RUST_LOG before launch.
        let bridge_rust_log = std::env::var("RUST_LOG").unwrap_or_else(|_| "info".to_string());
        command.env("RUST_LOG", bridge_rust_log);
    }

    let test_command = kgw_worker_uses_test_command();
    if independent_control && (test_command || role != "bridge" || network != "testnet10" || bridge_node_mode != "external" || settings.bridge_internal_cpu_miner || !cfg!(all(windows, feature="official-kaspa-runtime-mainline", feature="rkstratum_cpu_miner"))) {
        return Err("Independent control requires explicit native Testnet10 external bridge, no legacy mining".into());
    }
    #[cfg(windows)]
    let independent_server = if independent_control {
        let server = kaspa_gateway_rk_bridge::independent_miner_winpipe::PipeServer::new().map_err(|e| format!("private control pipe: {e}"))?;
        let address = settings.bridge_internal_cpu_miner_address.as_deref().ok_or("Explicit Testnet10 reward address required")?;
        command.arg("--independent-miner-epoch").arg(server.epoch().to_string());
        command.arg("--internal-cpu-miner-address").arg(address);
        Some(server)
    } else { None };

    // Only the explicitly opted-in local independent worker may emit miner records.
    command.env_remove("KGW_LOCAL_MINER_RAW_EPOCH");
    #[cfg(windows)]
    let miner_raw_epoch=independent_server.as_ref().map(|s|s.epoch().to_string());
    #[cfg(not(windows))]
    let miner_raw_epoch:Option<String>=None;
    if let Some(epoch)=miner_raw_epoch.as_deref(){command.env("KGW_LOCAL_MINER_RAW_EPOCH",epoch);}

    if role == "node" {
        if settings.enable_utxo_index && !test_command {
            command.arg("--utxoindex");
        }

        if settings.archival && !test_command {
            command.arg("--archival");
        }
    } else if !test_command {
        command.arg("--stratum").arg(&settings.stratum_listen);
        command.arg("--node-mode").arg(bridge_node_mode);

        if bridge_node_mode == "inprocess" {
            if settings.enable_utxo_index {
                command.arg("--utxoindex");
            }

            if settings.archival {
                command.arg("--archival");
            }
        }

        if settings.bridge_internal_cpu_miner {
            command.arg("--internal-cpu-miner");
            if let Some(backend) = &settings.bridge_internal_miner_backend { command.arg("--internal-miner-backend").arg(backend); }

            if let Some(address) = &settings.bridge_internal_cpu_miner_address {
                command.arg("--internal-cpu-miner-address").arg(address);
            }

            if let Some(threads) = settings.bridge_internal_cpu_miner_threads {
                command
                    .arg("--internal-cpu-miner-threads")
                    .arg(threads.to_string());
            }

            if let Some(throttle_ms) = settings.bridge_internal_cpu_miner_throttle_ms {
                command
                    .arg("--internal-cpu-miner-throttle-ms")
                    .arg(throttle_ms.to_string());
            }

            if let Some(template_poll_ms) = settings.bridge_internal_cpu_miner_template_poll_ms {
                command
                    .arg("--internal-cpu-miner-template-poll-ms")
                    .arg(template_poll_ms.to_string());
            }
        }
    }

    let spawn_plan_details = kgw_worker_spawn_plan_details_v1(
        &role,
        &network,
        &trace_node_mode,
        settings,
        &command,
        test_command,
        has_bridge_config_path,
    );

    kgw_start_trace_emit_v1(
        "native",
        "native.spawn_plan_created",
        &network,
        "start",
        "ok",
        Some(&spawn_plan_details),
    );

    kgw_start_trace_emit_v1(
        "native",
        "native.spawn_attempted",
        &network,
        "start",
        "attempting",
        Some(&format!(
            "{{\"runtimeRole\":\"{}\",\"nodeMode\":\"{}\"}}",
            role, trace_node_mode
        )),
    );

    // Raw buffers are registered immediately before spawn and retained
    // independently of live child ownership. Genuine official output emitted
    // before startup failure or process exit remains queryable through logs IPC.
    let logs = kgw_worker_replace_raw_log_buffer_v1(&role, &network)?;
    // Recheck immediately before launching the owned worker; no cached UI data.
    #[cfg(windows)]
    crate::memory_pressure::admit_now(memory_workload).map_err(|e|format!("start_blocked=true;start_allowed=false;block_reason=memory-pressure;message={e}"))?;
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            kgw_start_trace_emit_v1(
                "native",
                "native.spawn_failed",
                &network,
                "start",
                "error",
                Some(&format!(
                    "{{\"runtimeRole\":\"{}\",\"errorKind\":\"{:?}\"}}",
                    role,
                    error.kind()
                )),
            );
            return Err(format!(
                "spawn_failed=true;runtime_role={};network={};source=self-worker;error={}",
                role, network, error
            ));
        }
    };
    let pid = child.id();
    if role=="bridge"{local_miner_raw_logs::reset(&network,pid,miner_raw_epoch.as_deref());}

    // Attach output readers immediately after spawn. An intentionally short-lived
    // self-worker can terminate before Windows exposes stable executable metadata;
    // retaining the pipes first preserves complete official stdout/stderr for the
    // terminal early-exit classification without weakening live-owner identity.
    let mut reader_handles = Vec::with_capacity(2);
    let observation = Arc::new(KgwOwnedObservationV1::new(&role, &network, pid));
    if let Some(stdout) = child.stdout.take() {
        reader_handles.push(kgw_worker_spawn_reader(
            role.clone(),
            network.clone(),
            None,
            "stdout".to_string(),
            pid,
            stdout,
            Arc::clone(&logs),
            Arc::clone(&observation),
        ));
        kgw_start_trace_emit_v1(
            "native",
            "native.stdout_reader_attached",
            &network,
            "start",
            "attached",
            Some(&format!("{{\"runtimeRole\":\"{}\",\"pid\":{}}}", role, pid)),
        );
    } else {
        kgw_start_trace_emit_v1(
            "native",
            "native.stdout_reader_attached",
            &network,
            "start",
            "missing",
            Some(&format!("{{\"runtimeRole\":\"{}\",\"pid\":{}}}", role, pid)),
        );
    }

    if let Some(stderr) = child.stderr.take() {
        reader_handles.push(kgw_worker_spawn_reader(
            role.clone(),
            network.clone(),
            None,
            "stderr".to_string(),
            pid,
            stderr,
            Arc::clone(&logs),
            Arc::clone(&observation),
        ));
        kgw_start_trace_emit_v1(
            "native",
            "native.stderr_reader_attached",
            &network,
            "start",
            "attached",
            Some(&format!("{{\"runtimeRole\":\"{}\",\"pid\":{}}}", role, pid)),
        );
    } else {
        kgw_start_trace_emit_v1(
            "native",
            "native.stderr_reader_attached",
            &network,
            "start",
            "missing",
            Some(&format!("{{\"runtimeRole\":\"{}\",\"pid\":{}}}", role, pid)),
        );
    }

    let identity_deadline = std::time::Instant::now() + std::time::Duration::from_millis(250);
    let worker_identity = loop {
        match kgw_process_identity_for_worker_v1(pid) {
            Ok(identity) => break identity,
            Err(identity_error) => match child.try_wait() {
                Ok(Some(exit_status)) => {
                    kgw_worker_join_readers_v1(reader_handles);
                    kgw_worker_remove_startup_control_v1(&startup_control_path);
                    let captured = logs
                        .lock()
                        .map(|guard| {
                            guard
                                .iter()
                                .map(|entry| kgw_worker_safe_child_line_v1(&entry.raw_text))
                                .collect::<Vec<_>>()
                                .join(" | ")
                        })
                        .unwrap_or_else(|_| "worker log lock failed".to_string());
                    let exit_code = exit_status
                        .code()
                        .map_or_else(|| "unknown".to_string(), |code| code.to_string());
                    return Err(format!(
                        "self-worker exited before role readiness;role={role};network={network};status={exit_status};exit_code={exit_code};logs={captured}"
                    ));
                }
                Ok(None) if std::time::Instant::now() < identity_deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                Ok(None) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    kgw_worker_join_readers_v1(reader_handles);
                    return Err(format!(
                        "spawn_failed=true;runtime_role={role};network={network};source=self-worker;error=exact child identity unavailable after bounded retry: {identity_error}"
                    ));
                }
                Err(wait_error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    kgw_worker_join_readers_v1(reader_handles);
                    return Err(format!(
                        "spawn_failed=true;runtime_role={role};network={network};source=self-worker;error=exact child identity unavailable after spawn: {identity_error};wait_error={wait_error}"
                    ));
                }
            },
        }
    };
    if worker_identity.executable != parent_identity.executable {
        let _ = child.kill();
        let _ = child.wait();
        kgw_worker_join_readers_v1(reader_handles);
        return Err(format!(
            "spawn_failed=true;runtime_role={role};network={network};source=self-worker;error=same-executable identity mismatch;parent_executable={};worker_executable={}",
            parent_identity.executable, worker_identity.executable
        ));
    }
    kgw_start_trace_emit_v1(
        "native",
        "native.spawn_succeeded",
        &network,
        "start",
        "ok",
        Some(&format!(
            "{{\"runtimeRole\":\"{}\",\"nodeMode\":\"{}\",\"pid\":{}}}",
            role, trace_node_mode, pid
        )),
    );

    kgw_start_trace_emit_v1(
        "native",
        "native.child_pid_recorded",
        &network,
        "start",
        "ok",
        Some(&format!(
            "{{\"runtimeRole\":\"{}\",\"nodeMode\":\"{}\",\"pid\":{}}}",
            role, trace_node_mode, pid
        )),
    );

    // Publish exact durable ownership only after both native output readers are
    // attached, but before waiting for READY. This covers the complete startup
    // window without delaying collection of early child stderr/stdout.
    let lease_worker_path = match kgw_runtime_owner_update_spawned_lease_v1(
        &lease_path,
        &parent_identity,
        &worker_identity,
    ) {
        Ok(path) => path,
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            kgw_worker_join_readers_v1(reader_handles);
            return Err(format!(
                "runtime owner lease publish failed;role={role};network={network};pid={pid};error={error}"
            ));
        }
    };
    lease_guard.set_worker_path(lease_worker_path.clone());
    #[cfg(windows)]
    let independent_pipe = match independent_server {
        Some(server) => match server.accept(pid, std::time::Duration::from_secs(5)) {
            Ok(pipe) => Some(Arc::new(pipe)),
            Err(error) => {
                // This opt-in path is external-only; no owned node/database is killed.
                let _ = child.kill(); let _ = child.wait();
                kgw_worker_join_readers_v1(reader_handles);
                kgw_worker_remove_startup_control_v1(&startup_control_path);
                return Err(format!("private bridge pipe identity/connection failed: {error}"));
            }
        },
        None => None,
    };

    let readiness_evidence = match kgw_worker_wait_for_startup_attestation_v1(
        &mut child,
        &startup_control_path,
        &role,
        &network,
        &logs,
    ) {
        Ok(evidence) => evidence,
        Err(error) => {
            if child.try_wait().ok().flatten().is_none() {
                let _ = child.kill();
                let _ = child.wait();
            }
            kgw_worker_join_readers_v1(reader_handles);
            kgw_worker_remove_startup_control_v1(&startup_control_path);
            kgw_start_trace_emit_v1(
                "native",
                "native.startup_response_returned",
                &network,
                "start",
                "error",
                Some(&format!(
                    "{{\"runtimeRole\":\"{}\",\"nodeMode\":\"{}\",\"pid\":{},\"reason\":\"role-startup-attestation-failed\",\"error\":\"{}\"}}",
                    role,
                    trace_node_mode,
                    pid,
                    kgw_start_trace_json_escape_v1(&error)
                )),
            );
            return Err(error);
        }
    };

    if let Some(exit_status) = child.try_wait().map_err(|error| error.to_string())? {
        kgw_worker_join_readers_v1(reader_handles);
        kgw_start_trace_emit_v1(
            "native",
            "native.startup_response_returned",
            &network,
            "start",
            "error",
            Some(&format!(
                "{{\"runtimeRole\":\"{}\",\"nodeMode\":\"{}\",\"pid\":{},\"reason\":\"self-worker-exited-during-startup\",\"status\":\"{}\"}}",
                role, trace_node_mode, pid, exit_status
            )),
        );
        let captured = logs
            .lock()
            .map(|guard| {
                guard
                    .iter()
                    .map(|entry| kgw_worker_safe_child_line_v1(&entry.raw_text))
                    .collect::<Vec<_>>()
                    .join(" | ")
            })
            .unwrap_or_else(|_| "worker log lock failed".to_string());

        // `ExitStatus` display text differs by platform. Keep it for diagnostics,
        // but expose a stable numeric field for callers and cross-platform tests.
        let exit_code = exit_status
            .code()
            .map_or_else(|| "unknown".to_string(), |code| code.to_string());

        return Err(format!(
            "self-worker exited during startup;role={};network={};pid={};status={};exit_code={};logs={}",
            role, network, pid, exit_status, exit_code, captured
        ));
    }

    let stored_node_mode = if role == "bridge" {
        bridge_node_mode.to_string()
    } else {
        trace_node_mode.clone()
    };

    let (independent_owner, independent_owner_error) =
        kgw_readonly_owner_binding_v2(&role, &network, pid, worker_identity.start_time);

    lease_guard.disarm();
    drop(effective_settings_guard);
    drop(effective_bridge_settings_guard);

    workers.insert(
        key,
        KgwParallelSelfWorker {
            role: role.clone(),
            network: network.clone(),
            appdir: settings.app_dir_name.clone(),
            node_mode: stored_node_mode.clone(),
            // The node facade runs the integrated core inside its self-worker.
            node_kind: settings.node_kind.as_str().to_string(),
            bridge_kind: settings.bridge_kind.as_str().to_string(),
            child,
            spawned_pid: pid,
            worker_start_time: worker_identity.start_time,
            worker_executable: worker_identity.executable.clone(),
            parent_pid: parent_identity.pid,
            parent_start_time: parent_identity.start_time,
            parent_executable: parent_identity.executable.clone(),
            rpc_endpoint: settings.rpc_endpoint.clone(),
            p2p_listen: settings.p2p_listen.clone(),
            stratum_listen: settings.stratum_listen.clone(),
            stop_request_path,
            stop_outcome_path,
            reader_handles,
            observation,
            independent_owner,
            independent_owner_error,
            #[cfg(windows)]
            independent_pipe,
            _raw_logs: logs,
            started_ms: kgw_worker_now_ms(),
            exit_logged: false,
            readiness_evidence: readiness_evidence.clone(),
            #[cfg(windows)]
            operator_restore_settings: (!test_command && !settings.bridge_internal_cpu_miner && !has_bridge_config_path &&
                (!independent_control || (crate::startup_login_activation::is_desktop() && role=="bridge" && network=="testnet10" && bridge_node_mode=="external")))
                .then(||{
                    // Session restore stores only the RPC bridge. Never persist a miner control session.
                    let mut profile=settings.clone();
                    profile.bridge_internal_cpu_miner_address=None;
                    profile.bridge_internal_cpu_miner_threads=None;
                    profile.bridge_internal_cpu_miner_throttle_ms=None;
                    profile.bridge_internal_cpu_miner_template_poll_ms=None;
                    profile
                }),
            terminal_error: None,
            lease_path,
            lease_worker_path,
        },
    );

    Ok(format!(
        "parallel-owned-self-worker started;role={};network={};pid={};owner=self-worker;runtime_state=running;readiness=READY;readiness_evidence={};same_exe=true;external_kaspad_exe=false;uses_kaspa_libraries=true;appdir={};rpc={};stratum={};node_mode={};same_db_path=true;exclusive_node_owner_per_network=true;parent_bound=true;reconciliation={}",
        role,
        network,
        pid,
        readiness_evidence,
        settings.app_dir_name,
        settings.rpc_endpoint,
        settings.stratum_listen,
        stored_node_mode,
        if reconciliation_evidence.is_empty() {
            "none".to_string()
        } else {
            reconciliation_evidence.join("|")
        }
    ))
}

#[cfg(test)]
#[allow(dead_code)] // Used by path-included integration tests.
pub(crate) fn kgw_raw_process_log_buffer_count_for_test_v1() -> usize {
    kgw_raw_process_log_buffers_v1()
        .lock()
        .map(|buffers| buffers.len())
        .unwrap_or_default()
}

fn kgw_worker_stop(network: &str, runtime_role: Option<&str>) -> Result<Option<String>, String> {
#[cfg(all(windows, feature="v72-native-route",not(test)))]
if let Some(line)=native_v72::stop(Some(network),runtime_role)?{return Ok(Some(line))}

    let mut workers = kgw_parallel_self_workers()
        .lock()
        .map_err(|_| "parallel self-worker lock failed".to_string())?;

    let wanted_role = runtime_role.map(|role| role.trim().to_ascii_lowercase());
    let wanted_network = network.trim().to_ascii_lowercase();

    let mut keys = workers
        .iter()
        .filter_map(|(key, worker)| {
            let role_match = wanted_role
                .as_ref()
                .map(|role| role == &worker.role)
                .unwrap_or(true);

            if worker.network == wanted_network && role_match {
                Some(key.clone())
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    keys.sort_by_key(|key| {
        workers
            .get(key)
            .map(|worker| if worker.role == "bridge" { 0 } else { 1 })
            .unwrap_or(2)
    });

    if keys.is_empty() {
        return Ok(None);
    }

    let _stopping_guard = kgw_mark_workers_stopping_v1(&workers, &keys)?;
    let mut lines = Vec::new();

    for key in keys {
        let worker = workers
            .get_mut(&key)
            .ok_or_else(|| format!("parallel self-worker disappeared during Stop;key={key}"))?;
        let result = kgw_worker_stop_one_v1(worker);
        let terminal = worker
            .child
            .try_wait()
            .map_err(|error| format!("verify stopped child failed;key={key};error={error}"))?
            .is_some();

        match result {
            Ok(result) if terminal => {
                let reader_handles = std::mem::take(&mut worker.reader_handles);
                kgw_worker_join_readers_v1(reader_handles);
                let mut worker = workers
                    .remove(&key)
                    .ok_or_else(|| format!("remove terminal self-worker failed;key={key}"))?;
                kgw_worker_finalize_ownership_v1(&mut worker);
                let stop_failed = result.stop_failed;
                lines.push(result.line);
                if stop_failed {
                    break;
                }
            }
            Ok(result) => {
                return Err(format!(
                    "stop failed;role={};network={};pid={};graceful={};forced={};reason=worker remained alive after terminal Stop path",
                    worker.role, worker.network, worker.spawned_pid, result.graceful, result.forced
                ));
            }
            Err(error) => return Err(error),
        }
    }

    Ok(Some(lines.join("\n")))
}

// Native CloseRequested can use the platform's ordinary close path when
// no application-owned node/bridge workers exist. Never inspect or stop an
// independently running kaspad process.
#[cfg(windows)]
pub(crate) fn kgw_owned_memory_snapshot_v1() -> serde_json::Value {
    use crate::owner_memory::{self, Counters};
    fn row(role: &str, network: &str, pid: u32, counters: Result<Counters, &'static str>) -> serde_json::Value {
        match counters {
            Ok(c) => serde_json::json!({"role":role,"network":network,"pid":pid,
                "status":"available","working_set_bytes":c.working_set_bytes,
                "private_bytes":c.private_bytes,"peak_working_set_bytes":c.peak_working_set_bytes}),
            Err(reason) => serde_json::json!({"role":role,"network":network,"pid":pid,
                "status":"unavailable","reason":reason}),
        }
    }
    let mut rows = vec![row("desktop", "", std::process::id(), owner_memory::desktop())];
    let registry = match kgw_parallel_self_workers().try_lock() {
        Ok(workers) if workers.len() <= kaspa_gateway_rk_bridge::network_profiles::NETWORKS.len() * 2 => {
            let mut ordered: Vec<_> = workers.values().collect();
            ordered.sort_by(|a,b| (&a.role,&a.network).cmp(&(&b.role,&b.network)));
            for worker in ordered {
                if !matches!(worker.role.as_str(), "node" | "bridge")
                    || !matches!(worker.network.as_str(), "mainnet" | "testnet10" | "testnet13" | "testnet14") {
                    return serde_json::json!({"version":1,"scope":"desktop_and_registry_owned_workers",
                        "registry":"unavailable","rows":[rows.remove(0)]});
                }
                rows.push(row(&worker.role,&worker.network,worker.spawned_pid,
                    owner_memory::owned_child(&worker.child,worker.spawned_pid)));
            }
            "available"
        }
        Ok(_) => "unavailable",
        Err(std::sync::TryLockError::WouldBlock) => "busy",
        Err(std::sync::TryLockError::Poisoned(_)) => "unavailable",
    };
    serde_json::json!({"version":1,"scope":"desktop_and_registry_owned_workers","registry":registry,"rows":rows})
}

pub fn kgw_has_owned_parallel_runtime_workers_v1() -> Result<bool, String> {
#[cfg(all(windows, feature="v72-native-route",not(test)))]
if native_v72::active()?{return Ok(true)}

    let workers = kgw_parallel_self_workers()
        .try_lock()
        .map_err(|_| "owned self-worker registry busy; native close remains guarded".to_string())?;
    Ok(!workers.is_empty())
}

// Keep bounded child waits off the native window thread.
#[tauri::command(async)]
pub fn kgw_shutdown_all_runtime_workers_v1() -> Result<String, String> {
#[cfg(all(windows, feature="v72-native-route",not(test)))]
let native_stopped = native_v72::stop(None,None)?;

    let mut workers = kgw_parallel_self_workers()
        .lock()
        .map_err(|_| "parallel self-worker lock failed".to_string())?;

    let mut keys = workers.keys().cloned().collect::<Vec<_>>();
    keys.sort_by_key(|key| {
        workers
            .get(key)
            .map(|worker| if worker.role == "bridge" { 0 } else { 1 })
            .unwrap_or(2)
    });

    if keys.is_empty() {
        #[cfg(all(windows, feature="v72-native-route",not(test)))]
        if let Some(line) = native_stopped { return Ok(line); }
        return Ok("parallel-owned-self-worker shutdown-all;stopped=0".to_string());
    }

    let _stopping_guard = kgw_mark_workers_stopping_v1(&workers, &keys)?;
    let mut stopped = Vec::new();

    // Keep the registry lock and ownership leases until every child has exited.
    // Quiesce bridges first. Each network in a phase gets its own STOP immediately.
    for bridge_phase in [true,false] {
        let mut results=std::thread::scope(|scope|{
            let mut jobs=Vec::new();
            for (key,worker) in workers.iter_mut(){
                if (worker.role=="bridge")==bridge_phase {
                    jobs.push((key.clone(),scope.spawn(move || kgw_worker_stop_one_v1(worker))));
                }
            }
            jobs.into_iter().map(|(key,job)|{
                let result=job.join().unwrap_or_else(|_|Err("graceful shutdown thread failed".to_owned()));
                (key,result)
            }).collect::<std::collections::HashMap<_,_>>()
        });
        for key in keys.iter().filter(|key|results.contains_key(*key)).cloned().collect::<Vec<_>>() {
        let result = {
            let worker = workers.get_mut(&key).ok_or_else(|| {
                format!("parallel self-worker disappeared during shutdown-all;key={key}")
            })?;
            match results.remove(&key).ok_or_else(||format!("missing stop outcome for {key}"))? {
                Ok(result) => result,
                Err(error) => {
                    stopped.push(format!(
                        "parallel-owned-self-worker shutdown-all FAILED;role={};network={};pid={};error={}",
                        worker.role,
                        worker.network,
                        worker.spawned_pid,
                        kgw_worker_stop_field_v1(&error)
                    ));
                    let terminal = worker
                        .child
                        .try_wait()
                        .map_err(|wait_error| {
                            format!(
                                "verify failed shutdown-all child failed;key={key};error={wait_error}"
                            )
                        })?
                        .is_some();
                    if terminal {
                        let reader_handles = std::mem::take(&mut worker.reader_handles);
                        kgw_worker_join_readers_v1(reader_handles);
                        let mut terminal_worker = workers.remove(&key).ok_or_else(|| {
                            format!("remove failed terminal shutdown-all worker failed;key={key}")
                        })?;
                        kgw_worker_finalize_ownership_v1(&mut terminal_worker);
                    } else {
                        return Err(stopped.join("\n"));
                    }
                    continue;
                }
            }
        };

        let terminal = workers
            .get_mut(&key)
            .ok_or_else(|| {
                format!("parallel self-worker disappeared during shutdown-all;key={key}")
            })?
            .child
            .try_wait()
            .map_err(|error| format!("verify shutdown-all child failed;key={key};error={error}"))?
            .is_some();
        if !terminal {
            let worker = workers.get(&key).ok_or_else(|| {
                format!("parallel self-worker disappeared during shutdown-all;key={key}")
            })?;
            stopped.push(format!(
                "parallel-owned-self-worker shutdown-all FAILED;role={};network={};pid={};error=worker remained alive",
                worker.role, worker.network, worker.spawned_pid
            ));
            continue;
        }

        let reader_handles = {
            let worker = workers.get_mut(&key).ok_or_else(|| {
                format!("parallel self-worker disappeared during shutdown-all;key={key}")
            })?;
            std::mem::take(&mut worker.reader_handles)
        };
        kgw_worker_join_readers_v1(reader_handles);
        let mut worker = workers
            .remove(&key)
            .ok_or_else(|| format!("remove terminal shutdown-all worker failed;key={key}"))?;
        kgw_worker_finalize_ownership_v1(&mut worker);
        stopped.push(if result.stop_failed {
            format!(
                "parallel-owned-self-worker shutdown-all FAILED;{}",
                result.line
            )
        } else {
            format!("parallel-owned-self-worker shutdown-all;{}", result.line)
        });
    }

    }
    let output = stopped.join("\n");
    if output.contains("shutdown-all FAILED") {
        Err(output)
    } else {
        Ok(output)
    }
}

fn kgw_worker_stop_one_v1(
    worker: &mut KgwParallelSelfWorker,
) -> Result<KgwWorkerStopResultV1, String> {
    #[cfg(windows)]
    if let Some(pipe) = worker.independent_pipe.take() { pipe.close(); }
    let pid = worker.child.id();
    if pid != worker.spawned_pid {
        return Err(format!(
            "force termination blocked by worker identity mismatch;role={};network={};spawned_pid={};child_pid={pid}",
            worker.role, worker.network, worker.spawned_pid
        ));
    }

    if let Some(exit_status) = worker
        .child
        .try_wait()
        .map_err(|error| format!("inspect worker before Stop failed: {error}"))?
    {
        return Ok(KgwWorkerStopResultV1 {
            line: format!(
                "parallel-owned-self-worker already stopped;role={};network={};pid={pid};running=false;graceful=false;forced=false;already_stopped=true;exit_status={exit_status};appdir={};node_mode={}",
                worker.role, worker.network, worker.appdir, worker.node_mode
            ),
            graceful: false,
            forced: false,
            stop_failed: false,
        });
    }

    let _ = std::fs::remove_file(&worker.stop_request_path);
    let _ = std::fs::remove_file(&worker.stop_outcome_path);
    let request = KgwStopRequestMessageV1 {
        version: 1,
        command: "STOP",
        runtime_role: &worker.role,
        network: &worker.network,
        worker_pid: pid,
    };
    let mut graceful_failure =
        kgw_worker_atomic_write_json_v1(&worker.stop_request_path, &request).err();
    let timeout_ms = std::env::var("KGW_TEST_PARENT_GRACEFUL_STOP_TIMEOUT_MS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .map(Some)
        .unwrap_or_else(|| kgw_parent_graceful_stop_timeout_ms_v1(&worker.role, &worker.node_mode));
    let deadline = timeout_ms
        .map(|timeout_ms| std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms));
    let mut evidence = None;
    let mut attested = false;
    let mut failed_terminal_proof = false;
    let mut terminal_control_outcome_received = graceful_failure.is_some() && timeout_ms.is_none();

    while (!terminal_control_outcome_received || attested || failed_terminal_proof)
        && deadline.is_none_or(|deadline| std::time::Instant::now() < deadline)
    {
        if worker.stop_outcome_path.is_file() {
            let outcome =
                kgw_worker_read_stop_outcome_v1(&worker.stop_outcome_path).and_then(|message| {
                    kgw_worker_validate_stop_outcome_v1(message, &worker.role, &worker.network, pid)
                });
            let _ = std::fs::remove_file(&worker.stop_outcome_path);
            match outcome {
                Ok(KgwValidatedStopOutcomeV1::Stopped(outcome_evidence)) => {
                    evidence = Some(outcome_evidence);
                    attested = true;
                    terminal_control_outcome_received = true;
                }
                Ok(KgwValidatedStopOutcomeV1::Failed {
                    error,
                    all_owned_components_terminal,
                }) => {
                    terminal_control_outcome_received = true;
                    failed_terminal_proof = all_owned_components_terminal;
                    graceful_failure = Some(error);
                }
                Err(error) => {
                    terminal_control_outcome_received = true;
                    graceful_failure = Some(error);
                }
            }
        }

        if let Some(exit_status) = worker
            .child
            .try_wait()
            .map_err(|error| format!("wait for graceful worker exit failed: {error}"))?
        {
            if !terminal_control_outcome_received && worker.stop_outcome_path.is_file() {
                match kgw_worker_read_stop_outcome_v1(&worker.stop_outcome_path).and_then(
                    |message| {
                        kgw_worker_validate_stop_outcome_v1(
                            message,
                            &worker.role,
                            &worker.network,
                            pid,
                        )
                    },
                ) {
                    Ok(KgwValidatedStopOutcomeV1::Stopped(outcome_evidence)) => {
                        evidence = Some(outcome_evidence);
                        attested = true;
                    }
                    Ok(KgwValidatedStopOutcomeV1::Failed {
                        error,
                        all_owned_components_terminal,
                    }) => {
                        failed_terminal_proof = all_owned_components_terminal;
                        graceful_failure = Some(error);
                    }
                    Err(error) => {
                        graceful_failure = Some(error);
                    }
                }
                let _ = std::fs::remove_file(&worker.stop_outcome_path);
            }
            if attested && exit_status.success() {
                return Ok(KgwWorkerStopResultV1 {
                    line: format!(
                        "parallel-owned-self-worker stopped;role={};network={};pid={pid};running=false;graceful=true;forced=false;stop_outcome=STOPPED;exit_status={exit_status};evidence={};appdir={};node_mode={}",
                        worker.role,
                        worker.network,
                        evidence.as_deref().unwrap_or("official-shutdown-joined"),
                        worker.appdir,
                        worker.node_mode
                    ),
                    graceful: true,
                    forced: false,
                    stop_failed: false,
                });
            }

            if graceful_failure.is_none() {
                graceful_failure = Some(format!(
                    "worker exited without valid STOPPED attestation;status={exit_status};attested={attested}"
                ));
            }
            break;
        }

        std::thread::sleep(std::time::Duration::from_millis(25));
    }

    if graceful_failure.is_none()
        && let Some(timeout_ms) = timeout_ms
    {
        graceful_failure = Some(format!(
            "graceful stop timed out;timeout_ms={timeout_ms};attested={attested}"
        ));
    }
    let reason = graceful_failure.unwrap_or_else(|| "unknown graceful Stop failure".to_string());

    if failed_terminal_proof
        && let Some(exit_status) = worker
            .child
            .try_wait()
            .map_err(|error| format!("inspect worker before force fallback failed: {error}"))?
    {
        return Ok(KgwWorkerStopResultV1 {
            line: format!(
                "parallel-owned-self-worker stopped with graceful failure;role={};network={};pid={pid};running=false;graceful=false;forced=false;stop_failed=true;stop_outcome=FAILED;exit_status={exit_status};reason={};appdir={};node_mode={}",
                worker.role,
                worker.network,
                kgw_worker_stop_field_v1(&reason),
                worker.appdir,
                worker.node_mode
            ),
            graceful: false,
            forced: false,
            stop_failed: true,
        });
    }

    // Force fallback is restricted to the exact Child handle and exact PID that
    // were recorded at spawn. This never performs PID discovery or broad kill.
    if worker.child.id() != worker.spawned_pid {
        return Err(format!(
            "force termination blocked by worker identity mismatch;role={};network={};spawned_pid={};child_pid={};reason={reason}",
            worker.role,
            worker.network,
            worker.spawned_pid,
            worker.child.id()
        ));
    }
    worker.child.kill().map_err(|error| {
        format!(
            "forced termination failed;role={};network={};pid={pid};graceful=false;forced=false;reason={reason};error={error}",
            worker.role, worker.network
        )
    })?;
    let exit_status = worker.child.wait().map_err(|error| {
        format!(
            "wait after forced termination failed;role={};network={};pid={pid};graceful=false;forced=true;reason={reason};error={error}",
            worker.role, worker.network
        )
    })?;

    Ok(KgwWorkerStopResultV1 {
        line: format!(
            "parallel-owned-self-worker stopped;role={};network={};pid={pid};running=false;graceful=false;forced=true;stop_outcome=FORCED;exit_status={exit_status};reason={};appdir={};node_mode={}",
            worker.role,
            worker.network,
            kgw_worker_stop_field_v1(&reason),
            worker.appdir,
            worker.node_mode
        ),
        graceful: false,
        forced: true,
        stop_failed: false,
    })
}

use kaspa_gateway_rk_bridge::independent_miner_inventory::{
    NvidiaProbeRow as KgwReadonlyGpuV2, parse_complete_nvidia_inventory,
};

fn kgw_append_independent_control_registration_v2(
    fields: &mut Vec<String>,
    cpu_threads: usize,
    gpus: &[KgwReadonlyGpuV2],
) {
    use kaspa_gateway_rk_bridge::independent_miner_control::{EngineId, IndependentControl};
    use kaspa_gateway_rk_bridge::independent_miner_inventory::{
        register_observed_hardware, ObservedGpu, ObservedHardware,
    };
    let hardware = ObservedHardware {
        cpu_logical_threads: u16::try_from(cpu_threads).unwrap_or(u16::MAX),
        gpus: gpus.iter().map(|gpu| ObservedGpu {
            uuid: gpu.uuid.clone(),
            name: gpu.name.clone(),
            compute_major: gpu.compute_major,
            compute_minor: gpu.compute_minor,
        }).collect(),
    };
    let mut control = IndependentControl::default();
    fields.push("independent_control_binding=inactive".to_owned());
    match register_observed_hardware(&mut control, &hardware) {
        Ok(inventory) => {
            let cpu = inventory.registered.iter().any(|id| matches!(id, EngineId::Cpu));
            let gpu_count = inventory.registered.iter()
                .filter(|id| matches!(id, EngineId::Gpu(_))).count();
            fields.push("independent_control_inventory=registered".to_owned());
            fields.push(format!("independent_control_cpu_registered={cpu}"));
            fields.push(format!("independent_control_gpu_registered_count={gpu_count}"));
            fields.push(format!(
                "independent_control_rejected_gpu_count={}",
                inventory.rejected_gpu_ids.len()
            ));
            fields.push("independent_control_requested_count=0".to_owned());
        }
        Err(_) => {
            fields.push("independent_control_inventory=invalid".to_owned());
            fields.push("independent_control_cpu_registered=false".to_owned());
            fields.push("independent_control_gpu_registered_count=0".to_owned());
            fields.push("independent_control_rejected_gpu_count=0".to_owned());
            fields.push("independent_control_requested_count=0".to_owned());
        }
    }
}

// Read-only NVIDIA hardware query. A desktop telemetry sample needs no console.
fn kgw_readonly_nvidia_smi_v2() -> std::io::Result<Vec<u8>> {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    let nvidia_smi = std::path::PathBuf::from(root).join("System32").join("nvidia-smi.exe");
    let mut command = std::process::Command::new(&nvidia_smi);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
        .args([
            "--query-gpu=index,uuid,name,compute_cap,temperature.gpu,utilization.gpu,memory.used,memory.total,power.draw",
            "--format=csv,noheader,nounits",
        ]);
    kgw_run_gpu_probe_v2(command, std::time::Duration::from_secs(3))
}

// Drain stdout while the driver runs. A wedged query must not permanently
// occupy the sampler or hold up a separate fresh owner inventory request.
fn kgw_run_gpu_probe_v2(
    mut command: Command,
    timeout: std::time::Duration,
) -> std::io::Result<Vec<u8>> {
    use std::io::Error;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let started = std::time::Instant::now();
    let result = (|| {
        let stdout = child.stdout.take().ok_or_else(|| Error::other("GPU query pipe"))?;
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new().spawn(move || {
            let mut bytes = Vec::new();
            let read = stdout.take(16_385).read_to_end(&mut bytes).map(|_| bytes);
            let _ = tx.send(read);
        })?;
        loop {
            if let Some(exit) = child.try_wait()? {
                if !exit.success() {
                    return Err(Error::other("GPU query failed"));
                }
                break;
            }
            if started.elapsed() >= timeout {
                return Err(Error::from(std::io::ErrorKind::TimedOut));
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let bytes = rx.recv_timeout(timeout.saturating_sub(started.elapsed()))
            .map_err(|_| Error::from(std::io::ErrorKind::TimedOut))??;
        if bytes.len() > 16_384 {
            return Err(Error::other("GPU query output too large"));
        }
        Ok(bytes)
    })();
    if result.is_err() {
        // Only ever terminate this exact telemetry child, never a worker.
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

// A single, demand-driven sample serves all workers. This is display data
// only. Worker liveness, readiness and control registration never use it.
type KgwHardwareSampleV2 = (std::time::Instant, String);
#[derive(Default)]
struct KgwHardwareCacheV2 {
    latest: Option<KgwHardwareSampleV2>,
    pending: Option<std::sync::mpsc::Receiver<KgwHardwareSampleV2>>,
}

fn kgw_hardware_status_fields_v2(
    cache: &Mutex<KgwHardwareCacheV2>,
    sample: impl FnOnce() -> String + Send + 'static,
) -> String {
    use std::sync::mpsc::{TryRecvError, channel};
    use std::time::{Duration, Instant};

    const PENDING: &str = "hardware_state=pending;gpu_inventory_source=pending;gpu_count=unknown;independent_control_inventory=unknown";
    const UNAVAILABLE: &str = "hardware_state=unavailable;gpu_inventory_source=unavailable;gpu_count=unknown;independent_control_inventory=unknown";
    let Ok(mut cache) = cache.try_lock() else {
        return PENDING.to_owned();
    };
    if let Some(rx) = cache.pending.as_ref() {
        match rx.try_recv() {
            Ok(value) => {
                cache.latest = Some(value);
                cache.pending = None;
            }
            Err(TryRecvError::Disconnected) => {
                cache.latest = Some((Instant::now(), UNAVAILABLE.to_owned()));
                cache.pending = None;
            }
            Err(TryRecvError::Empty) => {}
        }
    }
    if cache.pending.is_none()
        && cache.latest.as_ref().is_none_or(|(at, _)| at.elapsed() >= Duration::from_secs(2))
    {
        let (tx, rx) = channel();
        let launched = std::thread::Builder::new().name("kgw-hardware".into()).spawn(move || {
            let fields = sample();
            let _ = tx.send((Instant::now(), fields));
        });
        if launched.is_ok() {
            cache.pending = Some(rx);
        } else {
            cache.latest = Some((Instant::now(), UNAVAILABLE.to_owned()));
        }
    }
    match &cache.latest {
        Some((at, fields)) if at.elapsed() < Duration::from_secs(5) => {
            format!("{fields};hardware_sample_age_ms={}", at.elapsed().as_millis())
        }
        _ => PENDING.to_owned(),
    }
}

fn kgw_readonly_hardware_fields_v2() -> String {
    let cpu_threads = std::thread::available_parallelism().map(usize::from).unwrap_or(1);
    let mut fields = vec![
        "hardware_state=read_only".to_owned(),
        format!("cpu_logical_threads={cpu_threads}"),
    ];
    let output = kgw_readonly_nvidia_smi_v2();
    let Ok(output) = output else {
        fields.push("gpu_inventory_source=unavailable".to_owned());
        fields.push("gpu_count=unknown".to_owned());
        fields.push("independent_control_inventory=unknown".to_owned());
        return fields.join(";");
    };
    let gpus = match parse_complete_nvidia_inventory(&output) {
        Ok(gpus) => gpus,
        Err(_) => {
            fields.push("gpu_inventory_source=invalid".to_owned());
            fields.push("gpu_count=unknown".to_owned());
            fields.push("independent_control_inventory=unknown".to_owned());
            return fields.join(";");
        }
    };
    fields.push("gpu_inventory_source=nvidia-smi".to_owned());
    fields.push(format!("gpu_count={}", gpus.len()));
    for (index, gpu) in gpus.iter().enumerate() {
        fields.push(format!("gpu{index}_uuid={}", gpu.uuid));
        fields.push(format!("gpu{index}_name={}", gpu.name));
        fields.push(format!("gpu{index}_compute_cap={}.{}", gpu.compute_major, gpu.compute_minor));
        let number = |value: Option<f64>| value.map(|v| format!("{v:.2}")).unwrap_or_else(|| "unknown".into());
        let integer = |value: Option<u64>| value.map(|v| v.to_string()).unwrap_or_else(|| "unknown".into());
        fields.push(format!("gpu{index}_temperature_c={}", number(gpu.temperature_c)));
        fields.push(format!("gpu{index}_utilization_percent={}", number(gpu.utilization_percent)));
        fields.push(format!("gpu{index}_memory_used_mib={}", integer(gpu.memory_used_mib)));
        fields.push(format!("gpu{index}_memory_total_mib={}", integer(gpu.memory_total_mib)));
        fields.push(format!("gpu{index}_power_w={}", number(gpu.power_w)));
    }
    kgw_append_independent_control_registration_v2(&mut fields, cpu_threads, &gpus);
    fields.join(";")
}
fn kgw_readonly_observed_hardware_v2(
    cpu_threads: usize,
    gpus: &[KgwReadonlyGpuV2],
) -> kaspa_gateway_rk_bridge::independent_miner_inventory::ObservedHardware {
    use kaspa_gateway_rk_bridge::independent_miner_inventory::{ObservedGpu, ObservedHardware};
    ObservedHardware {
        cpu_logical_threads: u16::try_from(cpu_threads).unwrap_or(u16::MAX),
        gpus: gpus.iter().map(|gpu| ObservedGpu {
            uuid: gpu.uuid.clone(),
            name: gpu.name.clone(),
            compute_major: gpu.compute_major,
            compute_minor: gpu.compute_minor,
        }).collect(),
    }
}

fn kgw_readonly_hardware_snapshot_v2() -> (usize, Vec<KgwReadonlyGpuV2>) {
    let cpu_threads = std::thread::available_parallelism().map(usize::from).unwrap_or(1);
    let output = kgw_readonly_nvidia_smi_v2();
    let gpus = match output {
        // Incomplete discovery must never create a qualified CUDA device.
        // CPU-only registration remains independent when GPU discovery fails.
        Ok(output) => parse_complete_nvidia_inventory(&output).unwrap_or_default(),
        _ => Vec::new(),
    };
    (cpu_threads, gpus)
}

#[cfg(all(windows, feature="official-kaspa-runtime-mainline", feature="rkstratum_cpu_miner"))]
pub(crate) fn kgw_worker_observed_hardware_v3() -> kaspa_gateway_rk_bridge::independent_miner_inventory::ObservedHardware {
    let (threads,gpus)=kgw_readonly_hardware_snapshot_v2();
    kgw_readonly_observed_hardware_v2(threads,&gpus)
}

fn kgw_readonly_owner_binding_v2(
    role: &str,
    network: &str,
    worker_pid: u32,
    bridge_epoch: u64,
) -> (
    Option<kaspa_gateway_rk_bridge::independent_miner_owner::ReadOnlyOwnerBinding>,
    Option<String>,
) {
    use kaspa_gateway_rk_bridge::independent_miner_owner::ReadOnlyOwnerBinding;
    use kaspa_gateway_rk_bridge::independent_miner_session::{Network, OwnerScope};
    if role != "bridge" || network != "testnet10" {
        return (None, None);
    }
    let (cpu_threads, gpus) = kgw_readonly_hardware_snapshot_v2();
    let hardware = kgw_readonly_observed_hardware_v2(cpu_threads, &gpus);
    let scope = OwnerScope {
        network: Network::Testnet10,
        bridge_epoch,
        worker_pid,
    };
    match ReadOnlyOwnerBinding::new(scope, &hardware) {
        Ok(binding) => (Some(binding), None),
        Err(error) => (None, Some(format!("{error:?}"))),
    }
}

/// Once the actual child has exited, its registration session cannot remain
/// live. Unknown counts must not be reinterpreted as zero miners or a clean stop.
fn kgw_readonly_owner_terminal_fields_v2(running: bool) -> Option<&'static str> {
    (!running).then_some(
        "independent_owner_session=closed;independent_owner_device_count=unknown;independent_owner_requested_count=unknown;independent_owner_all_stopped=unknown;independent_owner_start_gate_open=false;independent_owner_dispatch_exposed=false",
    )
}
fn kgw_readonly_owner_status_fields_v2(worker: &KgwParallelSelfWorker, running: bool) -> String {
    if worker.role != "bridge" || worker.network != "testnet10" {
        return "independent_owner_session=unsupported".to_owned();
    }
    if let Some(closed) = kgw_readonly_owner_terminal_fields_v2(running) {
        return closed.to_owned();
    }
    #[cfg(windows)]
    if let Some(pipe) = &worker.independent_pipe {
        let scope=pipe.scope();
        // Transport capability is not fresh hardware or safety evidence.
        return format!("independent_owner_session=unverified;independent_owner_worker_pid={};independent_owner_bridge_epoch={};independent_owner_device_count=unknown;independent_owner_requested_count=unknown;independent_owner_all_stopped=unknown;independent_owner_start_gate_open=false;independent_owner_dispatch_exposed={};independent_owner_channel_established={}",scope.worker_pid,scope.bridge_epoch,pipe.is_open(),pipe.is_open());
    }
    let Some(binding) = worker.independent_owner.as_ref() else {
        return format!(
            "independent_owner_session=unavailable;independent_owner_error={}",
            worker.independent_owner_error.as_deref()
                .map(kgw_worker_stop_field_v1)
                .unwrap_or_else(|| "none".to_owned())
        );
    };
    let status = binding.status_at(std::time::Instant::now());
    format!(
        "independent_owner_session={};independent_owner_worker_pid={};independent_owner_bridge_epoch={};independent_owner_device_count={};independent_owner_requested_count={};independent_owner_all_stopped={};independent_owner_start_gate_open={};independent_owner_dispatch_exposed={}",
        if status.session_open { "open" } else { "closed" },
        status.scope.worker_pid,
        status.scope.bridge_epoch,
        status.registered_devices,
        status.requested_devices,
        status.all_stopped,
        status.start_gate_open,
        status.dispatch_exposed
    )
}
fn kgw_worker_stop_field_v1(value: &str) -> String {
    kgw_worker_safe_child_line_v1(value)
        .replace(';', ",")
        .replace('=', ":")
}

fn kgw_worker_status(
    network: Option<&str>,
    runtime_role: Option<&str>,
) -> Result<Option<String>, String> {
#[cfg(all(windows, feature="v72-native-route",not(test)))]
if let Some(line)=native_v72::status(network,runtime_role)?{return Ok(Some(line))}

    let mut workers = match kgw_parallel_self_workers().try_lock() {
        Ok(workers) => workers,
        Err(std::sync::TryLockError::WouldBlock) => {
            if let Some(stopping) = kgw_worker_stopping_status_v1(network, runtime_role) {
                return Ok(Some(stopping));
            }
            return Err(format!(
                "registry_busy=true;runtime_state=reconciling;network={};runtime_role={};message=Runtime ownership transition is in progress. Retry status without changing UI ownership state.",
                network.unwrap_or("all"),
                runtime_role.unwrap_or("all")
            ));
        }
        Err(std::sync::TryLockError::Poisoned(_)) => {
            return Err("parallel self-worker lock failed".to_string());
        }
    };

    let wanted_network = network.map(|value| value.trim().to_ascii_lowercase());
    let wanted_role = runtime_role.map(|value| value.trim().to_ascii_lowercase());

    let mut lines = Vec::new();

    for worker in workers.values_mut() {
        if let Some(ref value) = wanted_network
            && &worker.network != value
        {
            continue;
        }

        if let Some(ref value) = wanted_role
            && &worker.role != value
        {
            continue;
        }

        let exit_status = worker.child.try_wait().map_err(|error| error.to_string())?;
        let running = exit_status.is_none();

        // Close the owner-scoped read-only registration on actual child exit.
        // This is not a mining stop; only an in-memory observation ends.
        if !running {
            worker.independent_owner.take();
        }

        if let Some(status) = exit_status
            && worker.terminal_error.is_none()
        {
            let typed_error = if worker.stop_outcome_path.is_file() {
                kgw_worker_read_stop_outcome_v1(&worker.stop_outcome_path)
                    .and_then(|message| {
                        kgw_worker_validate_stop_outcome_v1(
                            message,
                            &worker.role,
                            &worker.network,
                            worker.spawned_pid,
                        )
                    })
                    .ok()
                    .and_then(|outcome| match outcome {
                        KgwValidatedStopOutcomeV1::Failed { error, .. } => Some(error),
                        KgwValidatedStopOutcomeV1::Stopped(_) => None,
                    })
            } else {
                None
            };
            worker.terminal_error = Some(typed_error.unwrap_or_else(|| {
                format!(
                    "runtime terminated unexpectedly after READY;role={};network={};pid={};exit_status={status}",
                    worker.role, worker.network, worker.spawned_pid
                )
            }));
        }

        if let Some(error) = worker.terminal_error.as_deref() {
            kgw_runtime_record_terminal_diagnostic_v1(&worker.role, &worker.network, error);
        }
        if !running {
            kgw_runtime_owner_remove_files_v1(&worker.lease_path, &worker.lease_worker_path);
            kgw_worker_remove_stop_request_v1(worker);
        }

        if let Some(status) = exit_status
            && !worker.exit_logged
        {
            kgw_start_trace_emit_v1(
                "native",
                "native.diagnostic_transport_process_exit",
                &worker.network,
                "status",
                "observed",
                Some(&format!(
                    "{{\"eventKind\":\"diagnostic_transport_record\",\"runtimeRole\":\"{}\",\"pid\":{},\"status\":\"{}\"}}",
                    kgw_start_trace_json_escape_v1(&worker.role),
                    worker.child.id(),
                    kgw_start_trace_json_escape_v1(&status.to_string())
                )),
            );
            worker.exit_logged = true;
        }

        // One snapshot drives both semantic readiness and displayed telemetry.
        let observation = running.then(|| worker.observation.snapshot(std::time::Instant::now())).flatten();
        lines.push(format!(
            "parallel-owned-self-worker status;role={};network={};pid={};worker_pid={};worker_start_time={};worker_executable={};parent_pid={};parent_start_time={};parent_executable={};running={};readiness={};readiness_scope=startup_process_only;semantic_readiness={};readiness_evidence={};runtime_error={};same_exe=true;external_kaspad_exe=false;uses_kaspa_libraries=true;appdir={};rpc={};p2p={};stratum={};started_ms={};node_mode={};node_kind={};bridge_kind={};{}",
            worker.role,
            worker.network,
            worker.child.id(),
            worker.spawned_pid,
            worker.worker_start_time,
            kgw_worker_stop_field_v1(&worker.worker_executable),
            worker.parent_pid,
            worker.parent_start_time,
            kgw_worker_stop_field_v1(&worker.parent_executable),
            running,
            if running {
                "READY"
            } else {
                "FAILED"
            },
            kgw_semantic_readiness_from_observation_v1(running, observation.as_ref()),
            if running {
                worker.readiness_evidence.as_str()
            } else {
                "none"
            },
            worker
                .terminal_error
                .as_deref()
                .map(kgw_worker_stop_field_v1)
                .unwrap_or_else(|| "none".to_string()),
            worker.appdir,
            worker.rpc_endpoint,
            worker.p2p_listen.as_deref().unwrap_or("official-default"),
            worker.stratum_listen,
            worker.started_ms,
            worker.node_mode,
            worker.node_kind,
            worker.bridge_kind,
            format_args!(
                "{};{}",
                kgw_observation_fields_v1(running, observation.as_ref()),
                kgw_readonly_owner_status_fields_v2(worker, running)
            )
        ));
    }

    drop(workers);
    if lines.is_empty() {
        return Ok(None);
    }
    static HARDWARE: OnceLock<Mutex<KgwHardwareCacheV2>> = OnceLock::new();
    let fields = kgw_hardware_status_fields_v2(
        HARDWARE.get_or_init(Default::default),
        kgw_readonly_hardware_fields_v2,
    );
    for line in &mut lines {
        line.push(';');
        line.push_str(&fields);
    }
    Ok(Some(lines.join("\n")))
}

fn kgw_worker_logs(
    network: Option<&str>,
    runtime_role: Option<&str>,
    _bridge_instance_id: Option<&str>,
) -> Result<Option<KgwRuntimeLogsReportV1>, String> {
    let wanted_network = network.map(|value| value.trim().to_ascii_lowercase());
    let wanted_role = runtime_role.map(|value| value.trim().to_ascii_lowercase());

    let buffers = kgw_raw_process_log_buffers_v1()
        .lock()
        .map_err(|_| "raw process log buffer registry lock failed".to_string())?;
    let mut matched_buffer = false;
    let mut lines = Vec::new();

    for (key, logs) in buffers.iter() {
        let (role, network) = key.split_once(':').unwrap_or(("", ""));
        if wanted_network
            .as_deref()
            .is_some_and(|value| network != value)
            || wanted_role.as_deref().is_some_and(|value| role != value)
        {
            continue;
        }
        matched_buffer = true;
        if let Ok(logs) = logs.lock() {
            lines.extend(logs.iter().cloned());
        }
    }

    if !matched_buffer {
        return Ok(None);
    }

    lines.sort_by_key(|entry| entry.sequence);

    let diagnostics = kgw_runtime_diagnostics_v1()
        .lock()
        .map_err(|_| "runtime diagnostic registry lock failed".to_string())?
        .values()
        .filter(|record| {
            wanted_network
                .as_deref()
                .is_none_or(|value| record.network == value)
                && wanted_role
                    .as_deref()
                    .is_none_or(|value| record.runtime_role == value)
        })
        .cloned()
        .collect::<Vec<_>>();

    Ok(Some(KgwRuntimeLogsReportV1 {
        version: "kgw_runtime_logs_v1".to_string(),
        network: wanted_network,
        runtime_role: wanted_role,
        // IPC compatibility field only. Official Bridge records are emitted by
        // a process-wide logger and cannot be attributed to one listener.
        bridge_instance_id: None,
        source: "self-worker".to_string(),
        buffer_limit: KGW_RAW_PROCESS_LOG_BUFFER_LIMIT_V1,
        entries: lines,
        diagnostics,
    }))
}

fn kgw_worker_clear_logs(
    network: Option<&str>,
    runtime_role: Option<&str>,
    _bridge_instance_id: Option<&str>,
) -> Result<bool, String> {
    let buffers = kgw_raw_process_log_buffers_v1()
        .lock()
        .map_err(|_| "raw process log buffer registry lock failed".to_string())?;

    let wanted_network = network.map(|value| value.trim().to_ascii_lowercase());
    let wanted_role = runtime_role.map(|value| value.trim().to_ascii_lowercase());
    let mut matched_buffer = false;

    for (key, logs) in buffers.iter() {
        let (role, network) = key.split_once(':').unwrap_or(("", ""));
        if wanted_network
            .as_deref()
            .is_some_and(|value| network != value)
            || wanted_role.as_deref().is_some_and(|value| role != value)
        {
            continue;
        }

        matched_buffer = true;

        if let Ok(mut logs) = logs.lock() {
            logs.clear();
        }
    }

    Ok(matched_buffer)
}

fn kgw_empty_runtime_logs_report_v1(
    network: Option<String>,
    runtime_role: Option<String>,
    bridge_instance_id: Option<String>,
    source: &str,
    diagnostics: Vec<KgwRuntimeDiagnosticRecordV1>,
) -> KgwRuntimeLogsReportV1 {
    KgwRuntimeLogsReportV1 {
        version: "kgw_runtime_logs_v1".to_string(),
        network,
        runtime_role,
        bridge_instance_id,
        source: source.to_string(),
        buffer_limit: KGW_RAW_PROCESS_LOG_BUFFER_LIMIT_V1,
        entries: Vec::new(),
        diagnostics,
    }
}

fn kgw_inprocess_diagnostic_logs_report_v1(
    network: Option<String>,
    runtime_role: Option<String>,
    bridge_instance_id: Option<String>,
    controller_logs: String,
) -> KgwRuntimeLogsReportV1 {
    let line_count = controller_logs.lines().count();
    let diagnostics = if line_count == 0 {
        Vec::new()
    } else {
        vec![KgwRuntimeDiagnosticRecordV1 {
            diagnostic_event: "kgw_diagnostic_transport_record_v1".to_string(),
            network: network.clone().unwrap_or_else(|| "unknown".to_string()),
            source: "in-process-controller".to_string(),
            runtime_role: runtime_role
                .clone()
                .unwrap_or_else(|| "unknown".to_string()),
            bridge_instance_id: bridge_instance_id.clone(),
            received_ms: kgw_worker_now_ms_u64(),
            message: format!(
                "Controller diagnostics are available separately; no child stdout/stderr raw output is available for this component. diagnosticLineCount={line_count}"
            ),
        }]
    };

    kgw_empty_runtime_logs_report_v1(
        network,
        runtime_role,
        bridge_instance_id,
        "in-process-controller",
        diagnostics,
    )
}
fn parse_network(
    network: Option<String>,
) -> Result<Option<kaspa_gateway_rk_node::KgwNetwork>, String> {
    match network {
        Some(value) => kaspa_gateway_rk_node::KgwNetwork::parse(&value)
            .map(Some)
            .map_err(|error| error.to_string()),
        None => Ok(None),
    }
}

#[tauri::command]
pub fn kgw_runtime_owner_summary_v1() -> Result<String, String> {
    Ok(kaspa_gateway_rk_node::exact_kgw_service_controller_summary_v1().to_string())
}

#[tauri::command]
pub fn kgw_runtime_owner_status_v1(
    network: Option<String>,
    runtime_role: Option<String>,
) -> Result<String, String> {
    if let Some(worker_status) = kgw_worker_status(network.as_deref(), runtime_role.as_deref())? {
        return Ok(worker_status);
    }

    let requested_role = runtime_role
        .as_deref()
        .map(|role| role.trim().to_ascii_lowercase());

    if matches!(requested_role.as_deref(), Some("node" | "bridge")) {
        let role = requested_role.as_deref().unwrap_or("unknown");
        let network_label = network
            .as_deref()
            .map(|value| value.trim().to_ascii_lowercase())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "all".to_string());

        return Ok(format!(
            "parallel-owned-self-worker status;role={role};network={network_label};running=false;same_exe=true;external_kaspad_exe=false;uses_kaspa_libraries=true;node_mode=none;message=no {role} worker status yet"
        ));
    }

    let network = parse_network(network)?;
    controller()
        .status(network)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn kgw_kgw_runtime_logs_v1(
    network: Option<String>,
    runtime_role: Option<String>,
    bridge_instance_id: Option<String>,
) -> Result<KgwRuntimeLogsReportV1, String> {
    if let Some(worker_logs) = kgw_worker_logs(
        network.as_deref(),
        runtime_role.as_deref(),
        bridge_instance_id.as_deref(),
    )? {
        return Ok(worker_logs);
    }

    let bridge_instance_id = kgw_worker_clean_optional_identifier_v1(bridge_instance_id);
    let runtime_role = runtime_role
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty());
    let network_label = network
        .as_deref()
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty());
    let parsed_network = parse_network(network)?;
    let controller_logs = controller()
        .logs(parsed_network)
        .map_err(|error| error.to_string())?;

    Ok(kgw_inprocess_diagnostic_logs_report_v1(
        network_label,
        runtime_role,
        bridge_instance_id,
        controller_logs,
    ))
}

#[tauri::command]
pub fn kgw_kgw_runtime_clear_logs_v1(
    network: Option<String>,
    runtime_role: Option<String>,
    bridge_instance_id: Option<String>,
) -> Result<KgwRuntimeLogsReportV1, String> {
    let _ = kgw_worker_clear_logs(
        network.as_deref(),
        runtime_role.as_deref(),
        bridge_instance_id.as_deref(),
    )?;

    let bridge_instance_id = kgw_worker_clean_optional_identifier_v1(bridge_instance_id);
    let runtime_role = runtime_role
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty());
    let network_label = network
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty());

    Ok(kgw_empty_runtime_logs_report_v1(
        network_label,
        runtime_role,
        bridge_instance_id,
        "self-worker",
        Vec::new(),
    ))
}

fn kgw_safe_runtime_appdir_root() -> std::path::PathBuf {
    kaspa_gateway_config::default_user_data_dir()
        .map(|root| root.join("nodes"))
        .unwrap_or_else(|_| {
            if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
                std::path::PathBuf::from(local_app_data)
                    .join("KaspaGateway")
                    .join("nodes")
            } else {
                std::env::temp_dir().join("KaspaGateway").join("nodes")
            }
        })
}

#[cfg(windows)]
#[path="existing_node_selection.rs"]
mod existing_node_selection;

#[cfg(windows)]
fn kgw_existing_node_selection_v49(network:&str)->Result<Option<existing_node_selection::Selection>,String>{
    let profile=kaspa_gateway_config::default_user_data_dir().map_err(|e|e.to_string())?;
    let host=std::env::var("COMPUTERNAME").map_err(|_|"Host identity unavailable")?;
    existing_node_selection::load(&profile,&host,network)
}
fn kgw_network_runtime_appdir(network: kaspa_gateway_rk_node::KgwNetwork) -> Result<String,String> {
    #[cfg(windows)]
    if let Some(s)=kgw_existing_node_selection_v49(network.as_str())?{
        return s.appdir.to_str().map(str::to_owned).ok_or_else(||"Existing database path encoding unsupported".into());
    }
    Ok(kgw_safe_runtime_appdir_root()
        .join(network.as_str())
        .to_string_lossy()
        .to_string())
}

/// Apply the previously validated, host-approved existing-node profile. This
/// is shared by preview and start; no reset/migration or arbitrary port exposure.
fn kgw_existing_node_profile_v49(settings:&mut kaspa_gateway_rk_node::NodeSettings,owns_node:bool)->Result<(),String>{
    settings.app_dir_name=kgw_network_runtime_appdir(settings.network)?;
    #[cfg(windows)]
    if let Some(s)=kgw_existing_node_selection_v49(settings.network.as_str())?{
        if owns_node{
            if settings.bridge_kind==kaspa_gateway_rk_node::BridgeNodeKind::OfficialInProcessNode{
                return Err("Existing database is reserved for the Node tab; choose an external bridge".into());
            }
            let e=&settings.effective_node;
            if e.reset_db||e.archival||e.unsafe_rpc||e.enable_unsynced_mining||e.override_params_file.is_some()||e.rocksdb_wal_dir.is_some(){
                return Err("Destructive or incompatible setting refused for approved existing database".into());
            }
            let port=match settings.network.as_str(){"mainnet"=>16110u16,"testnet10"=>16210u16,_=>return Err("Unapproved network".into())};
            // Preserve the observed existing owner configuration, with explicitly
            // bounded resources and loopback-only auxiliary listeners.
            let mut effective=kaspa_gateway_rk_node::EffectiveNodeSettings::default();
            effective.ram_scale=0.5;
            effective.rpc_listen=format!("{}:{port}",s.rpc_host);
            effective.rpc_listen_borsh=Some(format!("127.0.0.1:{}",port+1000));
            effective.rpc_listen_json=Some(format!("127.0.0.1:{}",port+2000));
            effective.p2p_listen=Some(format!("127.0.0.1:{}",port+1));
            effective.outbound_target=8;
            effective.utxo_index=true;
            effective.disable_upnp=true;
            settings.apply_effective_node_settings(effective).map_err(|e|e.to_string())?;
        }
    }
    let _=owns_node;
    Ok(())
}

#[cfg(windows)]
pub(crate) fn kgw_verify_existing_child_v49(settings:&kaspa_gateway_rk_node::NodeSettings,bridge_inprocess:bool)->Result<(),String>{
    if let Some(s)=kgw_existing_node_selection_v49(settings.network.as_str())?{
        if bridge_inprocess{return Err("Existing database is reserved for the Node tab".into());}
        if std::path::Path::new(&settings.app_dir_name)!=s.appdir{return Err("Worker existing database selection changed".into());}
        let mut expected=settings.clone();
        kgw_existing_node_profile_v49(&mut expected,true)?;
        expected.apply_passive_sync_policy_v1().map_err(|e|e.to_string())?;
        if expected.effective_node!=settings.effective_node{return Err("Worker existing database profile differs".into());}
    }
    Ok(())
}


#[cfg(windows)]
#[cfg(windows)]
fn restore_store(net:&str)->Result<existing_node_selection::Selection,String>{
 if let Some(s)=kgw_existing_node_selection_v49(net)?{return Ok(s)}
 if !crate::startup_login_activation::is_desktop() || !matches!(net,"mainnet"|"testnet10"){return Err("Approve the existing local database first".into())}
 let appdir=kaspa_gateway_config::default_user_data_dir().map_err(|e|e.to_string())?.join("nodes").join(net);
 let ids=crate::rc21_db_preservation::desktop_ids(&appdir,net)?;
 Ok(existing_node_selection::Selection{appdir,rpc_host:std::net::Ipv4Addr::LOCALHOST,meta:ids.meta,utxo:ids.utxo})
}
#[cfg(windows)]
#[path="operator_session_policy_v50.rs"]
pub(crate) mod operator_session_policy_v50;

#[cfg(windows)]
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct OperatorRestoreSpecV50{
    pub role:String,pub network:String,pub node_kind:String,pub appdir:String,pub meta:String,pub utxo:String,
    pub node:Option<kaspa_gateway_rk_node::EffectiveNodeSettings>,
    pub bridge:Option<kaspa_gateway_rk_bridge::EffectiveBridgeSettings>,
}

#[cfg(windows)]
pub(crate) fn kgw_validate_operator_restore_spec_v50(spec:&OperatorRestoreSpecV50)->Result<(),String>{
    use operator_session_policy_v50 as p;
    let key=format!("{}:{}",spec.role,spec.network);
    if p::parts(&key).is_none(){return Err("Unsupported automatic component".into());}
    let selected=restore_store(&spec.network)?;
    if selected.appdir!=std::path::Path::new(&spec.appdir)||selected.meta!=spec.meta||selected.utxo!=spec.utxo||!selected.rpc_host.is_loopback(){return Err("Existing database or approved local RPC identity changed".into());}
    if spec.role=="node"{
        if !matches!(spec.node_kind.as_str(),"integrated-as-daemon"|"integrated-inproc"|"integrated-as-passive-sync")||spec.bridge.is_some(){return Err("Unsupported automatic node owner mode".into());}
        let effective=spec.node.clone().ok_or("Missing qualified node settings")?;
        if effective.reset_db || effective.unsafe_rpc || effective.enable_unsynced_mining || effective.override_params_file.is_some() || effective.rocksdb_wal_dir.is_some() || effective.archival {return Err("Incompatible settings for session restoration".into())}
        let mut expected=kaspa_gateway_rk_node::NodeSettings::from_strings(spec.network.clone(),spec.node_kind.clone(),"disable".into()).map_err(|e|e.to_string())?;
        expected.apply_effective_node_settings(effective.clone()).map_err(|e|e.to_string())?;
        kgw_existing_node_profile_v49(&mut expected,true)?;
        expected.apply_passive_sync_policy_v1().map_err(|e|e.to_string())?;
        if expected.effective_node!=effective||expected.app_dir_name!=spec.appdir||p::rpc(&spec.network)!=Some(expected.rpc_endpoint.as_str()){return Err("Qualified node settings no longer match existing database policy".into());}
    }else{
        if spec.node.is_some()||!matches!(spec.node_kind.as_str(),"remote"|"disable"){return Err("Automatic bridge must be a separately owned external bridge".into());}
        let e=spec.bridge.as_ref().ok_or("Missing qualified bridge settings")?;
        if !p::admit_bridge("bridge",&spec.network,&e.global.kaspa_rpc_endpoint,false,false,true){return Err("Automatic bridge requires its verified local RPC endpoint".into());}
        let net=kaspa_gateway_rk_bridge::BridgeRuntimeNetwork::parse(&spec.network).map_err(|e|e.to_string())?;
        e.validate_for_network(net).map_err(|e|e.to_string())?;
        e.reject_unowned_services().map_err(|e|e.to_string())?;
        if e.global.health_check_listen.is_some()||e.global.web_dashboard_listen.is_some(){return Err("Automatic bridge auxiliary services require separate qualification".into());}
        if spec.network=="testnet10"&&!e.instances.is_empty(){return Err("Testnet10 automatic bridge must remain RPC-only".into());}
        for i in &e.instances{if !p::loopback(&i.stratum_listen)||i.prometheus_listen.as_deref().is_some_and(|v|!p::loopback(v)){return Err("Automatic bridge listeners must remain loopback".into());}}
    }
    Ok(())
}

#[cfg(windows)]
pub(crate) fn kgw_operator_restore_synced_v50(net:&str)->Result<(),String>{
    let network=kaspa_gateway_rk_node::KgwNetwork::parse(net).map_err(|e|e.to_string())?;
    let rpc=operator_session_policy_v50::rpc(net).ok_or("Unknown local RPC")?;
    let result=kaspa_gateway_rk_node::kgw_probe_remote_rpc_once_v1(network,rpc).map_err(|e|e.to_string())?;
    if result.observed_network_id!=result.expected_network_id||!result.is_synced||result.virtual_daa_score==0{return Err("Matching node has not reported full synchronization".into());}
    Ok(())
}

#[cfg(windows)]
pub(crate) fn kgw_capture_operator_restore_v50(key:&str)->Result<OperatorRestoreSpecV50,String>{
    let (role,net)=operator_session_policy_v50::parts(key).ok_or("Unsupported automatic component")?;
    let selected=restore_store(net)?;
    let settings={
        let mut workers=kgw_parallel_self_workers().try_lock().map_err(|_|"Runtime owner transition in progress")?;
        let w=workers.get_mut(&kgw_worker_key(role,net)).ok_or("Start and verify this component manually first")?;
        if w.child.try_wait().map_err(|e|e.to_string())?.is_some()||w.terminal_error.is_some()||w.parent_pid!=std::process::id(){return Err("Current component owner is not running".into());}
        let identity=kgw_process_identity_for_worker_v1(w.spawned_pid)?;
        if identity.start_time!=w.worker_start_time||identity.executable!=w.worker_executable{return Err("Current component owner identity changed".into());}
        w.operator_restore_settings.as_ref().ok_or("Current component has mining, config-file or unqualified ownership options")?.clone()
    };
    let spec=OperatorRestoreSpecV50{role:role.into(),network:net.into(),node_kind:settings.node_kind.as_str().into(),appdir:settings.app_dir_name,meta:selected.meta,utxo:selected.utxo,
        node:(role=="node").then_some(settings.effective_node),bridge:if role=="bridge"{settings.effective_bridge}else{None}};
    kgw_validate_operator_restore_spec_v50(&spec)?;
    if crate::startup_login_activation::is_desktop(){
        // Enrol a verified running node during IBD. Actual bridge launch still waits for sync.
        let n=kaspa_gateway_rk_node::KgwNetwork::parse(net).map_err(|e|e.to_string())?;
        let info=kaspa_gateway_rk_node::kgw_probe_remote_rpc_once_v1(n,operator_session_policy_v50::rpc(net).ok_or("Unknown local RPC")?).map_err(|e|e.to_string())?;
        if info.observed_network_id!=info.expected_network_id{return Err("Network identity mismatch".into())}
    }else{kgw_operator_restore_synced_v50(net)?;}
    Ok(spec)
}

#[cfg(windows)]
pub(crate) fn kgw_start_operator_restore_v50<G>(spec:&OperatorRestoreSpecV50,verify:impl FnOnce()->Result<G,String>)->Result<String,String>{
    kgw_validate_operator_restore_spec_v50(spec)?;
    if spec.role=="bridge"{kgw_operator_restore_synced_v50(&spec.network)?;}
    let mut system=System::new();
    system.refresh_memory();
    if system.available_memory()<4*1024*1024*1024{return Err("Insufficient available memory for session restoration".into());}
    // Use the same native structured manual-start resolver and ownership checks.
    // No SCM action, no external command, no mining or unsafe RPC option.
    let _consent_guards=verify()?;
    kgw_apply_node_settings_impl_v1(spec.network.clone(),spec.node_kind.clone(),
       if spec.role=="node"{"disable".into()}else{"official-external-node".into()},
       None,None,Some(spec.role.clone()),None,None,None,None,
       spec.node.clone(),spec.bridge.clone(),None,None)
}

#[cfg(test)]
fn kgw_safe_runtime_appdir(value: String) -> String {
    let trimmed = value.trim();

    if trimmed.is_empty() {
        return kgw_safe_runtime_appdir_root()
            .join("default")
            .to_string_lossy()
            .to_string();
    }

    let input = std::path::PathBuf::from(trimmed);

    if input.is_absolute() {
        return input.to_string_lossy().to_string();
    }

    let safe_name = trimmed.replace(['\\', '/', ':'], "_");

    kgw_safe_runtime_appdir_root()
        .join(safe_name)
        .to_string_lossy()
        .to_string()
}
#[cfg(test)]
fn kgw_command_preview_find_cli_value(command_preview: &str, flag: &str) -> Option<String> {
    let mut parts = command_preview.split_whitespace().peekable();

    while let Some(part) = parts.next() {
        if let Some(value) = part.strip_prefix(&format!("{flag}=")) {
            let value = value.trim().trim_matches('"').trim_matches('\'');
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }

        if part == flag
            && let Some(value) = parts.peek()
        {
            let value = value.trim().trim_matches('"').trim_matches('\'');
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }

    None
}

#[cfg(test)]
fn kgw_command_preview_has_cli_flag(command_preview: &str, flag: &str) -> bool {
    command_preview
        .split_whitespace()
        .any(|part| part == flag || part.starts_with(&format!("{flag}=")))
}

#[cfg(test)]
fn kgw_bridge_preview_parse_u16(value: Option<String>) -> Option<u16> {
    value
        .and_then(|item| item.trim().parse::<u16>().ok())
        .filter(|item| *item > 0)
}

#[cfg(test)]
fn kgw_bridge_preview_parse_u64(value: Option<String>) -> Option<u64> {
    value
        .and_then(|item| item.trim().parse::<u64>().ok())
        .filter(|item| *item > 0)
}
#[cfg(test)]
fn kgw_command_preview_normalize_listen(value: String) -> String {
    let trimmed = value.trim().to_string();

    if trimmed.starts_with(':') {
        format!("0.0.0.0{}", trimmed)
    } else {
        trimmed
    }
}

fn kgw_effective_bridge_settings_from_config_v1(
    network: kaspa_gateway_rk_node::KgwNetwork,
    config_path: &str,
) -> Result<kaspa_gateway_rk_bridge::EffectiveBridgeSettings, String> {
    let path = std::path::Path::new(config_path.trim());
    if !path.is_absolute() {
        return Err(format!(
            "Bridge config path must be absolute: {}",
            path.display()
        ));
    }
    let metadata = std::fs::symlink_metadata(path).map_err(|error| {
        format!(
            "read Bridge config metadata failed {}: {error}",
            path.display()
        )
    })?;
    if !metadata.file_type().is_file() || metadata.file_type().is_symlink() {
        return Err(format!(
            "Bridge config path must identify a regular non-symlink file: {}",
            path.display()
        ));
    }
    const MAX_BRIDGE_CONFIG_BYTES: u64 = 1_048_576;
    if metadata.len() > MAX_BRIDGE_CONFIG_BYTES {
        return Err(format!(
            "Bridge config exceeds {MAX_BRIDGE_CONFIG_BYTES} bytes: {}",
            path.display()
        ));
    }
    let mut file = std::fs::File::open(path)
        .map_err(|error| format!("open Bridge config failed {}: {error}", path.display()))?;
    let opened_metadata = file.metadata().map_err(|error| {
        format!(
            "read opened Bridge config metadata failed {}: {error}",
            path.display()
        )
    })?;
    if !opened_metadata.is_file() || opened_metadata.len() != metadata.len() {
        return Err(format!(
            "Bridge config changed while being opened: {}",
            path.display()
        ));
    }
    let mut bytes = Vec::with_capacity(opened_metadata.len() as usize);
    Read::by_ref(&mut file)
        .take(MAX_BRIDGE_CONFIG_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("read Bridge config failed {}: {error}", path.display()))?;
    if bytes.len() as u64 > MAX_BRIDGE_CONFIG_BYTES {
        return Err(format!(
            "Bridge config exceeds {MAX_BRIDGE_CONFIG_BYTES} bytes: {}",
            path.display()
        ));
    }
    let content = String::from_utf8(bytes)
        .map_err(|error| format!("Bridge config is not UTF-8 {}: {error}", path.display()))?;
    let network = kaspa_gateway_rk_bridge::BridgeRuntimeNetwork::parse(network.as_str())
        .map_err(|error| error.to_string())?;
    kaspa_gateway_rk_bridge::effective_bridge_settings_from_yaml_v1(network, &content)
        .map_err(|error| error.to_string())
}

#[cfg(test)]
fn kgw_apply_command_preview_overrides(
    settings: &mut kaspa_gateway_rk_node::NodeSettings,
    node_command_preview: Option<String>,
    bridge_command_preview: Option<String>,
) {
    if let Some(node_preview) = node_command_preview {
        if let Some(value) = kgw_command_preview_find_cli_value(&node_preview, "--listen") {
            settings.p2p_listen = Some(kgw_command_preview_normalize_listen(value));
        }

        if let Some(value) = kgw_command_preview_find_cli_value(&node_preview, "--rpclisten") {
            settings.rpc_endpoint = kgw_command_preview_normalize_listen(value);
        }

        if let Some(value) = kgw_command_preview_find_cli_value(&node_preview, "--appdir") {
            settings.app_dir_name = kgw_safe_runtime_appdir(value);
        }

        settings.enable_utxo_index = kgw_command_preview_has_cli_flag(&node_preview, "--utxoindex");

        settings.archival = kgw_command_preview_has_cli_flag(&node_preview, "--archival");
    }

    if let Some(bridge_preview) = bridge_command_preview {
        if let Some(value) = kgw_command_preview_find_cli_value(&bridge_preview, "--kaspad-address")
            .or_else(|| kgw_command_preview_find_cli_value(&bridge_preview, "--kaspa-rpc"))
        {
            settings.rpc_endpoint = kgw_command_preview_normalize_listen(value);
        }

        if let Some(value) = kgw_command_preview_find_cli_value(&bridge_preview, "--stratum-listen")
            .or_else(|| kgw_command_preview_find_cli_value(&bridge_preview, "--stratum-port"))
        {
            settings.stratum_listen = kgw_command_preview_normalize_listen(value);
        }

        if let Some(value) = kgw_command_preview_find_cli_value(&bridge_preview, "--appdir")
            && !value.trim().is_empty()
        {
            settings.app_dir_name = kgw_safe_runtime_appdir(value);
        }

        if let Some(value) = kgw_command_preview_find_cli_value(&bridge_preview, "--listen") {
            settings.p2p_listen = Some(kgw_command_preview_normalize_listen(value));
        }

        // KGW_BRIDGE_INPROCESS_SAME_DB_OWNER_V7_INTEGRATED
        if let Some(value) = kgw_command_preview_find_cli_value(&bridge_preview, "--node-mode") {
            match value.trim().to_ascii_lowercase().as_str() {
                "inprocess" | "inproc" | "official-inprocess-node" => {
                    settings.node_kind = kaspa_gateway_rk_node::KaspadNodeKind::IntegratedInProc;
                    settings.bridge_kind =
                        kaspa_gateway_rk_node::BridgeNodeKind::OfficialInProcessNode;
                    settings.enable_utxo_index =
                        kgw_command_preview_has_cli_flag(&bridge_preview, "--utxoindex");
                    settings.archival =
                        kgw_command_preview_has_cli_flag(&bridge_preview, "--archival");
                }
                "external" | "external-node" | "official-external-node" => {
                    settings.node_kind = kaspa_gateway_rk_node::KaspadNodeKind::Remote;
                    settings.bridge_kind =
                        kaspa_gateway_rk_node::BridgeNodeKind::OfficialExternalNode;
                }
                _ => {}
            }
        }

        settings.bridge_internal_cpu_miner =
            kgw_command_preview_has_cli_flag(&bridge_preview, "--internal-cpu-miner");
        settings.bridge_internal_miner_backend = kgw_command_preview_find_cli_value(&bridge_preview, "--internal-miner-backend");
        settings.bridge_internal_cpu_miner_address =
            kgw_command_preview_find_cli_value(&bridge_preview, "--internal-cpu-miner-address");
        settings.bridge_internal_cpu_miner_threads = kgw_bridge_preview_parse_u16(
            kgw_command_preview_find_cli_value(&bridge_preview, "--internal-cpu-miner-threads"),
        );
        settings.bridge_internal_cpu_miner_throttle_ms = kgw_bridge_preview_parse_u64(
            kgw_command_preview_find_cli_value(&bridge_preview, "--internal-cpu-miner-throttle-ms"),
        );
        settings.bridge_internal_cpu_miner_template_poll_ms =
            kgw_bridge_preview_parse_u64(kgw_command_preview_find_cli_value(
                &bridge_preview,
                "--internal-cpu-miner-template-poll-ms",
            ));
    }
}

#[cfg(test)]
#[allow(dead_code)] // Used by path-included integration tests.
pub(crate) fn kgw_bridge_inprocess_preview_settings_for_test_v1(
    bridge_preview: String,
) -> Result<kaspa_gateway_rk_node::NodeSettings, String> {
    let mut settings = kaspa_gateway_rk_node::NodeSettings::from_strings(
        "mainnet".to_string(),
        "integrated-inproc".to_string(),
        "official-inprocess-node".to_string(),
    )
    .map_err(|error| error.to_string())?;
    kgw_apply_command_preview_overrides(&mut settings, None, Some(bridge_preview));
    Ok(settings)
}

/// Validate and describe exactly the effective node settings without starting it.
/// The same typed schema and managed directory resolver are used by Start.
#[tauri::command]
pub fn kgw_node_settings_preview_v1(
    network: String,
    effective_node_settings: kaspa_gateway_rk_node::EffectiveNodeSettings,
) -> Result<serde_json::Value, String> {
    let mut settings = kaspa_gateway_rk_node::NodeSettings::from_strings(
        network,
        "integrated-inproc".to_string(),
        "disable".to_string(),
    )
    .map_err(|error| error.to_string())?;
    settings
        .apply_effective_node_settings(effective_node_settings)
        .map_err(|error| error.to_string())?;
    kgw_existing_node_profile_v49(&mut settings,true)?;
    Ok(serde_json::json!({
        "network": settings.network.as_str(),
        "arguments": settings.command_arguments(),
        "command": settings.command_preview(),
        "effectiveSettings": settings.effective_node,
        "appDir": settings.app_dir_name,
        "availableCpuThreads": std::thread::available_parallelism().map(usize::from).unwrap_or(1),
        "execution": "embedded-kaspad",
    }))
}

#[tauri::command]
pub fn kgw_settings_context_v1(network: String) -> Result<serde_json::Value, String> {
    let network =
        kaspa_gateway_rk_node::KgwNetwork::parse(&network).map_err(|error| error.to_string())?;
    Ok(serde_json::json!({
        "network": network.as_str(),
        "appDir": kgw_network_runtime_appdir(network)?,
        "availableCpuThreads": std::thread::available_parallelism().map(usize::from).unwrap_or(1),
    }))
}

#[allow(clippy::too_many_arguments)]
fn kgw_resolve_effective_runtime_settings_v1(
    settings: &mut kaspa_gateway_rk_node::NodeSettings,
    node_command_preview: Option<String>,
    bridge_command_preview: Option<String>,
    runtime_role: Option<&str>,
    effective_node_settings: Option<kaspa_gateway_rk_node::EffectiveNodeSettings>,
    effective_bridge_settings: Option<kaspa_gateway_rk_bridge::EffectiveBridgeSettings>,
    bridge_options: Option<kaspa_gateway_rk_bridge::BridgeStartOptions>,
) -> Result<Option<String>, String> {
    // Preview strings never configure runtime ownership, endpoints, files or CPU mining.
    let _ = (node_command_preview, bridge_command_preview);
    let options = bridge_options.unwrap_or_default();
    let bridge_config_path_for_worker = options.config_file;
    if let Some(path) = bridge_config_path_for_worker.as_deref()
        && (path.trim().is_empty()
            || !std::path::Path::new(path).is_absolute()
            || path.contains(['\0', '\r', '\n']))
    {
        return Err("Bridge configFile must be a nonempty absolute path".to_string());
    }
    let role = kgw_worker_role_from_request(runtime_role, settings)?;
    let owns_node = role == "node"
        || settings.bridge_kind == kaspa_gateway_rk_node::BridgeNodeKind::OfficialInProcessNode;
    if owns_node && effective_node_settings.is_none() {
        return Err("effectiveNodeSettings is required; preview text is display-only".to_string());
    }
    let bridge_network =
        kaspa_gateway_rk_bridge::BridgeRuntimeNetwork::parse(settings.network.as_str())
            .map_err(|error| error.to_string())?;
    let miner = if options.independent_miner_control {
        if !cfg!(all(windows,feature="official-kaspa-runtime-mainline",feature="rkstratum_cpu_miner")) || role != "bridge" || bridge_network != kaspa_gateway_rk_bridge::BridgeRuntimeNetwork::Testnet10 || settings.bridge_kind != kaspa_gateway_rk_node::BridgeNodeKind::OfficialExternalNode || options.internal_cpu_miner.enabled {
            return Err("Independent control requires an explicit Testnet10 external bridge and legacy miner disabled".into());
        }
        let mut validation=options.internal_cpu_miner.clone();
        validation.enabled=true;validation.backend=Some("cpu".into());
        validation.validate_for_network(bridge_network).map_err(|e|e.to_string())?;
        kaspa_gateway_rk_bridge::BridgeInternalCpuMinerSettings { address: validation.address, ..Default::default() }
    } else if options.internal_cpu_miner.enabled {
        options.internal_cpu_miner
    } else {
        kaspa_gateway_rk_bridge::BridgeInternalCpuMinerSettings::default()
    };
    miner
        .validate_for_network(bridge_network)
        .map_err(|error| error.to_string())?;
    if settings.bridge_kind == kaspa_gateway_rk_node::BridgeNodeKind::Disable
        && (miner.enabled || bridge_config_path_for_worker.is_some())
    {
        return Err("Bridge CPU/config options require an enabled Bridge runtime".to_string());
    }
    settings.bridge_internal_cpu_miner = miner.enabled;
    settings.bridge_internal_miner_backend = miner.backend;
    settings.bridge_internal_cpu_miner_address = miner.address;
    settings.bridge_internal_cpu_miner_threads = miner.threads;
    settings.bridge_internal_cpu_miner_throttle_ms = miner.throttle_ms;
    settings.bridge_internal_cpu_miner_template_poll_ms = miner.template_poll_ms;
    if let Some(effective_node_settings) = effective_node_settings {
        settings
            .apply_effective_node_settings(effective_node_settings)
            .map_err(|error| error.to_string())?;
    }
    let effective_bridge_settings = match (
        bridge_config_path_for_worker.as_deref(),
        effective_bridge_settings,
    ) {
        (Some(path), None) => {
            let mut effective =
                kgw_effective_bridge_settings_from_config_v1(settings.network, path)?;
            if settings.bridge_kind == kaspa_gateway_rk_node::BridgeNodeKind::OfficialInProcessNode
            {
                effective.global.kaspa_rpc_endpoint = settings.rpc_endpoint.clone();
            }
            Some(effective)
        }
        (Some(_), Some(_)) => {
            return Err(
                "Bridge config-file mode and structured effectiveBridgeSettings are mutually exclusive"
                    .to_string(),
            );
        }
        (None, effective) => effective,
    };
    let mut effective_bridge_settings = effective_bridge_settings;
    if role == "bridge"
        && std::env::var("KGW_E2E_REQUIRE_LOOPBACK_BRIDGE")
            .ok()
            .as_deref()
            == Some("1")
        && matches!(settings.network, kaspa_gateway_rk_node::KgwNetwork::Mainnet)
        && let Some(effective) = effective_bridge_settings.as_mut()
    {
        for instance in &mut effective.instances {
            instance.stratum_listen = kgw_e2e_loopback_listener_v1(&instance.stratum_listen)?;
            if let Some(prometheus) = instance.prometheus_listen.as_mut() {
                *prometheus = kgw_e2e_loopback_listener_v1(prometheus)?;
            }
        }
    }
    if let Some(effective_bridge_settings) = effective_bridge_settings {
        settings
            .apply_effective_bridge_settings(effective_bridge_settings)
            .map_err(|error| error.to_string())?;
    }
    kgw_existing_node_profile_v49(settings,owns_node)?;

    if role == "bridge" && settings.effective_bridge.is_none() {
        return Err(
            "effectiveBridgeSettings is required; command preview and structured instance text are display-only"
                .to_string(),
        );
    }
    Ok(bridge_config_path_for_worker)
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub fn kgw_runtime_settings_preview_v1(
    network: String,
    node_kind: String,
    bridge_kind: String,
    node_command_preview: Option<String>,
    bridge_command_preview: Option<String>,
    runtime_role: Option<String>,
    effective_node_settings: Option<kaspa_gateway_rk_node::EffectiveNodeSettings>,
    effective_bridge_settings: Option<kaspa_gateway_rk_bridge::EffectiveBridgeSettings>,
    bridge_options: Option<kaspa_gateway_rk_bridge::BridgeStartOptions>,
) -> Result<serde_json::Value, String> {
    let mut settings =
        kaspa_gateway_rk_node::NodeSettings::from_strings(network, node_kind, bridge_kind)
            .map_err(|error| error.to_string())?;
    let config_path = kgw_resolve_effective_runtime_settings_v1(
        &mut settings,
        node_command_preview,
        bridge_command_preview,
        runtime_role.as_deref(),
        effective_node_settings,
        effective_bridge_settings,
        bridge_options,
    )?;
    let role = kgw_worker_role_from_request(runtime_role.as_deref(), &settings)?;
    let owns_node = role == "node"
        || settings.bridge_kind == kaspa_gateway_rk_node::BridgeNodeKind::OfficialInProcessNode;
    Ok(serde_json::json!({
        "network": settings.network.as_str(),
        "runtimeRole": role,
        "nodeKind": settings.node_kind.as_str(),
        "bridgeKind": settings.bridge_kind.as_str(),
        "appDir": settings.app_dir_name,
        "configFile": config_path,
        "effectiveNodeSettings": owns_node.then_some(&settings.effective_node),
        "effectiveBridgeSettings": settings.effective_bridge,
        "nodeArguments": if owns_node { settings.command_arguments() } else { Vec::new() },
        "internalCpuMiner": {
            "enabled": settings.bridge_internal_cpu_miner,
            "backend": settings.bridge_internal_miner_backend,
            "address": settings.bridge_internal_cpu_miner_address,
            "threads": settings.bridge_internal_cpu_miner_threads,
            "throttleMs": settings.bridge_internal_cpu_miner_throttle_ms,
            "templatePollMs": settings.bridge_internal_cpu_miner_template_poll_ms,
        },
    }))
}

#[allow(clippy::too_many_arguments)]
fn kgw_apply_node_settings_impl_v1(
    network: String,
    node_kind: String,
    bridge_kind: String,
    node_command_preview: Option<String>,
    bridge_command_preview: Option<String>,
    runtime_role: Option<String>,
    bridge_active_instance_id: Option<String>,
    bridge_active_instance: Option<String>,
    bridge_active_instance_port: Option<String>,
    bridge_structured_instances: Option<String>,
    effective_node_settings: Option<kaspa_gateway_rk_node::EffectiveNodeSettings>,
    effective_bridge_settings: Option<kaspa_gateway_rk_bridge::EffectiveBridgeSettings>,
    experimental_network_opt_in: Option<bool>,
    bridge_options: Option<kaspa_gateway_rk_bridge::BridgeStartOptions>,
) -> Result<String, String> {
    kgw_start_trace_emit_v1(
        "native",
        "native.tauri_command_entered",
        &network,
        "start",
        "entered",
        Some("{\"commandName\":\"kgw_kgw_apply_node_settings_v1\"}"),
    );
    kgw_start_trace_emit_v1(
        "native",
        "native.payload_received_and_validated",
        &network,
        "start",
        "received",
        Some(&format!(
            "{{\"hasNodeCommandPreview\":{},\"hasBridgeCommandPreview\":{},\"runtimeRole\":\"{}\",\"hasBridgeActiveInstance\":{},\"hasBridgeStructuredInstances\":{},\"experimentalOptIn\":{}}}",
            node_command_preview
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty()),
            bridge_command_preview
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty()),
            runtime_role.as_deref().unwrap_or(""),
            bridge_active_instance
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty()),
            bridge_structured_instances
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty()),
            experimental_network_opt_in == Some(true)
        )),
    );

    let mut settings =
        match kaspa_gateway_rk_node::NodeSettings::from_strings(network, node_kind, bridge_kind) {
            Ok(settings) => {
                kgw_start_trace_emit_v1(
                    "native",
                    "native.payload_received_and_validated",
                    settings.network.as_str(),
                    "start",
                    "validated",
                    Some("{\"schema\":\"node-settings-v1\"}"),
                );
                settings
            }
            Err(error) => {
                let error_text = error.to_string();
                kgw_start_trace_emit_v1(
                    "native",
                    "native.payload_received_and_validated",
                    "unknown",
                    "start",
                    "error",
                    Some("{\"schema\":\"node-settings-v1\"}"),
                );
                kgw_start_trace_emit_v1(
                    "native",
                    "native.startup_response_returned",
                    "unknown",
                    "start",
                    "error",
                    Some("{\"reason\":\"payload-validation-failed\"}"),
                );
                return Err(error_text);
            }
        };

    kgw_start_trace_emit_v1(
        "native",
        "native.network_normalized",
        settings.network.as_str(),
        "start",
        "ok",
        Some(&format!(
            "{{\"normalizedNetwork\":\"{}\"}}",
            settings.network.as_str()
        )),
    );

    let experimental_network = matches!(settings.network, kaspa_gateway_rk_node::KgwNetwork::Testnet13 | kaspa_gateway_rk_node::KgwNetwork::Testnet14);
    let experimental_allowed = !experimental_network || experimental_network_opt_in == Some(true);
    kgw_start_trace_emit_v1(
        "native",
        "native.experimental_opt_in_evaluated",
        settings.network.as_str(),
        "start",
        if experimental_allowed {
            "allowed"
        } else {
            "blocked"
        },
        Some(&format!(
            "{{\"experimentalNetwork\":{},\"explicitOptIn\":{}}}",
            experimental_network,
            experimental_network_opt_in == Some(true)
        )),
    );

    if let Err(error) =
        kgw_validate_network_start_policy(settings.network, experimental_network_opt_in)
    {
        kgw_start_trace_emit_v1(
            "native",
            "native.startup_response_returned",
            settings.network.as_str(),
            "start",
            "error",
            Some("{\"reason\":\"experimental-network-policy\"}"),
        );
        return Err(error);
    }

    let independent_control=bridge_options.as_ref().is_some_and(|o|o.independent_miner_control);
    let bridge_config_path_for_worker = kgw_resolve_effective_runtime_settings_v1(
        &mut settings,
        node_command_preview,
        bridge_command_preview,
        runtime_role.as_deref(),
        effective_node_settings,
        effective_bridge_settings,
        bridge_options,
    )?;

    // Must apply after the final frontend effective-node payload is accepted
    // and before any self-worker serialization, reservation or process spawn.
    settings.apply_passive_sync_policy_v1().map_err(|error| {
        format!(
            "start_blocked=true;block_reason=passive-sync-outbound-only-policy;network={};error={error}",
            settings.network.as_str(),
        )
    })?;

    let _ = (
        bridge_active_instance_id,
        bridge_active_instance,
        bridge_active_instance_port,
        bridge_structured_instances,
    );

    let role = kgw_worker_role_from_request(runtime_role.as_deref(), &settings)?;

    // A remote-only node must attach to and verify an existing RPC server, not
    // silently start an integrated official core and claim it is Remote.
    // External-bridge mode remains valid and uses role=bridge.
    if role == "node" && settings.node_kind == kaspa_gateway_rk_node::KaspadNodeKind::Remote {
        return Err(format!(
            "start_blocked=true;start_allowed=false;runtime_role=node;network={};node_kind=remote;block_reason=remote-node-rpc-attachment-unverified;message=Remote node-only mode requires a verified external RPC attachment; no local official node was started.",
            settings.network.as_str()
        ));
    }

    let result = kgw_worker_start(&role, &settings, None, bridge_config_path_for_worker, independent_control);

    kgw_start_trace_emit_v1(
        "native",
        "native.startup_response_returned",
        settings.network.as_str(),
        "start",
        if result.is_ok() { "ok" } else { "error" },
        Some(&format!("{{\"runtimeRole\":\"{}\"}}", role)),
    );

    result
}

#[allow(clippy::too_many_arguments)]
// Stable Tauri IPC contract; grouping would break frontend argument names.
// Keep bounded child waits off the native window thread.
#[tauri::command(async)]
pub fn kgw_kgw_apply_node_settings_v1(
    network: String,
    node_kind: String,
    bridge_kind: String,
    node_command_preview: Option<String>,
    bridge_command_preview: Option<String>,
    runtime_role: Option<String>,
    bridge_active_instance_id: Option<String>,
    bridge_active_instance: Option<String>,
    bridge_active_instance_port: Option<String>,
    bridge_structured_instances: Option<String>,
    effective_node_settings: Option<kaspa_gateway_rk_node::EffectiveNodeSettings>,
    effective_bridge_settings: Option<kaspa_gateway_rk_bridge::EffectiveBridgeSettings>,
    experimental_network_opt_in: Option<bool>,
    bridge_options: Option<kaspa_gateway_rk_bridge::BridgeStartOptions>,
) -> Result<String, String> {
    kgw_apply_node_settings_impl_v1(
        network,
        node_kind,
        bridge_kind,
        node_command_preview,
        bridge_command_preview,
        runtime_role,
        bridge_active_instance_id,
        bridge_active_instance,
        bridge_active_instance_port,
        bridge_structured_instances,
        effective_node_settings,
        effective_bridge_settings,
        experimental_network_opt_in,
        bridge_options,
    )
}

/// Read only original local native miner output; never falls back to a controller or remote node.
#[tauri::command]
pub fn kgw_local_miner_raw_log_v1(network:String,engine:String)->Result<serde_json::Value,String>{
 if network!="testnet10"||!matches!(engine.as_str(),"cpu"|"gpu"){return Err("Unsupported local miner log selection".into());}
 Ok(match local_miner_raw_logs::snapshot(&network,&engine){
  Some(s)=>serde_json::json!({"version":1,"network":network,"engine":engine,"configured":true,"workerPid":s.pid,"epoch":s.epoch,"text":s.text,"discarded":s.discarded,"invalid":s.invalid}),
  None=>serde_json::json!({"version":1,"network":network,"engine":engine,"configured":false,"workerPid":null,"text":null}),
 })
}

/// Atomic local miner log pair: identical session identity and source reader state for CPU/GPU.
#[tauri::command]
pub fn kgw_local_miner_raw_pair_v1(network:String)->Result<serde_json::Value,String>{
 if network!="testnet10"{return Err("Unsupported local miner log selection".into());}
 Ok(match local_miner_raw_logs::snapshot_pair(&network){
  Some(s)=>serde_json::json!({"version":1,"network":network,"configured":true,"workerPid":s.pid,"epoch":s.epoch,"readerState":s.reader_state,"cpu":{"text":s.cpu_text,"discarded":s.cpu_discarded},"gpu":{"text":s.gpu_text,"discarded":s.gpu_discarded},"invalid":s.invalid}),
  None=>serde_json::json!({"version":1,"network":network,"configured":false,"workerPid":null,"readerState":null,"cpu":null,"gpu":null}),
 })
}

/// Read-only actual owner observation; no fabricated measurements or start permission.
#[tauri::command(async)]
pub fn kgw_independent_miner_status_v1(worker_pid:u32,bridge_epoch:String)->Result<String,String>{
 #[cfg(windows)]
 {
  let epoch=bridge_epoch.parse::<u64>().map_err(|_|"invalid bridge epoch")?;
  let pipe={
   let mut workers=kgw_parallel_self_workers().try_lock().map_err(|_|"worker registry busy")?;
   let worker=workers.get_mut(&kgw_worker_key("bridge","testnet10")).ok_or("no controlled Testnet10 bridge")?;
   if worker.spawned_pid!=worker_pid || worker.child.try_wait().map_err(|e|e.to_string())?.is_some(){return Err("bridge worker is not current".into());}
   let actual=kgw_process_identity_for_worker_v1(worker_pid)?;
   if actual.start_time!=worker.worker_start_time||actual.executable!=worker.worker_executable{return Err("bridge identity mismatch".into());}
   let pipe=worker.independent_pipe.as_ref().ok_or("independent control not opted in")?;
   if pipe.scope().bridge_epoch!=epoch{return Err("stale bridge epoch".into());}
   Arc::clone(pipe)
  };
  let started=std::time::Instant::now();
  let Some((seq,bytes))=pipe.status()? else{return Ok("null".into());};
  let now=std::time::Instant::now();
  let mut receiver=kaspa_gateway_rk_bridge::device_status_wire::StatusReceiver::new(pipe.scope()).map_err(|e|format!("invalid status scope: {e:?}"))?;
  receiver.receive(&bytes,started).map_err(|e|format!("invalid owner observation: {e:?}"))?;
  let view=receiver.view(now).ok_or("owner observation expired")?;
  if view.frame.sequence!=seq.to_string()||!pipe.is_open(){return Err("owner status sequence/session mismatch".into());}
  serde_json::to_string(&view).map_err(|e|e.to_string())
 }
 #[cfg(not(windows))]
 {let _=(worker_pid,bridge_epoch);Err("Independent control unavailable".into())}
}

/// Explicit operator request; receipt confirms admission, not hardware execution.
#[tauri::command(async)]
pub fn kgw_independent_miner_request_v1(worker_pid:u32,bridge_epoch:String,operation:String)->Result<String,String>{
    #[cfg(windows)]
    {
        let epoch=bridge_epoch.parse::<u64>().map_err(|_|"invalid bridge epoch")?;
        let pipe={
            let mut workers=kgw_parallel_self_workers().try_lock().map_err(|_|"worker registry busy")?;
            let worker=workers.get_mut(&kgw_worker_key("bridge","testnet10")).ok_or("no controlled Testnet10 bridge")?;
            if worker.spawned_pid!=worker_pid || worker.child.try_wait().map_err(|e|e.to_string())?.is_some(){return Err("bridge worker is not current".into());}
            let actual=kgw_process_identity_for_worker_v1(worker_pid)?;
            if actual.start_time!=worker.worker_start_time || actual.executable!=worker.worker_executable {return Err("bridge identity mismatch".into());}
            let pipe=worker.independent_pipe.as_ref().ok_or("independent control not opted in")?;
            if pipe.scope().bridge_epoch!=epoch{return Err("stale bridge epoch".into());}
            Arc::clone(pipe)
        };
        let a=pipe.request_admission(&operation)?;
        Ok(serde_json::json!({"admitted":a.accepted,"sequence":a.sequence.to_string(),"nextSequence":a.next_sequence.to_string(),"executionVerified":false,"errorCode":a.error_code}).to_string())
    }
    #[cfg(not(windows))]
    {let _=(worker_pid,bridge_epoch,operation);Err("Independent control transport unavailable".into())}
}

#[cfg(test)]
#[allow(dead_code)] // Used by the path-included integration test target.
pub(crate) fn kgw_apply_effective_node_settings_for_test_v1(
    network: &str,
    effective_node_settings: kaspa_gateway_rk_node::EffectiveNodeSettings,
) -> Result<kaspa_gateway_rk_node::NodeSettings, String> {
    let mut settings = kaspa_gateway_rk_node::NodeSettings::from_strings(
        network.to_string(),
        "integrated-as-daemon".to_string(),
        "disable".to_string(),
    )
    .map_err(|error| error.to_string())?;
    settings
        .apply_effective_node_settings(effective_node_settings)
        .map_err(|error| error.to_string())?;
    kgw_existing_node_profile_v49(&mut settings,true)?;
    Ok(settings)
}

#[cfg(test)]
#[allow(dead_code)] // Used by the path-included integration test target.
pub(crate) fn kgw_apply_effective_bridge_settings_for_test_v1(
    network: &str,
    bridge_kind: &str,
    effective_bridge_settings: kaspa_gateway_rk_bridge::EffectiveBridgeSettings,
) -> Result<kaspa_gateway_rk_node::NodeSettings, String> {
    let node_kind = if bridge_kind == "official-inprocess-node" {
        "integrated-inproc"
    } else {
        "remote"
    };
    let mut settings = kaspa_gateway_rk_node::NodeSettings::from_strings(
        network.to_string(),
        node_kind.to_string(),
        bridge_kind.to_string(),
    )
    .map_err(|error| error.to_string())?;
    settings
        .apply_effective_bridge_settings(effective_bridge_settings)
        .map_err(|error| error.to_string())?;
    Ok(settings)
}

#[cfg(test)]
#[allow(dead_code)] // Used by the path-included integration test target.
pub(crate) fn kgw_effective_bridge_settings_from_config_for_test_v1(
    network: &str,
    config_path: &str,
) -> Result<kaspa_gateway_rk_bridge::EffectiveBridgeSettings, String> {
    let network =
        kaspa_gateway_rk_node::KgwNetwork::parse(network).map_err(|error| error.to_string())?;
    kgw_effective_bridge_settings_from_config_v1(network, config_path)
}

// Keep bounded child waits off the native window thread.
#[tauri::command(async)]
pub fn kgw_kgw_disable_network_v1(
    network: String,
    runtime_role: Option<String>,
) -> Result<String, String> {
    if let Some(stopped) = kgw_worker_stop(&network, runtime_role.as_deref())? {
        return Ok(stopped);
    }

    let network =
        kaspa_gateway_rk_node::KgwNetwork::parse(&network).map_err(|error| error.to_string())?;
    let role = runtime_role
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("all")
        .to_ascii_lowercase();
    Ok(format!(
        "parallel-owned-self-worker already stopped;role={role};network={};running=false;graceful=false;forced=false;already_stopped=true;evidence=no-live-same-exe-worker",
        network.as_str()
    ))
}

#[tauri::command]
pub fn kgw_runtime_owner_plan_v1(network: Option<String>) -> Result<String, String> {
    let network = network.unwrap_or_else(|| "mainnet".to_string());

    kaspa_gateway_rk_node::runtime_owner_plan_for_network_v1(Some(network))
        .map(|plan| plan.to_log_line())
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn kgw_all_parallel_node_bridge_plans_v1() -> Result<String, String> {
    kaspa_gateway_rk_node::all_parallel_runtime_plans_log_v1().map_err(|error| error.to_string())
}

#[tauri::command]
pub fn kgw_kgw_node_bridge_service_plan_v1(
    network: String,
    node_mode: String,
    bridge_mode: String,
    explicit_runtime_opt_in: bool,
) -> Result<String, String> {
    let node_mode = kaspa_gateway_rk_node::KaspaNodeRuntimeMode::parse(&node_mode)
        .map_err(|error| error.to_string())?;

    let bridge_mode = kaspa_gateway_rk_node::KaspaBridgeRuntimeMode::parse(&bridge_mode)
        .map_err(|error| error.to_string())?;

    let settings = kaspa_gateway_rk_node::KaspaRuntimeSettings {
        network,
        node_mode,
        bridge_mode,
        explicit_runtime_opt_in,
        ..kaspa_gateway_rk_node::KaspaRuntimeSettings::default()
    };

    let plan = kaspa_gateway_rk_node::build_official_kaspa_runtime_plan_v1(settings)
        .map_err(|error| error.to_string())?;

    Ok(plan.to_log_line())
}

#[tauri::command]
pub fn kgw_kgw_real_owner_summary_v1() -> Result<String, String> {
    Ok(kaspa_gateway_rk_node::real_owner_runtime_summary_v1().to_string())
}

#[tauri::command]
pub fn kgw_kgw_real_owner_feature_status_v1(network: String) -> Result<String, String> {
    let network =
        kaspa_gateway_rk_node::KgwNetwork::parse(&network).map_err(|error| error.to_string())?;

    let feature_status = kaspa_gateway_rk_node::KgwRuntimeFeatureStatus::for_network(network);

    Ok(feature_status.to_log_line())
}

#[tauri::command]
pub fn kgw_kgw_smoke_start_network_v1(network: String, bridge: bool) -> Result<String, String> {
    let bridge_kind = if bridge {
        "official-inprocess-node"
    } else {
        "disable"
    };

    let settings = kaspa_gateway_rk_node::NodeSettings::from_strings(
        network.clone(),
        "integrated-inproc".to_string(),
        bridge_kind.to_string(),
    )
    .map_err(|error| error.to_string())?;

    let accepted = controller()
        .apply_node_settings(settings)
        .map_err(|error| error.to_string())?;

    let status = controller()
        .status(Some(
            kaspa_gateway_rk_node::KgwNetwork::parse(&network)
                .map_err(|error| error.to_string())?,
        ))
        .map_err(|error| error.to_string())?;

    let logs = controller()
        .logs(Some(
            kaspa_gateway_rk_node::KgwNetwork::parse(&network)
                .map_err(|error| error.to_string())?,
        ))
        .map_err(|error| error.to_string())?;

    Ok(format!(
        "smoke_start_network accepted\n{}\nstatus={}\nlogs=\n{}",
        accepted, status, logs
    ))
}

pub(crate) fn kgw_live_smoke_parent_start_v1(
    network: String,
    appdir: String,
    rpc: String,
    p2p_listen: Option<String>,
) -> Result<String, String> {
    let settings =
        kgw_validate_live_smoke_parent_settings_v1(&network, &appdir, &rpc, p2p_listen.as_deref())?;
    kgw_worker_start("node", &settings, None, None, false)
}

#[tauri::command]
pub fn kgw_kgw_smoke_stop_network_v1(network: String) -> Result<String, String> {
    let parsed_network =
        kaspa_gateway_rk_node::KgwNetwork::parse(&network).map_err(|error| error.to_string())?;

    let accepted = if let Some(stopped) = kgw_worker_stop(&network, None)? {
        stopped
    } else {
        controller()
            .disable_network(parsed_network)
            .map_err(|error| error.to_string())?
    };

    let status = controller()
        .status(Some(parsed_network))
        .map_err(|error| error.to_string())?;

    let logs = controller()
        .logs(Some(parsed_network))
        .map_err(|error| error.to_string())?;

    Ok(format!(
        "smoke_stop_network accepted\n{}\nstatus={}\nlogs=\n{}",
        accepted, status, logs
    ))
}

#[cfg(test)]
fn kgw_test_runtime_observation_v1(
    rpc_ready: bool,
    synced: Option<bool>,
) -> kaspa_gateway_rk_bridge::observation::RuntimeObservation {
    kaspa_gateway_rk_bridge::observation::RuntimeObservation {
        version: 1,
        role: "node".to_string(),
        network: "mainnet".to_string(),
        worker_pid: 1,
        rpc_ready,
        synced,
        virtual_daa_score: Some(1),
        miner_backend: None,
        cpu_enabled: false,
        cpu_hashes_tried: None,
        cpu_blocks_submitted: None,
        cpu_blocks_confirmed_blue: None,
        cpu_hashrate_hs: None,
        error: None,
    }
}

#[cfg(test)]
#[test]
fn kgw_semantic_readiness_requires_rpc_and_sync_not_process_liveness() {
    assert_eq!(
        kgw_semantic_readiness_from_observation_v1(false, None),
        "FAILED"
    );
    assert_eq!(
        kgw_semantic_readiness_from_observation_v1(true, None),
        "AWAITING_OBSERVATION"
    );

    let rpc_down = kgw_test_runtime_observation_v1(false, None);
    assert_eq!(
        kgw_semantic_readiness_from_observation_v1(true, Some(&rpc_down)),
        "RPC_UNAVAILABLE"
    );

    let syncing = kgw_test_runtime_observation_v1(true, Some(false));
    assert_eq!(
        kgw_semantic_readiness_from_observation_v1(true, Some(&syncing)),
        "SYNCING"
    );

    let sync_unknown = kgw_test_runtime_observation_v1(true, None);
    assert_eq!(
        kgw_semantic_readiness_from_observation_v1(true, Some(&sync_unknown)),
        "SYNC_UNKNOWN"
    );

    let ready = kgw_test_runtime_observation_v1(true, Some(true));
    assert_eq!(
        kgw_semantic_readiness_from_observation_v1(true, Some(&ready)),
        "READY"
    );
}

#[cfg(test)]
#[test]
fn kgw_raw_node_and_bridge_logs_never_contain_runtime_observation_frames() {
    use kaspa_gateway_rk_bridge::observation::OBSERVATION_PREFIX;
    use std::io::Cursor;

    for role in ["node", "bridge"] {
        for network in ["mainnet", "testnet10", "testnet13"] {
            let mut observation = kgw_test_runtime_observation_v1(true, Some(false));
            observation.role = role.to_owned();
            observation.network = network.to_owned();
            let json = serde_json::to_string(&observation).expect("valid internal observation");
            let native_info =
                "[2026-10-31 11:03:04.336+03:00] [INFO] IBD: Processed 900000 block headers (63%)";
            let native_warn = "[2026-10-31 11:03:04.337+03:00] [WARN] Peer connection ended";
            let mixed = format!(
                "{native_info}\n{OBSERVATION_PREFIX}{json}\n{native_warn}\n{OBSERVATION_PREFIX}invalid-control-payload\n"
            );
            let logs = kgw_empty_raw_log_buffer_for_test_v1();
            kgw_capture_raw_pipe_for_test_v1(
                role,
                network,
                "stderr",
                Cursor::new(mixed.into_bytes()),
                logs.clone(),
            )
            .join()
            .expect("native raw log reader joined");
            let entries = kgw_raw_log_buffer_entries_for_test_v1(&logs);
            let actual = entries
                .iter()
                .map(|entry| entry.raw_text.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            assert_eq!(actual, format!("{native_info}\n{native_warn}"));
            assert!(!actual.contains(OBSERVATION_PREFIX));
            assert!(entries.iter().all(|entry| entry.runtime_role == role));
            assert!(entries.iter().all(|entry| entry.network == network));
            let slot = KgwOwnedObservationV1::new(role, network, 1);
            let now = std::time::Instant::now();
            assert!(slot.capture("stderr", &format!("{OBSERVATION_PREFIX}{json}"), now));
            let saved = slot.snapshot(now).expect("valid observation outside raw log");
            assert_eq!(saved.worker_pid, 1);
            assert_eq!(saved.role, role);
            assert_eq!(saved.network, network);
            assert!(slot.capture("stderr", &format!("{OBSERVATION_PREFIX}invalid-control-payload"), now));
            assert!(slot.snapshot(now).is_none());
            slot.close();
            assert!(slot.snapshot(now).is_none());
        }
    }
}

#[cfg(test)]
#[test]
fn kgw_status_does_not_wait_for_slow_hardware_or_reuse_stale_fields() {
    use std::sync::mpsc::channel;
    use std::time::{Duration, Instant};

    let cache = Mutex::new(KgwHardwareCacheV2 {
        latest: Some((Instant::now() - Duration::from_secs(6), "gpu_count=42".into())),
        pending: None,
    });
    let (release, held) = channel();
    let start = Instant::now();
    let first = kgw_hardware_status_fields_v2(&cache, move || {
        held.recv_timeout(Duration::from_secs(3)).expect("probe released");
        "gpu_count=1".into()
    });
    assert!(start.elapsed() < Duration::from_millis(250));
    assert!(first.contains("hardware_state=pending"));
    assert!(first.contains("gpu_count=unknown"));
    let second = kgw_hardware_status_fields_v2(&cache, || panic!("duplicate hardware query"));
    assert_eq!(first, second);
    release.send(()).expect("hardware query still active");
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let current = kgw_hardware_status_fields_v2(&cache, || panic!("uncached hardware"));
        if current.starts_with("gpu_count=1;hardware_sample_age_ms=") {
            break;
        }
        assert!(Instant::now() < deadline, "no fresh hardware sample: {current}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(test)]
#[test]
fn kgw_gpu_query_times_out_and_reaps_its_own_child() {
    use std::time::Duration;
    const FIXTURE: &str = "KGW_TEST_STALLED_GPU_QUERY";
    if std::env::var_os(FIXTURE).is_some() {
        std::thread::sleep(Duration::from_secs(5));
        return;
    }
    let mut command = Command::new(std::env::current_exe().expect("test binary"));
    command.arg("kgw_gpu_query_times_out_and_reaps_its_own_child").env(FIXTURE, "1");
    let error = kgw_run_gpu_probe_v2(command, Duration::from_millis(150))
        .expect_err("stalled inventory command must time out");
    assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
}

#[cfg(test)]
#[test]
fn kgw_test_self_worker_hold() {
    if std::env::var_os("KGW_TEST_SELF_WORKER_CHILD").is_none() {
        return;
    }

    let role = std::env::var("KGW_TEST_SELF_WORKER_ROLE").unwrap_or_else(|_| "node".to_string());
    let network =
        std::env::var("KGW_TEST_SELF_WORKER_NETWORK").unwrap_or_else(|_| "mainnet".to_string());

    let stdout = std::env::var("KGW_TEST_SELF_WORKER_STDOUT")
        .unwrap_or_else(|_| format!("test-self-worker stdout role={role} network={network}"));
    let stderr = std::env::var("KGW_TEST_SELF_WORKER_STDERR")
        .unwrap_or_else(|_| format!("test-self-worker stderr role={role} network={network}"));

    // Serial libtest writes its test name without a line terminator. Finish
    // that harness line before emitting fixture bytes on the real pipe.
    println!("\n{stdout}");
    eprintln!("{stderr}");

    let control_path = std::env::var("KGW_TEST_SELF_WORKER_CONTROL_PATH")
        .expect("test self-worker control path must be set");
    let stop_request_path = std::env::var("KGW_TEST_SELF_WORKER_STOP_REQUEST_PATH")
        .expect("test self-worker stop request path must be set");
    let stop_outcome_path = std::env::var("KGW_TEST_SELF_WORKER_STOP_OUTCOME_PATH")
        .expect("test self-worker stop outcome path must be set");
    let parent_identity = KgwProcessIdentityV1 {
        pid: std::env::var("KGW_TEST_SELF_WORKER_PARENT_PID")
            .expect("test self-worker parent PID must be set")
            .parse()
            .expect("test self-worker parent PID must be valid"),
        start_time: std::env::var("KGW_TEST_SELF_WORKER_PARENT_START_TIME")
            .expect("test self-worker parent start time must be set")
            .parse()
            .expect("test self-worker parent start time must be valid"),
        executable: std::env::var("KGW_TEST_SELF_WORKER_PARENT_EXECUTABLE")
            .expect("test self-worker parent executable must be set"),
    };
    let delay_ms = std::env::var("KGW_TEST_SELF_WORKER_READY_DELAY_MS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or_default();
    std::thread::sleep(std::time::Duration::from_millis(delay_ms));
    let evidence = format!(
        "{{\"version\":1,\"outcome\":\"READY\",\"runtimeRole\":\"{}\",\"network\":\"{}\",\"evidence\":\"test-role-ready\",\"error\":null}}",
        role, network
    );
    let evidence: serde_json::Value =
        serde_json::from_str(&evidence).expect("test READY must be typed JSON");
    kgw_worker_atomic_write_json_v1(std::path::Path::new(&control_path), &evidence)
        .expect("test self-worker must publish READY");
    if let Some(exit_after_ready_ms) = std::env::var("KGW_TEST_SELF_WORKER_EXIT_AFTER_READY_MS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
    {
        if let Some(ack_path) = std::env::var_os("KGW_TEST_SELF_WORKER_EXIT_AFTER_READY_ACK_PATH") {
            let ack_path = std::path::PathBuf::from(ack_path);
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !ack_path.is_file() {
                if std::time::Instant::now() >= deadline {
                    eprintln!(
                        "test-self-worker timed out waiting for parent READY acknowledgement"
                    );
                    std::process::exit(18);
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let _ = std::fs::remove_file(&ack_path);
        }
        std::thread::sleep(std::time::Duration::from_millis(exit_after_ready_ms));
        eprintln!("test-self-worker official runtime terminated after READY");
        std::process::exit(17);
    }

    loop {
        let parent_alive =
            kgw_process_identity_for_worker_v1(parent_identity.pid).is_ok_and(|identity| {
                identity.start_time == parent_identity.start_time
                    && identity.executable == parent_identity.executable
            });
        if !parent_alive {
            println!("test-self-worker parent lost; official shutdown joined");
            eprintln!("test-self-worker parent lost stderr");
            return;
        }
        if std::path::Path::new(&stop_request_path).is_file() {
            let request = std::fs::read_to_string(&stop_request_path)
                .expect("test self-worker must read Stop request");
            let request: serde_json::Value =
                serde_json::from_str(&request).expect("test Stop request must be typed JSON");
            assert_eq!(request["version"], 1);
            assert_eq!(request["command"], "STOP");
            assert_eq!(request["runtimeRole"], role);
            assert_eq!(request["network"], network);
            assert_eq!(
                request["workerPid"].as_u64(),
                Some(u64::from(std::process::id()))
            );
            let _ = std::fs::remove_file(&stop_request_path);
            if std::env::var_os("KGW_TEST_SELF_WORKER_HANG_ON_STOP").is_none() {
                println!("test-self-worker final official stdout");
                eprintln!("test-self-worker final official stderr");
                if std::env::var_os("KGW_TEST_SELF_WORKER_TIMEOUT_ON_STOP").is_some() {
                    let (shutdown_tx, shutdown_rx) = std::sync::mpsc::sync_channel(1);
                    let _shutdown_thread = std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_secs(60));
                        let _ = shutdown_tx.send(());
                    });
                    assert!(matches!(
                        shutdown_rx.recv_timeout(std::time::Duration::from_millis(5)),
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                    ));
                    let outcome = serde_json::json!({
                        "version": 1,
                        "outcome": "FAILED",
                        "runtimeRole": role,
                        "network": network,
                        "workerPid": std::process::id(),
                        "allOwnedComponentsTerminal": false,
                        "evidence": null,
                        "error": "official shutdown exceeded child budget;timeout_ms=5",
                    });
                    kgw_worker_atomic_write_json_v1(
                        std::path::Path::new(&stop_outcome_path),
                        &outcome,
                    )
                    .expect("test self-worker must atomically publish timeout FAILED");
                    loop {
                        std::thread::park_timeout(std::time::Duration::from_secs(60));
                    }
                }
                if std::env::var_os("KGW_TEST_SELF_WORKER_BRIDGE_LISTENER_FAIL_ON_STOP").is_some() {
                    let marker_path = std::env::var_os(
                        "KGW_TEST_SELF_WORKER_OWNED_NODE_STOP_MARKER_PATH",
                    )
                    .expect("in-process bridge fixture must provide owned Node Stop marker path");
                    std::fs::write(marker_path, "owned Node graceful Stop attempted")
                        .expect("in-process bridge fixture must mark owned Node Stop attempt");
                    let outcome = serde_json::json!({
                        "version": 1,
                        "outcome": "FAILED",
                        "runtimeRole": role,
                        "network": network,
                        "workerPid": std::process::id(),
                        "allOwnedComponentsTerminal": false,
                        "evidence": null,
                        "error": "component=bridge-listener-0;listener terminality not proven after join failure",
                    });
                    kgw_worker_atomic_write_json_v1(
                        std::path::Path::new(&stop_outcome_path),
                        &outcome,
                    )
                    .expect("in-process bridge fixture must atomically publish nonterminal FAILED");
                    loop {
                        std::thread::park_timeout(std::time::Duration::from_secs(60));
                    }
                }
                let fail_on_stop = std::env::var_os("KGW_TEST_SELF_WORKER_FAIL_ON_STOP").is_some();
                let outcome = serde_json::json!({
                    "version": 1,
                    "outcome": if fail_on_stop { "FAILED" } else { "STOPPED" },
                    "runtimeRole": role,
                    "network": network,
                    "workerPid": std::process::id(),
                    "allOwnedComponentsTerminal": true,
                    "evidence": if fail_on_stop { None } else { Some("test-official-shutdown-joined") },
                    "error": if fail_on_stop { Some("test official shutdown failure") } else { None },
                });
                kgw_worker_atomic_write_json_v1(std::path::Path::new(&stop_outcome_path), &outcome)
                    .expect("test self-worker must atomically publish STOPPED");
                return;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[cfg(test)]
#[test]
fn kgw_test_self_worker_fail() {
    if std::env::var_os("KGW_TEST_SELF_WORKER_FAIL_CHILD").is_none() {
        return;
    }

    let role = std::env::var("KGW_TEST_SELF_WORKER_ROLE").unwrap_or_else(|_| "node".to_string());
    let network =
        std::env::var("KGW_TEST_SELF_WORKER_NETWORK").unwrap_or_else(|_| "mainnet".to_string());
    let line = std::env::var("KGW_TEST_SELF_WORKER_FAIL_STDERR").unwrap_or_else(|_| {
        format!("test-self-worker forced failure role={role} network={network}")
    });

    println!("test-self-worker failing stdout role={role} network={network}");
    eprintln!("{line}");
    std::process::exit(1);
}

#[cfg(test)]
#[test]
fn kgw_test_self_worker_delayed_fail() {
    if std::env::var_os("KGW_TEST_SELF_WORKER_DELAYED_FAIL_CHILD").is_none() {
        return;
    }

    let role = std::env::var("KGW_TEST_SELF_WORKER_ROLE").unwrap_or_else(|_| "node".to_string());
    let network =
        std::env::var("KGW_TEST_SELF_WORKER_NETWORK").unwrap_or_else(|_| "mainnet".to_string());
    let line = std::env::var("KGW_TEST_SELF_WORKER_DELAYED_FAIL_STDERR")
        .unwrap_or_else(|_| "delayed startup failure".to_string());
    let control_path = std::env::var("KGW_TEST_SELF_WORKER_CONTROL_PATH")
        .expect("test self-worker control path must be set");

    std::thread::sleep(std::time::Duration::from_millis(1_100));
    let message = serde_json::json!({
        "version": 1,
        "outcome": "FAILED",
        "runtimeRole": role,
        "network": network,
        "evidence": null,
        "error": line,
    });
    kgw_worker_atomic_write_json_v1(std::path::Path::new(&control_path), &message)
        .expect("test self-worker must publish FAILED");

    loop {
        std::thread::sleep(std::time::Duration::from_secs(10));
    }
}


#[cfg(test)]
mod v66_network_policy {
    use super::*;
    #[test]
    fn tn14_is_explicit_and_isolated() {
        let n = kaspa_gateway_rk_node::KgwNetwork::parse("testnet-14").unwrap();
        assert!(kgw_validate_network_start_policy(n, None).is_err());
        assert!(kgw_validate_network_start_policy(n, Some(false)).is_err());
        assert!(kgw_validate_network_start_policy(n, Some(true)).is_ok());
        let mut keys = std::collections::HashSet::new();
        for p in &kaspa_gateway_rk_bridge::network_profiles::NETWORKS {
            for role in ["node", "bridge"] { assert!(keys.insert(kgw_worker_key(role,p.key))); }
        }
        assert_eq!(keys.len(),8);
    }
}
