//! Read-only observations from the exact embedded runtime family.
//! Process/startup ownership is deliberately separate from RPC and mining activity.
use crate::{BridgeRuntimeFamily, BridgeRuntimeNetwork};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

pub const OBSERVATION_PREFIX: &str = "KGW_RUNTIME_OBSERVATION_V1 ";
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuntimeObservation {
    pub version: u8,
    pub role: String,
    pub network: String,
    pub worker_pid: u32,
    pub rpc_ready: bool,
    pub synced: Option<bool>,
    pub virtual_daa_score: Option<u64>,
    /// Legacy counter names refer to the selected internal miner; backend distinguishes CPU/CUDA.
    #[serde(default)]
    pub miner_backend: Option<String>,
    pub cpu_enabled: bool,
    pub cpu_hashes_tried: Option<u64>,
    pub cpu_blocks_submitted: Option<u64>,
    // Upstream increments blocks_accepted only after a BLUE-in-DAG confirmation.
    pub cpu_blocks_confirmed_blue: Option<u64>,
    pub cpu_hashrate_hs: Option<f64>,
    pub error: Option<String>,
}
type CpuReader = Arc<dyn Fn() -> (u64, u64, u64) + Send + Sync>;
static CPU_READERS: OnceLock<Mutex<HashMap<&'static str, (&'static str, CpuReader)>>> = OnceLock::new();
#[cfg(all(
    feature = "rkstratum_cpu_miner",
    any(
        feature = "official-kaspa-runtime-mainline",
        feature = "official-kaspa-runtime-tn13"
    )
))]
pub(crate) fn set_cpu_reader(network: BridgeRuntimeNetwork, reader: CpuReader) {
    set_miner_reader(network, "cpu", reader);
}
#[cfg(all(feature = "rkstratum_cpu_miner", any(feature = "official-kaspa-runtime-mainline", feature = "official-kaspa-runtime-tn13")))]
pub(crate) fn set_miner_reader(network: BridgeRuntimeNetwork, backend: &'static str, reader: CpuReader) {
    if let Ok(mut readers) = CPU_READERS.get_or_init(Default::default).lock() { readers.insert(network.as_str(), (backend, reader)); }
}
/// A reader may not outlive the exact runtime owner that registered it.
/// This is deliberately separate from the old compatibility setter.
#[cfg(all(feature = "rkstratum_cpu_miner", feature = "official-kaspa-runtime-mainline"))]
pub(crate) struct MinerReaderLease {
    network: &'static str,
    reader: CpuReader,
}

#[cfg(all(feature = "rkstratum_cpu_miner", feature = "official-kaspa-runtime-mainline"))]
impl Drop for MinerReaderLease {
    fn drop(&mut self) {
        if let Some(registry) = CPU_READERS.get() {
            if let Ok(mut readers) = registry.lock() {
                if readers.get(self.network).is_some_and(|(_, current)| Arc::ptr_eq(current, &self.reader)) {
                    readers.remove(self.network);
                }
            }
        }
    }
}

#[cfg(all(feature = "rkstratum_cpu_miner", feature = "official-kaspa-runtime-mainline"))]
pub(crate) fn register_owned_miner_reader(
    network: BridgeRuntimeNetwork,
    backend: &'static str,
    reader: CpuReader,
) -> Result<MinerReaderLease, String> {
    let mut readers = CPU_READERS.get_or_init(Default::default).lock()
        .map_err(|_| "Miner reader registry poisoned".to_string())?;
    let key = network.as_str();
    if readers.contains_key(key) {
        return Err("A miner reader is already owned for this network".into());
    }
    readers.insert(key, (backend, Arc::clone(&reader)));
    Ok(MinerReaderLease { network: key, reader })
}

fn cpu_counts(network: BridgeRuntimeNetwork) -> Option<(&'static str, CpuReader, (u64, u64, u64))> {
    let (backend, reader) = CPU_READERS
        .get()?
        .lock()
        .ok()?
        .get(network.as_str())
        .cloned()?;
    let counts = reader();
    Some((backend, reader, counts))
}

