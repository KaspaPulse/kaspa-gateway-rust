//! P21A isolated actual native Testnet10 bridge exclusion and restart.
//! Loopback only; no remote credentials, no peers, no mining, no production DB.
#![cfg(all(windows,feature="official-kaspa-runtime-mainline",feature="rkstratum_cpu_miner"))]
use kaspa_gateway_rk_node::{KgwNetwork,KgwRealOwnerRuntime,NodeSettings,kgw_probe_remote_rpc_once_v1};
use kaspa_gateway_rk_node::kgw_real_owner_runtime::kgw_qa_peer_observation_v1;
use kaspa_gateway_rk_bridge::{BridgeRuntimeSettings,BridgeRuntimeMode,BridgeServiceEvent,
    bridge_service_event_from_settings_v1,start_official_bridge_owner_thread_ready_v1};
use std::{net::TcpListener,path::Path,panic::{catch_unwind,AssertUnwindSafe},process::Command,time::Instant};

const ROOT:&str=r"D:\KGW-V62-SCOPED-MINER-CONTROLS\P21A-APPROVED-PORT-ISOLATED-TN10-QA";
const RPC:&str="127.0.0.1:36210";
const P2P:&str="127.0.0.1:36211";
const BORSH:&str="127.0.0.1:37210";
const JSON:&str="127.0.0.1:38210";
const NO_STRATUM:&str="127.0.0.1:39766";
const NO_PROM:&str="127.0.0.1:12114";
const AUTH:&str="V62_LOOPBACK_NATIVE_NO_MINING";

