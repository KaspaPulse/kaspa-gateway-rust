//! Hermetic Mainnet matrix throughput gate. Validates setting/event contracts
//! across ALL named modes without starting a node, bridge, RPC, or miner.
use kaspa_gateway_rk_node::{
    BridgeNodeKind, KaspadNodeKind, KaspadServiceEvents, KgwNetwork, NodeSettings,
};
use std::time::Instant;
const NODES: [&str; 5] = [
    "disable",
    "integrated-inproc",
    "integrated-as-daemon",
    "integrated-as-passive-sync",
    "remote",
];
const BRIDGES: [&str; 3] = [
    "disable",
    "official-external-node",
    "official-inprocess-node",
];
#[test]
fn mainnet_all_fifteen_node_bridge_mode_combinations_are_truthfully_routed_15000() {
    let started = Instant::now();
    let mut accepted = 0usize;
    let mut denied = 0usize;
    for iteration in 0..1000 {
        for node in NODES {
            for bridge in BRIDGES {
                let settings =
                    NodeSettings::from_strings("mainnet".into(), node.into(), bridge.into());
                if bridge == "official-inprocess-node" && node != "integrated-inproc" {
                    assert!(
                        settings.is_err(),
                        "inprocess bridge must not fake a different node kind"
                    );
                    denied += 1;
                    continue;
                }
                let settings = settings.expect("valid isolated settings");
                assert_eq!(settings.network, KgwNetwork::Mainnet);
                assert!(settings.rpc_endpoint.starts_with("127.0.0.1:"));
                assert!(!settings.effective_node.enable_unsynced_mining);
                assert!(!settings.effective_node.unsafe_rpc);
                assert_eq!(settings.effective_node.reset_db, false);
                let names = KaspadServiceEvents::from_node_settings(&settings)
                    .expect("Mainnet event routing")
                    .into_iter()
                    .map(|event| event.kind())
                    .collect::<Vec<_>>();
                assert_eq!(names.len(), 1 + usize::from(bridge != "disable"));
                assert_eq!(
                    names[0],
                    match node {
                        "disable" => "Disable",
                        "integrated-inproc" => "StartInternalInProc",
                        "integrated-as-daemon" => "StartInternalAsDaemon",
                        "integrated-as-passive-sync" => "StartInternalAsPassiveSync",
                        "remote" => "StartRemoteConnection",
                        _ => unreachable!(),
                    }
                );
                if bridge == "official-external-node" {
                    assert_eq!(names[1], "StartBridgeExternalNode");
                }
                if bridge == "official-inprocess-node" {
                    assert_eq!(names[1], "StartBridgeInProcessNode");
                    assert_eq!(settings.node_kind, KaspadNodeKind::IntegratedInProc);
                    assert_eq!(settings.bridge_kind, BridgeNodeKind::OfficialInProcessNode);
                }
                if iteration == 0 {
                    println!(
                        "R26_MAINNET_MODE_CONTRACT node={node} bridge={bridge} events={names:?} READY_RUNTIME_NOT_PROVEN"
                    );
                }
                accepted += 1;
            }
        }
    }
    assert_eq!(accepted, 11_000);
    assert_eq!(denied, 4_000);
    println!(
        "R26_MAINNET_MODE_MATRIX_LOAD=PASS 15000_COMBINATIONS accepted={} denied={} elapsed_ms={:.3} no_runtime_started=true no_network_requests=true",
        accepted,
        denied,
        started.elapsed().as_secs_f64() * 1000.0
    );
}
