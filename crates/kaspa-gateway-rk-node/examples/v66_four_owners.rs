//! Reproducible native concurrency probe. Four independent owners, one per process.
//! Only loopback, no public peers, no submissions, no miner and no existing data.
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
fn main() {
    assert_eq!(
        env::var("KGW_V66_ISOLATED_QA").as_deref(),
        Ok("FOUR_LOOPBACK_NO_MINING")
    );
    let name = env::args().nth(1).expect("network key");
    let net = KgwNetwork::parse(&name).unwrap();
    assert_eq!(net.as_str(), name);
    let port: u16 = match net {
        KgwNetwork::Mainnet => 36110,
        KgwNetwork::Testnet10 => 36210,
        KgwNetwork::Testnet13 => 36310,
        KgwNetwork::Testnet14 => 36810,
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
    if env::var("KGW_V66_REOPEN_LOCAL_MAINNET").as_deref() == Ok("TEST_GENESIS_ONLY") {
        assert_eq!(net, KgwNetwork::Mainnet);
        let previous = base.join("prior");
        let db = previous.join("node");
        assert!(!previous.is_symlink() && db.is_dir() && !db.is_symlink());
        fs::rename(db, root.join("node")).expect("move previous fixture into fresh test directory");
        println!("MAINNET_REOPEN_FIXTURE");
    }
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
        name.clone(),
        "integrated-inproc".into(),
        "official-inprocess-node".into(),
    )
    .unwrap();
    s.app_dir_name = root.join("node").to_string_lossy().into_owned();
    let mut e = s.effective_node.clone();
    e.p2p_listen = Some(addr(port + 1));
    e.rpc_listen = rpc.clone();
    e.rpc_listen_borsh = Some(addr(port + 1000));
    e.rpc_listen_json = Some(addr(port + 2000));
    e.outbound_target = 0;
    e.inbound_limit = 0;
    e.disable_dns_seeding = true;
    e.disable_upnp = true;
    e.external_ip = None;
    e.connect_peers.clear();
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
        owner
            .status(net)
            .is_ok_and(|a| a.owner_thread_alive && a.official_core_running && a.bridge_owner_active)
    };
    let mut ok = started.is_ok() && live();
    if let Err(e) = started {
        eprintln!("START_ERROR {name} {e:?}");
    }
    if ok && net != KgwNetwork::Testnet13 {
        let result = kgw_probe_remote_rpc_once_v1(net, &rpc);
        ok = result
            .as_ref()
            .is_ok_and(|a| a.expected_network_id == a.observed_network_id && !a.is_synced);
        println!("ATTEST {name} {result:?}");
    }
    println!("ACTIVE {name} {ok} start_ms={}", t.elapsed().as_millis());
    if ok {
        fs::write(root.join("ready"), "ready").unwrap();
        let deadline = Instant::now() + Duration::from_secs(135);
        while Instant::now() < deadline && !root.join("stop").exists() {
            if !live() {
                ok = false;
                break;
            }
            if root.join("verify").exists() && !root.join("verified").exists() {
                if net == KgwNetwork::Testnet14 {
                    let wrong = kgw_probe_remote_rpc_once_v1(net, "127.0.0.1:36210");
                    let inverse = kgw_probe_remote_rpc_once_v1(KgwNetwork::Testnet10, &rpc);
                    ok = wrong.is_err()
                        && inverse.is_err()
                        && kgw_probe_remote_rpc_once_v1(net, &rpc).is_ok();
                    println!("WRONG_NETWORK_REJECTED {ok}");
                }
                if ok {
                    fs::write(root.join("verified"), "verified").unwrap();
                } else {
                    break;
                }
            }
            if root.join("recheck").exists() && !root.join("rechecked").exists() {
                if live()
                    && std::net::TcpStream::connect_timeout(
                        &rpc.parse().unwrap(),
                        Duration::from_secs(1),
                    )
                    .is_ok()
                {
                    fs::write(root.join("rechecked"), "up").unwrap();
                }
            }
            sleep(Duration::from_millis(160));
        }
        ok &= root.join("stop").exists();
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