fn scope(){
    assert_eq!(std::env::var("KGW_P21A_ISOLATED_QA").as_deref(),Ok(AUTH));
    assert_eq!(std::env::var("COMPUTERNAME").unwrap().to_ascii_uppercase(),"KASPAGATEWAY");
}
fn ports_free(){for a in [RPC,P2P,BORSH,JSON,NO_STRATUM,NO_PROM]{drop(TcpListener::bind(a).expect("isolated QA port occupied"));}}
fn event()->BridgeServiceEvent{
    let e=bridge_service_event_from_settings_v1(BridgeRuntimeSettings{
        network:"testnet10".into(),mode:BridgeRuntimeMode::OfficialExternalNode,
        stratum_listen:Some(NO_STRATUM.into()),prometheus_listen:Some(NO_PROM.into()),
        kaspa_rpc_endpoint:Some(RPC.into()),internal_cpu_miner:Default::default(),
        explicit_runtime_opt_in:true,
    }).unwrap();
    assert!(!e.internal_cpu_miner.enabled);e
}
fn attest_node(){
    let rpc=kgw_probe_remote_rpc_once_v1(KgwNetwork::Testnet10,RPC).unwrap();
    assert_eq!(rpc.observed_network_id,"testnet-10");assert!(!rpc.is_synced);
    let p=kgw_qa_peer_observation_v1(KgwNetwork::Testnet10,RPC).unwrap();
    assert_eq!(p.connected_peers,0);assert_eq!(p.outbound_peers,0);assert_eq!(p.ibd_peers,0);
}
#[test]
fn p21a_competing_bridge_child(){
    let Ok(mode)=std::env::var("KGW_P21A_CHILD_MODE")else{return;};
    scope();
    assert!(Path::new(ROOT).join("node").is_dir());
    let begin=Instant::now();
    match (mode.as_str(),start_official_bridge_owner_thread_ready_v1(event())){
        ("deny",Err(e))=>{
            let m=e.to_string();
            assert!(m.contains("another cooperating Testnet10 bridge owner holds the machine reservation"),"unexpected refusal: {m}");
            println!("P21A_ACTUAL_COMPETING_PROCESS_DENIED pid={} elapsed_ms={}",std::process::id(),begin.elapsed().as_millis());
        },
        ("restart",Ok((h,r)))=>{
            let check=catch_unwind(AssertUnwindSafe(||{
                assert_eq!(r.rpc_network,"testnet-10");assert_eq!(r.rpc_endpoint,RPC);
                assert_eq!(r.listener_count(),0);assert!(!h.is_finished());attest_node();
                println!("P21A_ACTUAL_NEW_PROCESS_BRIDGE_READY pid={} elapsed_ms={}",std::process::id(),begin.elapsed().as_millis());
            }));
            h.join().expect("replacement bridge graceful stop");
            println!("P21A_ACTUAL_NEW_PROCESS_BRIDGE_JOINED");
            if let Err(p)=check{std::panic::resume_unwind(p);}
        },
        (_,Ok((h,_)))=>{let _=h.join();panic!("unexpected bridge admission")},
        (_,Err(e))=>panic!("unexpected bridge refusal: {e}"),
    }
}
fn child(mode:&str,markers:&[&str]){
    let o=Command::new(std::env::current_exe().unwrap())
        .args(["--exact","p21a_competing_bridge_child","--nocapture","--test-threads=1"])
        .env("KGW_P21A_CHILD_MODE",mode).output().expect("isolated child launch");
    let stdout=String::from_utf8_lossy(&o.stdout);
    let stderr=String::from_utf8_lossy(&o.stderr);
    print!("{stdout}");eprint!("{stderr}");
    assert!(o.status.success(),"child failed: {mode}");
    for marker in markers{assert!(stdout.contains(marker),"missing exact child proof: {marker}");}
}
#[test]
fn p21a_native_bridge_exclusion_and_restart(){
    scope();assert!(std::env::var("KGW_P21A_CHILD_MODE").is_err());
    assert!(!Path::new(ROOT).exists(),"preserve prior QA evidence");ports_free();
    std::fs::create_dir(ROOT).unwrap();
    let mut s=NodeSettings::from_strings("testnet10".into(),"integrated-inproc".into(),"disable".into()).unwrap();
    s.app_dir_name=Path::new(ROOT).join("node").to_string_lossy().into_owned();
    let mut e=s.effective_node.clone();
    e.p2p_listen=Some(P2P.into());e.rpc_listen=RPC.into();
    e.rpc_listen_borsh=Some(BORSH.into());e.rpc_listen_json=Some(JSON.into());
    e.outbound_target=0;e.inbound_limit=0;e.disable_dns_seeding=true;e.disable_upnp=true;
    e.external_ip=None;e.connect_peers.clear();e.add_peers.clear();e.unsafe_rpc=false;
    e.enable_unsynced_mining=false;e.reset_db=false;e.no_log_files=true;e.ram_scale=0.5;
    e.async_threads=2;e.perf_metrics=false;s.apply_effective_node_settings(e).unwrap();
    assert!(!s.bridge_internal_cpu_miner);
    let owner=KgwRealOwnerRuntime::new();
    let result=catch_unwind(AssertUnwindSafe(||{
        let state=owner.start_node_owner_session(&s).expect("isolated native node");
        assert!(state.owner_thread_alive&&state.official_core_running&&!state.bridge_owner_active);
        attest_node();
        let begin=Instant::now();
        let (h,ready)=start_official_bridge_owner_thread_ready_v1(event()).expect("first native bridge");
        let check=catch_unwind(AssertUnwindSafe(||{
            assert_eq!(ready.rpc_network,"testnet-10");assert_eq!(ready.rpc_endpoint,RPC);
            assert_eq!(ready.listener_count(),0);assert!(!h.is_finished());
            for a in [NO_STRATUM,NO_PROM]{drop(TcpListener::bind(a).unwrap());}
            println!("P21A_ACTUAL_FIRST_BRIDGE_READY pid={} elapsed_ms={} mining=false",std::process::id(),begin.elapsed().as_millis());
            child("deny",&["P21A_ACTUAL_COMPETING_PROCESS_DENIED"]);
            assert!(!h.is_finished());attest_node();
            println!("P21A_ORIGINAL_OWNER_REMAINS_HEALTHY");
        }));
        let stop=Instant::now();h.join().expect("first bridge joined");
        println!("P21A_ACTUAL_FIRST_BRIDGE_JOINED elapsed_ms={}",stop.elapsed().as_millis());
        if let Err(p)=check{std::panic::resume_unwind(p);}
        attest_node();
        child("restart",&["P21A_ACTUAL_NEW_PROCESS_BRIDGE_READY","P21A_ACTUAL_NEW_PROCESS_BRIDGE_JOINED"]);
        attest_node();
        for a in [NO_STRATUM,NO_PROM]{drop(TcpListener::bind(a).unwrap());}
    }));
    let stop=Instant::now();
    let state=owner.stop_network(KgwNetwork::Testnet10).expect("isolated node stop");
    assert!(!state.owner_thread_alive&&!state.official_core_running&&!state.bridge_owner_active);
    ports_free();assert!(Path::new(&s.app_dir_name).is_dir());
    println!("P21A_ACTUAL_ISOLATED_NODE_JOINED ports_released=true db_preserved=true elapsed_ms={}",stop.elapsed().as_millis());
    if let Err(p)=result{std::panic::resume_unwind(p);}
}