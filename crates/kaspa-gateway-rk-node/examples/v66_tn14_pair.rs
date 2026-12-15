//! Test-only TN14 native RKStratum and P2P reconnect fixture. No public peers or submissions.
#![cfg(all(
    feature = "official-kaspa-runtime-mainline",
    feature = "official-kaspa-runtime-tn13"
))]
use kaspa_gateway_rk_node::{
    KgwNetwork, KgwRealOwnerRuntime, NodeSettings, kgw_probe_remote_rpc_once_v1,
};
use std::{
    env, fs,
    net::TcpListener,
    path::PathBuf,
    thread::sleep,
    time::{Duration, Instant},
};

use kaspa_grpc_client_mainline::GrpcClient;
use kaspa_rpc_core_mainline::api::rpc::RpcApi;

async fn observe(port: u16, template: bool) {
    let c = GrpcClient::connect(format!("grpc://127.0.0.1:{port}"))
        .await
        .unwrap();
    let info = c.get_server_info().await.unwrap();
    assert_eq!(info.network_id.to_string(), "testnet-14");
    let own = c.get_info().await.unwrap().p2p_id;
    let peers = c.get_connected_peer_info().await.unwrap().peer_info;
    assert!(peers.len() <= 1);
    println!(
        "STATUS {} {} {} {} {} {}",
        port,
        own,
        peers.len(),
        peers
            .first()
            .map(|p| p.id.to_string())
            .unwrap_or_else(|| "-".into()),
        peers.first().is_some_and(|p| p.is_outbound),
        info.is_synced
    );
    if template {
        // A public zero-payload test vector, never a wallet. This fixture cannot submit work.
        let template = c
            .get_block_template(
                "kaspatest:qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqhqrxplya"
                    .try_into()
                    .unwrap(),
                b"V66-fixture".to_vec(),
            )
            .await
            .unwrap();
        println!(
            "TEMPLATE synced={} transactions={} daa={}",
            template.is_synced,
            template.block.transactions.len(),
            template.block.header.daa_score
        );
        assert!(!template.is_synced && !template.block.transactions.is_empty());
    }
}
fn main() {
    assert_eq!(
        env::var("KGW_V66_ISOLATED_QA").as_deref(),
        Ok("TN14_PAIR_NO_MINING")
    );
    let name = env::args().nth(1).expect("test role");
    let net = KgwNetwork::Testnet14;
    let port: u16 = match name.as_str() {
        "seed" | "restart" => 34810,
        "peer" => 34820,
        "observe" | "single" | "template" => {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async {
                tokio::time::timeout(Duration::from_secs(6), async {
                    if name != "single" {
                        observe(34810, name == "template").await;
                    }
                    observe(34820, name == "template").await;
                })
                .await
                .unwrap()
            });
            return;
        }
        _ => panic!("invalid fixture role"),
    };
    let base = PathBuf::from(env::var_os("KGW_V66_TEST_ROOT").unwrap());
    assert!(
        base.is_absolute()
            && base
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("v66-loopback-")
    );
    let root = base.join(&name);
    fs::create_dir(&root).expect("fresh data required");
    let addr = |p| format!("127.0.0.1:{p}");
    let rpc = addr(port);
    let ports = [port, port + 1, port + 1000, port + 2000, port + 3000];
    let check = || {
        for p in ports {
            drop(TcpListener::bind(addr(p)).expect("listener conflict"))
        }
    };
    check();
    let mut s = NodeSettings::from_strings(
        "testnet14".into(),
        "integrated-inproc".into(),
        if name == "peer" {
            "official-inprocess-node".into()
        } else {
            "disable".into()
        },
    )
    .unwrap();
    s.app_dir_name = root.join("node").to_string_lossy().into_owned();
    let mut e = s.effective_node.clone();
    e.p2p_listen = Some(addr(port + 1));
    e.rpc_listen = rpc.clone();
    e.rpc_listen_borsh = Some(addr(port + 1000));
    e.rpc_listen_json = Some(addr(port + 2000));
    e.outbound_target = 0;
    e.inbound_limit = if name == "peer" { 0 } else { 2 };
    e.disable_dns_seeding = true;
    e.disable_upnp = true;
    e.external_ip = None;
    e.connect_peers.clear();
    if name == "peer" {
        e.connect_peers.push(addr(34811));
    }
    e.add_peers.clear();
    e.unsafe_rpc = false;
    e.enable_unsynced_mining = false;
    e.reset_db = false;
    e.no_log_files = true;
    e.ram_scale = 0.5;
    e.async_threads = 2;
    e.perf_metrics = false;
    s.apply_effective_node_settings(e).unwrap();
    s.stratum_listen = addr(port + 3000);
    assert!(!s.bridge_internal_cpu_miner);
    if net == KgwNetwork::Testnet14 {
        assert!(s.command_arguments().iter().any(|v| v == "--netsuffix=14"));
    }
    let owner = KgwRealOwnerRuntime::new();
    let t = Instant::now();
    let started = owner.start_node_owner_session(&s);
    let live = || {
        owner.status(net).is_ok_and(|a| {
            a.owner_thread_alive
                && a.official_core_running
                && a.bridge_owner_active == (name == "peer")
        })
    };
    let mut ok = started.is_ok() && live();
    if let Err(e) = started {
        eprintln!("START_ERROR {name} {e:?}");
    }
    if ok {
        let result = kgw_probe_remote_rpc_once_v1(net, &rpc);
        ok = result
            .as_ref()
            .is_ok_and(|a| a.expected_network_id == a.observed_network_id && !a.is_synced);
        println!("ATTEST {name} {result:?}");
    }
    println!("ACTIVE {name} {ok} start_ms={}", t.elapsed().as_millis());
    if ok {
        fs::write(root.join("ready"), "ready").unwrap();

        let deadline = Instant::now() + Duration::from_secs(220);
        while !root.join("stop").exists() && Instant::now() < deadline && live() {
            sleep(Duration::from_millis(100))
        }
        ok &= root.join("stop").exists() && live();
    }
    let end = Instant::now();
    let stopped = owner.stop_network(net);
    let clean = stopped
        .is_ok_and(|a| !a.owner_thread_alive && !a.official_core_running && !a.bridge_owner_active);
    check();
    println!(
        "CLOSED {name} clean={clean} ports_free=true stop_ms={}",
        end.elapsed().as_millis()
    );
    if !(ok && clean) {
        std::process::exit(1)
    }
}