/// The first sample from a replacement owner has no comparable prior rate.
fn observed_rate(previous: &Option<(Instant, CpuReader, u64)>, now: Instant,
    reader: &CpuReader, hashes: u64) -> Option<f64> {
    let (at, before_reader, before) = previous.as_ref()?;
    if !Arc::ptr_eq(before_reader, reader) { return None; }
    let seconds = now.checked_duration_since(*at)?.as_secs_f64();
    (seconds > 0.0 && hashes >= *before)
        .then(|| (hashes - *before) as f64 / seconds)
}
#[path="observer_owner.rs"]
mod observer_owner;
pub use observer_owner::RuntimeObserver;
pub fn start_runtime_observer(
    network: BridgeRuntimeNetwork,
    role: &str,
    endpoint: &str,
) -> Result<RuntimeObserver, String> {
    if !matches!(role, "node" | "bridge") {
        return Err("Invalid observation role".into());
    }
    let endpoint = crate::legacy_rpc_target_v1(endpoint)?;
    let (stop, receiver) = mpsc::channel();
    let role = role.to_owned();
    let owner = std::thread::Builder::new()
        .name(format!("kgw-observer-{}", network.as_str()))
        .spawn(move || {
            let mut previous: Option<(Instant, CpuReader, u64)> = None;
            loop {
                if receiver.try_recv().is_ok() {
                    break;
                }
                // A short-lived current-thread runtime also drops all RPC tasks on timeout.
                let rpc = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime.block_on(async {
                        tokio::time::timeout(
                            Duration::from_secs(2),
                            observe_rpc(network, endpoint),
                        )
                        .await
                        .map_err(|_| "RPC observation timed out".to_string())?
                    }),
                    Err(error) => Err(error.to_string()),
                };
                let now = Instant::now();
                let reading = (role == "bridge").then(|| cpu_counts(network)).flatten();
                let miner_backend = reading.as_ref().map(|v| v.0.to_owned());
                let counts = reading.as_ref().map(|v| v.2);
                let synced = rpc.as_ref().is_ok_and(|info| info.0);
                let rate = if synced {
                    reading.as_ref().and_then(|(_, reader, (hashes, _, _))|
                        observed_rate(&previous, now, reader, *hashes))
                } else {
                    None
                };
                previous = if synced {
                    reading.map(|(_, reader, (hashes, _, _))| (now, reader, hashes))
                } else { None };
                let observation = RuntimeObservation {
                    version: 1,
                    role: role.clone(),
                    network: network.as_str().into(),
                    worker_pid: std::process::id(),
                    rpc_ready: rpc.is_ok(),
                    synced: rpc.as_ref().ok().map(|info| info.0),
                    virtual_daa_score: rpc.as_ref().ok().map(|info| info.1),
                    miner_backend,
                    cpu_enabled: counts.is_some(),
                    cpu_hashes_tried: counts.map(|c| c.0),
                    cpu_blocks_submitted: counts.map(|c| c.1),
                    cpu_blocks_confirmed_blue: counts.map(|c| c.2),
                    cpu_hashrate_hs: rate,
                    error: rpc.err(),
                };
                if let Ok(json) = serde_json::to_string(&observation) {
                    // Internal typed status frame, not an official Kaspa log line.
                    // The parent routes it to monitoring ONLY before the raw-log
                    // buffer, its UI, copying, or exporting receive native output.
                    eprintln!("{OBSERVATION_PREFIX}{json}");
                }
                match receiver.recv_timeout(Duration::from_secs(2)) {
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    _ => break,
                }
            }
        })
        .map_err(|error| error.to_string())?;
    Ok(RuntimeObserver {
        stop,
        owner: Some(owner),
    })
}
async fn observe_rpc(
    network: BridgeRuntimeNetwork,
    endpoint: std::net::SocketAddr,
) -> Result<(bool, u64), String> {
    match network.family() {
        BridgeRuntimeFamily::Mainline => observe_mainline(network, endpoint).await,
        BridgeRuntimeFamily::Tn13 => observe_tn13(network, endpoint).await,
        BridgeRuntimeFamily::Pq => Err("isolated PQ observation worker required".into()),
    }
}
#[cfg(feature = "official-kaspa-runtime-mainline")]
async fn observe_mainline(
    network: BridgeRuntimeNetwork,
    endpoint: std::net::SocketAddr,
) -> Result<(bool, u64), String> {
    use kaspa_rpc_core_mainline::api::rpc::RpcApi;
    let endpoint = format!("grpc://{endpoint}");
    let client = kaspa_grpc_client_mainline::GrpcClient::connect(endpoint)
        .await
        .map_err(|e| e.to_string())?;
    let response = tokio::time::timeout(Duration::from_secs(1), client.get_server_info()).await;
    let _ = tokio::time::timeout(Duration::from_millis(500), client.disconnect()).await;
    let info = response
        .map_err(|_| "get_server_info timed out".to_string())?
        .map_err(|e| e.to_string())?;
    let expected = match network {
        BridgeRuntimeNetwork::Mainnet => "mainnet",
        BridgeRuntimeNetwork::Testnet10 => "testnet-10",
        BridgeRuntimeNetwork::Testnet13 => "testnet-13",
        BridgeRuntimeNetwork::Testnet14 => "testnet-14",
    };
    let actual = info.network_id.to_string();
    if actual != expected {
        return Err(format!(
            "RPC network mismatch: expected={expected}; actual={actual}"
        ));
    }
    Ok((info.is_synced, info.virtual_daa_score))
}
#[cfg(not(feature = "official-kaspa-runtime-mainline"))]
async fn observe_mainline(
    _network: BridgeRuntimeNetwork,
    _endpoint: std::net::SocketAddr,
) -> Result<(bool, u64), String> {
    Err("official-kaspa-runtime-mainline is not compiled".into())
}
#[cfg(feature = "official-kaspa-runtime-tn13")]
async fn observe_tn13(
    network: BridgeRuntimeNetwork,
    endpoint: std::net::SocketAddr,
) -> Result<(bool, u64), String> {
    use kaspa_rpc_core_tn13::api::rpc::RpcApi;
    let endpoint = format!("grpc://{endpoint}");
    let client = kaspa_grpc_client_tn13::GrpcClient::connect(endpoint)
        .await
        .map_err(|e| e.to_string())?;
    let response = tokio::time::timeout(Duration::from_secs(1), client.get_server_info()).await;
    let _ = tokio::time::timeout(Duration::from_millis(500), client.disconnect()).await;
    let info = response
        .map_err(|_| "get_server_info timed out".to_string())?
        .map_err(|e| e.to_string())?;
    let expected = match network {
        BridgeRuntimeNetwork::Mainnet => "mainnet",
        BridgeRuntimeNetwork::Testnet10 => "testnet-10",
        BridgeRuntimeNetwork::Testnet13 => "testnet-13",
        BridgeRuntimeNetwork::Testnet14 => "testnet-14",
    };
    let actual = info.network_id.to_string();
    if actual != expected {
        return Err(format!(
            "RPC network mismatch: expected={expected}; actual={actual}"
        ));
    }
    Ok((info.is_synced, info.virtual_daa_score))
}
#[cfg(not(feature = "official-kaspa-runtime-tn13"))]
async fn observe_tn13(
    _network: BridgeRuntimeNetwork,
    _endpoint: std::net::SocketAddr,
) -> Result<(bool, u64), String> {
    Err("official-kaspa-runtime-tn13 is not compiled".into())
}

