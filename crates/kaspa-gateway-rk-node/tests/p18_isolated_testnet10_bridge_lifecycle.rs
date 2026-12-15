//! P18 QA-only: actual embedded Testnet10 node/bridge owner, no mining or peers.
#![cfg(feature = "official-kaspa-runtime-mainline")]
use kaspa_gateway_rk_node::{KgwNetwork, KgwRealOwnerRuntime, NodeSettings, kgw_probe_remote_rpc_once_v1};
use kaspa_gateway_rk_node::kgw_real_owner_runtime::kgw_qa_peer_observation_v1;
use std::{net::TcpListener, path::Path, panic::{catch_unwind, AssertUnwindSafe}, time::Instant};

const ROOT: &str = r"D:\KGW-V53-BRIDGE-IO-HARDENING\P18-ISOLATED-TN10-QA";
const RPC: &str = "127.0.0.1:36210";
const P2P: &str = "127.0.0.1:36211";
const BORSH: &str = "127.0.0.1:37210";
const JSON: &str = "127.0.0.1:38210";
const NO_STRATUM: &str = "127.0.0.1:39766";
const NO_PROM: &str = "127.0.0.1:12114";
fn ports_free() {
    for addr in [RPC,P2P,BORSH,JSON,NO_STRATUM,NO_PROM] {
        drop(TcpListener::bind(addr).expect("QA_PORT_OCCUPIED"));
    }
}
#[test]
fn actual_embedded_tn10_node_and_bridge_start_stop() {
    assert_eq!(std::env::var("KGW_P18_ISOLATED_NATIVE_QA").as_deref(), Ok("V53_LOOPBACK_NO_MINING"));
    assert_eq!(std::env::var("COMPUTERNAME").unwrap().to_ascii_uppercase(),"KASPAGATEWAY");
    assert!(!Path::new(ROOT).exists(),"QA database already exists; preserve prior evidence");
    ports_free();
    std::fs::create_dir(ROOT).expect("create isolated QA root");
    let mut s=NodeSettings::from_strings("testnet10".into(),"integrated-inproc".into(),"official-inprocess-node".into()).unwrap();
    s.app_dir_name=Path::new(ROOT).join("node").to_string_lossy().into_owned();
    let mut e=s.effective_node.clone();
    e.p2p_listen=Some(P2P.into());
    e.rpc_listen=RPC.into();
    e.rpc_listen_borsh=Some(BORSH.into());
    e.rpc_listen_json=Some(JSON.into());
    e.outbound_target=0;
    e.inbound_limit=0;
    e.disable_dns_seeding=true;
    e.disable_upnp=true;
    e.external_ip=None;
    e.connect_peers.clear();
    e.add_peers.clear();
    e.unsafe_rpc=false;
    e.enable_unsynced_mining=false;
    e.reset_db=false;
    e.no_log_files=true;
    e.ram_scale=0.5;
    e.async_threads=2;
    e.perf_metrics=false;
    s.apply_effective_node_settings(e).expect("isolated effective settings");
    s.stratum_listen=NO_STRATUM.into();
    assert!(!s.bridge_internal_cpu_miner);
    let owner=KgwRealOwnerRuntime::new();
    let begin=Instant::now();
    let result=catch_unwind(AssertUnwindSafe(||{
        let state=owner.start_node_owner_session(&s).expect("actual native node and bridge startup");
        assert!(state.owner_thread_alive && state.official_core_running && state.bridge_owner_active);
        let rpc=kgw_probe_remote_rpc_once_v1(KgwNetwork::Testnet10,RPC).expect("actual network identity");
        assert_eq!(rpc.observed_network_id,rpc.expected_network_id);
        let peer=kgw_qa_peer_observation_v1(KgwNetwork::Testnet10,RPC).expect("peer observation");
        assert_eq!(peer.connected_peers,0);
        assert_eq!(peer.outbound_peers,0);
        assert_eq!(peer.ibd_peers,0);
        for addr in [NO_STRATUM,NO_PROM] {drop(TcpListener::bind(addr).expect("unexpected testnet listener"));}
        println!("P18_ACTUAL_EMBEDDED_BRIDGE_READY network={} version={} synced={} peers={} mining=false elapsed_ms={}",rpc.observed_network_id,rpc.server_version,rpc.is_synced,peer.connected_peers,begin.elapsed().as_millis());
    }));
    let stop=Instant::now();
    let stopped=owner.stop_network(KgwNetwork::Testnet10).expect("graceful bridge then node shutdown");
    assert!(!stopped.owner_thread_alive && !stopped.official_core_running && !stopped.bridge_owner_active);
    ports_free();
    assert!(Path::new(&s.app_dir_name).is_dir());
    println!("P18_ACTUAL_EMBEDDED_BRIDGE_STOP_JOIN_OK ports_released=true isolated_db_preserved=true elapsed_ms={}",stop.elapsed().as_millis());
    if let Err(p)=result {std::panic::resume_unwind(p);}
}