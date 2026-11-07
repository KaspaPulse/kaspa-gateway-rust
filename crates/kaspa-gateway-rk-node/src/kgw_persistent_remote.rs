//! Explicit read-only persistent Kaspa gRPC Remote session.
//! One process-wide owner; no local core, miner, wallet, scheduler or firewall mutation.
//! A retained official gRPC client is polled for network identity; outage sets
//! attached=false immediately and reconnects with the *same* endpoint/network.
//! Identity mismatch is terminal fail-closed until explicit Stop/Start.
use crate::kgw_service_controller::KgwNetwork;
use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize)]
pub struct KgwPersistentRemoteStatusV1 {
    pub network: String,
    pub endpoint: String,
    pub state: String,
    pub attached: bool,
    pub network_verified: bool,
    pub generation: u64,
    pub successful_heartbeats: u64,
    pub reconnections: u64,
    pub connection_failures: u64,
    pub last_verified_at_ms: u128,
    pub server_version: Option<String>,
    pub last_error: Option<String>,
    pub local_core_started: bool,
    pub mining_enabled: bool,
    pub persistent_connection: bool,
}

struct Session {
    status: Arc<Mutex<KgwPersistentRemoteStatusV1>>,
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

#[derive(Default)]
struct Owner {
    current: Option<Session>,
    stopping: bool,
}
static OWNER: OnceLock<Mutex<Owner>> = OnceLock::new();
fn owner() -> &'static Mutex<Owner> {
    OWNER.get_or_init(|| Mutex::new(Owner::default()))
}
fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}
fn expected_id(network: KgwNetwork) -> Option<&'static str> {
    match network {
        KgwNetwork::Mainnet => Some("mainnet"),
        KgwNetwork::Testnet10 => Some("testnet-10"),
        KgwNetwork::Testnet13 => None,
    }
}
fn set(
    shared: &Arc<Mutex<KgwPersistentRemoteStatusV1>>,
    f: impl FnOnce(&mut KgwPersistentRemoteStatusV1),
) {
    if let Ok(mut state) = shared.lock() {
        f(&mut state);
    }
}
fn snapshot(
    s: &Arc<Mutex<KgwPersistentRemoteStatusV1>>,
) -> Result<KgwPersistentRemoteStatusV1, String> {
    s.lock()
        .map(|x| x.clone())
        .map_err(|_| "remote session state lock poisoned".into())
}
fn disconnected(shared: &Arc<Mutex<KgwPersistentRemoteStatusV1>>, reason: String) {
    set(shared, |s| {
        s.state = "reconnecting".into();
        s.attached = false;
        s.network_verified = false;
        s.connection_failures += 1;
        s.last_error = Some(reason);
    });
}
async fn hold_or_stop(stop: &AtomicBool, millis: u64) -> bool {
    for _ in 0..(millis / 100).max(1) {
        if stop.load(Ordering::Acquire) {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    !stop.load(Ordering::Acquire)
}
fn valid_endpoint(endpoint: &str) -> Result<String, String> {
    // Reuse the same strict parser as the one-shot official RPC check.
    crate::kgw_real_owner_runtime::kgw_validate_remote_rpc_target_v1(endpoint)
        .map_err(|e| e.to_string())
}

#[cfg(feature = "official-kaspa-runtime-mainline")]
fn run_worker(
    network: KgwNetwork,
    target: String,
    shared: Arc<Mutex<KgwPersistentRemoteStatusV1>>,
    stop: Arc<AtomicBool>,
) {
    use kaspa_rpc_core_mainline::api::rpc::RpcApi;
    let Some(expected) = expected_id(network) else {
        return;
    };
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        disconnected(&shared, "unable to create native RPC runtime".into());
        return;
    };
    let terminal_state = Arc::clone(&shared);
    rt.block_on(async move {
        let mut previously_attached = false;
        loop {
            if stop.load(Ordering::Acquire) {
                break;
            }
            let uri = format!("grpc://{target}");
            // Fast bounded numeric TCP reachability; never substitute this for RPC identity.
            if let Ok(addr) = target.parse::<std::net::SocketAddr>() {
                match tokio::time::timeout(
                    Duration::from_secs(2),
                    tokio::net::TcpStream::connect(addr),
                )
                .await
                {
                    Ok(Ok(socket)) => drop(socket),
                    other => {
                        disconnected(&shared, format!("numeric RPC TCP unavailable: {other:?}"));
                        if !hold_or_stop(&stop, 500).await {
                            break;
                        }
                        continue;
                    }
                }
            }
            let connection = tokio::time::timeout(
                Duration::from_secs(5),
                kaspa_grpc_client_mainline::GrpcClient::connect(uri),
            )
            .await;
            let client = match connection {
                Ok(Ok(c)) => c,
                Ok(Err(error)) => {
                    disconnected(
                        &shared,
                        format!("official RPC connect unavailable: {error}"),
                    );
                    if !hold_or_stop(&stop, 500).await {
                        break;
                    }
                    continue;
                }
                Err(_) => {
                    disconnected(
                        &shared,
                        "official RPC connect timed out after 5 seconds".into(),
                    );
                    if !hold_or_stop(&stop, 500).await {
                        break;
                    }
                    continue;
                }
            };
            // The *same official client* survives across heartbeat RPC calls.
            loop {
                if stop.load(Ordering::Acquire) {
                    break;
                }
                let reply =
                    tokio::time::timeout(Duration::from_secs(3), client.get_server_info()).await;
                match reply {
                    Ok(Ok(info)) => {
                        let observed = info.network_id.to_string();
                        if observed != expected {
                            set(&shared, |s| {
                                s.state = "identity_mismatch".into();
                                s.attached = false;
                                s.network_verified = false;
                                s.last_error =
                                    Some(format!("expected {expected}, observed {observed}"));
                            });
                            // Security identity mismatch is terminal, not an automatic retry.
                            return;
                        }
                        let version = info.server_version.to_string();
                        set(&shared, |s| {
                            if !s.attached {
                                if previously_attached {
                                    s.reconnections += 1;
                                }
                                s.generation += 1;
                            }
                            s.state = "attached".into();
                            s.attached = true;
                            s.network_verified = true;
                            s.successful_heartbeats += 1;
                            s.last_verified_at_ms = now_ms();
                            s.server_version = Some(version);
                            s.last_error = None;
                        });
                        previously_attached = true;
                        if !hold_or_stop(&stop, 1000).await {
                            break;
                        }
                    }
                    other => {
                        disconnected(
                            &shared,
                            format!("official RPC heartbeat unavailable: {other:?}"),
                        );
                        break;
                    }
                }
            }
            if !hold_or_stop(&stop, 500).await {
                break;
            }
        }
    });
    set(&terminal_state, |s| {
        s.attached = false;
        s.network_verified = false;
        if s.state != "identity_mismatch" {
            s.state = "stopped".into();
        }
    });
}

#[cfg(not(feature = "official-kaspa-runtime-mainline"))]
fn run_worker(
    _network: KgwNetwork,
    _target: String,
    shared: Arc<Mutex<KgwPersistentRemoteStatusV1>>,
    _stop: Arc<AtomicBool>,
) {
    disconnected(
        &shared,
        "official-kaspa-runtime-mainline feature required".into(),
    );
}

pub fn kgw_persistent_remote_start_v1(
    network: KgwNetwork,
    endpoint: &str,
) -> Result<KgwPersistentRemoteStatusV1, String> {
    if expected_id(network).is_none() {
        return Err("Testnet13 Remote session is not qualified".into());
    }
    let target = valid_endpoint(endpoint)?;
    let mut locked = owner().lock().map_err(|_| "remote owner lock poisoned")?;
    if locked.current.is_some() || locked.stopping {
        return Err("remote session already owned; explicit Stop required".into());
    }
    let status = Arc::new(Mutex::new(KgwPersistentRemoteStatusV1 {
        network: network.as_str().into(),
        endpoint: target.clone(),
        state: "connecting".into(),
        attached: false,
        network_verified: false,
        generation: 0,
        successful_heartbeats: 0,
        reconnections: 0,
        connection_failures: 0,
        last_verified_at_ms: 0,
        server_version: None,
        last_error: None,
        local_core_started: false,
        mining_enabled: false,
        persistent_connection: true,
    }));
    let stop = Arc::new(AtomicBool::new(false));
    let thread_shared = Arc::clone(&status);
    let thread_stop = Arc::clone(&stop);
    let thread = std::thread::Builder::new()
        .name("kgw-remote-rpc-session".into())
        .spawn(move || run_worker(network, target, thread_shared, thread_stop))
        .map_err(|e| format!("cannot start remote session thread: {e}"))?;
    let result = snapshot(&status)?;
    locked.current = Some(Session {
        status,
        stop,
        thread,
    });
    Ok(result)
}

pub fn kgw_persistent_remote_status_v1() -> Result<Option<KgwPersistentRemoteStatusV1>, String> {
    let locked = owner().lock().map_err(|_| "remote owner lock poisoned")?;
    locked
        .current
        .as_ref()
        .map(|s| snapshot(&s.status))
        .transpose()
}

pub fn kgw_persistent_remote_stop_v1() -> Result<KgwPersistentRemoteStatusV1, String> {
    let session = {
        let mut locked = owner().lock().map_err(|_| "remote owner lock poisoned")?;
        if locked.stopping {
            return Err("remote stop already in progress".into());
        }
        let session = locked.current.take().ok_or("remote session not started")?;
        locked.stopping = true;
        session
    };
    session.stop.store(true, Ordering::Release);
    let join = session.thread.join();
    let result = snapshot(&session.status);
    let mut locked = owner().lock().map_err(|_| "remote owner lock poisoned")?;
    locked.stopping = false;
    if join.is_err() {
        return Err("remote RPC session thread panicked; no verified Stop".into());
    }
    let mut status = result?;
    status.state = "stopped".into();
    status.attached = false;
    status.network_verified = false;
    status.persistent_connection = false;
    Ok(status)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strict_target_and_network_policy() {
        assert!(valid_endpoint("127.0.0.1:16110").is_ok());
        for s in [
            "",
            "http://127.0.0.1:80",
            "127.0.0.1:0",
            "bad host:123",
            "127.0.0.1:65536",
        ] {
            assert!(valid_endpoint(s).is_err(), "{s}");
        }
        assert!(expected_id(KgwNetwork::Testnet13).is_none());
    }
    #[test]
    fn fail_closed_state_never_claims_connected() {
        let s = Arc::new(Mutex::new(KgwPersistentRemoteStatusV1 {
            network: "mainnet".into(),
            endpoint: "127.0.0.1:16110".into(),
            state: "attached".into(),
            attached: true,
            network_verified: true,
            generation: 1,
            successful_heartbeats: 1,
            reconnections: 0,
            connection_failures: 0,
            last_verified_at_ms: 1,
            server_version: Some("2.1.0".into()),
            last_error: None,
            local_core_started: false,
            mining_enabled: false,
            persistent_connection: true,
        }));
        disconnected(&s, "simulated remote outage".into());
        let v = snapshot(&s).unwrap();
        assert!(!v.attached && !v.network_verified && v.connection_failures == 1);
        assert_eq!(v.state, "reconnecting");
        assert!(!v.local_core_started && !v.mining_enabled);
    }
}