#[cfg(test)]
mod reader_lifetime_tests {
    use super::*;

    #[test]
    fn owner_replacement_never_reuses_old_rate_baseline() {
        let first: CpuReader = Arc::new(|| (100, 0, 0));
        let second: CpuReader = Arc::new(|| (200, 0, 0));
        let t = Instant::now();
        let previous = Some((t, Arc::clone(&first), 100));
        assert_eq!(observed_rate(&previous, t + Duration::from_secs(2), &first, 200), Some(50.0));
        assert_eq!(observed_rate(&previous, t + Duration::from_secs(2), &second, 200), None);
        assert_eq!(observed_rate(&previous, t + Duration::from_secs(2), &first, 99), None);
        assert_eq!(observed_rate(&previous, t, &first, 100), None);
    }

    #[cfg(all(feature = "rkstratum_cpu_miner", feature = "official-kaspa-runtime-mainline"))]
    #[test]
    fn owned_reader_rejects_duplicate_and_removes_only_its_registration() {
        let network = BridgeRuntimeNetwork::Testnet10;
        let first: CpuReader = Arc::new(|| (100, 1, 1));
        let second: CpuReader = Arc::new(|| (200, 2, 2));
        let lease = register_owned_miner_reader(network, "cpu", Arc::clone(&first)).unwrap();
        assert!(register_owned_miner_reader(network, "cuda", Arc::clone(&second)).is_err());
        let current = cpu_counts(network).unwrap();
        assert_eq!(current.0, "cpu");
        assert!(Arc::ptr_eq(&current.1, &first));
        drop(lease);
        assert!(cpu_counts(network).is_none());
        let next = register_owned_miner_reader(network, "cuda", Arc::clone(&second)).unwrap();
        assert_eq!(cpu_counts(network).unwrap().0, "cuda");
        drop(next);
        assert!(cpu_counts(network).is_none());
    }
}
#[cfg(test)]
#[test]
fn observer_refuses_plaintext_remote_before_spawning() {
    for role in ["node", "bridge"] {
        assert!(matches!(
            start_runtime_observer(BridgeRuntimeNetwork::Mainnet, role, "192.0.2.2:16110"),
            Err(code) if code == crate::RPC_REQUIRES_MTLS
        ));
    }
}
