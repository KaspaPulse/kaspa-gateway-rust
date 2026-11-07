// Read-only live Mainnet RPC; temporary loopback bridge; no miners or CPU mining.
#![cfg(feature = "official-kaspa-runtime-mainline")]
use kaspa_gateway_rk_bridge::{
    BridgeRuntimeMode, BridgeRuntimeNetwork, BridgeRuntimeSettings, EffectiveBridgeSettings,
    bridge_service_event_from_settings_v1, start_official_bridge_owner_thread_ready_v1,
    validate_bridge_live_exposure_v1,
};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::time::Duration;

#[test]
fn scoped_mainnet_loopback_bridge_ready_then_rollback() {
    assert_eq!(
        std::env::var("KGW_R26_ALLOW_LIVE_LOOPBACK_BRIDGE_CANARY").as_deref(),
        Ok("1"),
        "OWNER_SCOPED_CANARY_OPTIN_REQUIRED"
    );
    let stratum = "127.0.0.1:19766";
    let metrics = "127.0.0.1:22114";
    for addr in [stratum, metrics] {
        drop(TcpListener::bind(addr).expect("PORT_PREEXISTING"));
    }
    let event = bridge_service_event_from_settings_v1(BridgeRuntimeSettings {
        network: "mainnet".to_string(),
        mode: BridgeRuntimeMode::OfficialExternalNode,
        stratum_listen: Some(stratum.into()),
        prometheus_listen: Some(metrics.into()),
        kaspa_rpc_endpoint: Some("127.0.0.1:16110".into()),
        internal_cpu_miner: Default::default(),
        explicit_runtime_opt_in: true,
    })
    .expect("EFFECTIVE_EVENT");
    let mut policy = EffectiveBridgeSettings::for_network(BridgeRuntimeNetwork::Mainnet);
    policy.global = event.effective_global.clone();
    policy.instances = vec![event.effective_instance.clone()];
    validate_bridge_live_exposure_v1(&policy, &event.stratum_listen, None)
        .expect("NO_LAN_WILDCARD_OR_PUBLIC_LISTENER");
    assert!(!event.internal_cpu_miner.enabled);
    let (handle, ready) =
        start_official_bridge_owner_thread_ready_v1(event).expect("REAL_MAINNET_RPC_BRIDGE_READY");
    assert_eq!(ready.network, BridgeRuntimeNetwork::Mainnet);
    assert_eq!(ready.rpc_network, "mainnet");
    assert_eq!(ready.rpc_endpoint, "127.0.0.1:16110");
    assert_eq!(ready.listener, stratum);
    assert_eq!(ready.prometheus_listener.as_deref(), Some(metrics));
    for addr in [stratum, metrics] {
        let socket: SocketAddr = addr.parse().unwrap();
        drop(
            TcpStream::connect_timeout(&socket, Duration::from_secs(2))
                .expect("REAL_BRIDGE_LISTENER_NOT_ACCEPTING"),
        );
    }
    println!("R26_REAL_MAINNET_BRIDGE_LOCAL_CANARY_READY no_ASIC=true no_cpu_mining=true");
    handle.join().expect("BRIDGE_STOP_AND_JOIN");
    std::thread::sleep(Duration::from_millis(500));
    for addr in [stratum, metrics] {
        drop(TcpListener::bind(addr).expect("LOOPBACK_PORT_NOT_RELEASED"));
    }
    println!("R26_REAL_MAINNET_BRIDGE_CANARY_ROLLBACK_PASS listeners_released=2");
}
