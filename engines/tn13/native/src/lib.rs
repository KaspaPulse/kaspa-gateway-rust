//! One engine per desktop worker. No Rust allocation or handle crosses the DLL boundary.
use kaspa_gateway_rk_bridge as bridge;
use kaspa_gateway_rk_node::{KgwNetwork, KgwRealOwnerRuntime, NodeSettings};
use std::sync::Mutex;
type Request = (
    Option<NodeSettings>,
    Option<(
        bridge::EffectiveBridgeSettings,
        bridge::BridgeInternalCpuMinerSettings,
    )>,
);
static SESSION: Mutex<Option<Session>> = Mutex::new(None);
#[derive(Default)]
struct Session {
    node: Option<KgwRealOwnerRuntime>,
    bridges: Vec<bridge::BridgeOwnerRuntimeHandle>,
    observer: Option<bridge::observation::RuntimeObserver>,
}
impl Session {
    fn start(&mut self, (node, bridge): Request) -> Result<String, String> {
        let mut ready = String::new();
        let mut rpc = None;
        if let Some(settings) = node {
            if settings.network != KgwNetwork::Testnet13
                || settings.bridge_internal_cpu_miner
                || settings.bridge_kind.as_str() != "disable"
            {
                return Err("invalid TN13 node owner".into());
            }
            let runtime = KgwRealOwnerRuntime::new();
            let status = runtime
                .start_node_owner_session(&settings)
                .map_err(|e| e.to_string())?;
            self.node = Some(runtime);
            if !status.official_core_running {
                return Err(status.last_message);
            }
            ready = status.last_message;
            rpc = Some(settings.rpc_endpoint);
        }
        let network = bridge::BridgeRuntimeNetwork::Testnet13;
        let role = if let Some((settings, miner)) = bridge {
            let mode = if rpc.is_some() {
                bridge::BridgeRuntimeMode::OfficialInProcessNode
            } else {
                bridge::BridgeRuntimeMode::OfficialExternalNode
            };
            let events = settings
                .into_service_events(network, mode, miner, rpc.as_deref())
                .map_err(|e| e.to_string())?;
            if events.len() != 1 || !events[0].stratum_listen.is_empty() {
                return Err("TN13 requires RPC-only bridge".into());
            }
            rpc = Some(events[0].kaspa_rpc_endpoint.clone());
            let (owners, attested) =
                bridge::start_official_bridge_owners_ready_v1(events).map_err(|e| e.to_string())?;
            self.bridges = owners;
            if attested.len() != 1
                || attested[0].rpc_network != "testnet-13"
                || attested[0].listener_count() != 0
            {
                return Err("TN13 readiness mismatch".into());
            }
            ready = format!(
                "node_attachment=ready;listener_count=0;listeners_ready=0;{}",
                attested[0].to_attestation()
            );
            "bridge"
        } else {
            "node"
        };
        self.observer = Some(bridge::observation::start_runtime_observer(
            network,
            role,
            rpc.as_deref().ok_or("missing owner")?,
        )?);
        Ok(ready)
    }
    fn stop(&mut self) -> Result<String, String> {
        let mut errors = Vec::new();
        if let Some(o) = self.observer.take() {
            if let Err(e) = o.stop_and_join() {
                errors.push(e.to_string())
            }
        }
        for h in self.bridges.drain(..) {
            if h.join().is_err() {
                errors.push("bridge shutdown unconfirmed".into())
            }
        }
        if let Some(n) = self.node.take() {
            match n.stop_network(KgwNetwork::Testnet13) {
                Ok(s)
                    if !s.official_core_running
                        && !s.owner_thread_alive
                        && !s.bridge_owner_active =>
                {
                    ()
                }
                _ => errors.push("node shutdown unconfirmed".into()),
            }
        }
        if errors.is_empty() {
            Ok("TN13 owners stopped".into())
        } else {
            Err(errors.join(" | "))
        }
    }
}
fn dispatch(op: u32, input: &[u8]) -> Result<String, String> {
    let mut lock = SESSION.lock().map_err(|_| "TN13 session poisoned")?;
    match op {
        1 if lock.is_none() => {
            let req = serde_json::from_slice(input).map_err(|_| "invalid TN13 request")?;
            let mut s = Session::default();
            match s.start(req) {
                Ok(ready) => {
                    *lock = Some(s);
                    Ok(ready)
                }
                Err(e) => {
                    s.stop()?;
                    Err(e)
                }
            }
        }
        2 => {
            let s = lock.as_ref().ok_or("no TN13 session")?;
            if s.bridges.iter().any(|h| h.is_finished()) {
                return Err("TN13 bridge exited".into());
            }
            if let Some(n) = &s.node {
                if let Some(e) = n
                    .terminal_failure(KgwNetwork::Testnet13)
                    .map_err(|e| e.to_string())?
                {
                    return Err(e.to_string());
                }
            }
            Ok(String::new())
        }
        3 => lock.take().ok_or("no TN13 session")?.stop(),
        _ => Err("invalid TN13 transition".into()),
    }
}
/// # Safety
/// The caller owns distinct readable input and writable output buffers for the call.
/// Returns signed length, negative for errors, or i32::MIN for invalid buffers.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn kgw_tn13_v1(
    op: u32,
    ptr: *const u8,
    len: usize,
    out: *mut u8,
    cap: usize,
) -> i32 {
    if ptr.is_null() || out.is_null() || len > 4194304 || cap < 65536 {
        return i32::MIN;
    }
    let result =
        std::panic::catch_unwind(|| dispatch(op, unsafe { std::slice::from_raw_parts(ptr, len) }));
    let (sign, msg) = match result {
        Ok(Ok(s)) => (1, s),
        Ok(Err(e)) => (-1, e),
        Err(_) => (-1, "TN13 engine panic".into()),
    };
    if msg.len() > 65535 || (sign < 0 && msg.is_empty()) {
        return i32::MIN;
    }
    unsafe { std::ptr::copy_nonoverlapping(msg.as_ptr(), out, msg.len()) };
    sign * msg.len() as i32
}
