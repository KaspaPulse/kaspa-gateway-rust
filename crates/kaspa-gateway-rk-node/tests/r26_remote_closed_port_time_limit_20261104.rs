// Diagnostic only: isolate Rust elapsed time from WebDriver IPC overhead.
// Does not create a node, bridge, wallet, miner, or scheduled operation.
use kaspa_gateway_rk_node::{KgwNetwork, kgw_probe_remote_rpc_once_v1};
use std::{
    net::TcpListener,
    time::{Duration, Instant},
};

#[test]
fn closed_numeric_loopback_rejected_within_nine_seconds_without_webview() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("reserve ephemeral loopback");
    let endpoint = listener.local_addr().unwrap().to_string();
    drop(listener);
    let t = Instant::now();
    let outcome = kgw_probe_remote_rpc_once_v1(KgwNetwork::Mainnet, &endpoint);
    let elapsed = t.elapsed();
    eprintln!(
        "R26_RUST_RPC_CLOSED_LOOPBACK_ELAPSED_MS={} ENDPOINT={} ERROR={:?}",
        elapsed.as_millis(),
        endpoint,
        outcome.as_ref().err()
    );
    assert!(outcome.is_err(), "closed local port unexpectedly accepted");
    assert!(
        elapsed < Duration::from_secs(9),
        "native Rust remote closed-port deadline breached: {:?}",
        elapsed
    );
}
