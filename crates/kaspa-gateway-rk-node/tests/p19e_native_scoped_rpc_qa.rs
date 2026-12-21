//! QA-only two-device native Kaspa mTLS lifecycle. No production settings or keys.
#![cfg(feature = "official-kaspa-runtime-mainline")]
use kaspa_gateway_rk_node::{KgwNetwork, KgwRealOwnerRuntime, KgwRealOwnerError, NodeSettings, kgw_probe_remote_rpc_once_v1};
use kaspa_gateway_rk_node::kgw_real_owner_runtime::{kgw_probe_scoped_remote_rpc_once_v1, kgw_qa_peer_observation_v1};
use kaspad_lib_mainline::args::{ScopedRpcServerConfig,PeerGrant};
use kaspa_grpc_client_mainline::ScopedRpcClientTls;
use std::{path::{Path,PathBuf},net::TcpListener,panic::{catch_unwind,AssertUnwindSafe},time::{Duration,Instant}};

const LOCAL_RPC:&str="127.0.0.1:36210";
const P2P:&str="127.0.0.1:36211";
const BORSH:&str="127.0.0.1:37210";
const JSON:&str="127.0.0.1:38210";
const PRIVATE_RPC:&str="100.64.0.33:36229";
const CLIENT_IP:&str="100.64.0.34";
const DNS_NAME:&str="kgw-p19e.test";
const FINGERPRINT:&str="9F5F7AB224B617C6C21744EB395A1708FC00BC1D70EDD07BAD42E7D7F423BBE2";
fn root(role:&str)->PathBuf{
    let name=match role {"server"=>"KGW-V54-P19E-SERVER-QA","client"=>"KGW-V54-P19E-CLIENT-QA",_=>panic!("bad role")};
    let host=match role {"server"=>"KASPAGATEWAY","client"=>"DESKTOP-4HR7KO5",_=>unreachable!()};
    assert_eq!(std::env::var("KGW_P19E_ISOLATED_QA").as_deref(),Ok("V54_SCOPED_NATIVE_NO_MINING"));
    assert_eq!(std::env::var("COMPUTERNAME").unwrap().to_ascii_uppercase(),host);
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap().join(name)
}
fn file(root:&Path,name:&str)->Vec<u8>{
    let p=root.join(name);let meta=std::fs::metadata(&p).expect("QA credential missing");
    assert!(meta.is_file()&&meta.len()>0&&meta.len()<131072,"bad QA credential size");
    std::fs::read(p).expect("QA credential read failed")
}
fn fingerprint()->[u8;32]{
    let mut out=[0u8;32];
    for (i,b) in out.iter_mut().enumerate(){*b=u8::from_str_radix(&FINGERPRINT[2*i..2*i+2],16).unwrap();}
    out
}
fn ports_free(){
    for addr in [LOCAL_RPC,P2P,BORSH,JSON,PRIVATE_RPC]{
        drop(TcpListener::bind(addr).expect("QA listener port unavailable"));
    }
}
fn put_marker(root:&Path,name:&str,data:&str){
    let dest=root.join(name);
    assert!(!dest.exists(),"prior QA evidence preserved");
    let tmp=root.join(format!("{name}.tmp"));
    std::fs::write(&tmp,data).unwrap();std::fs::rename(tmp,dest).unwrap();
}

#[test]
fn qa_scoped_native_server(){
    let r=root("server");
    assert!(r.join("PKI-RECEIPT.json").is_file());
    assert!(!r.join("node").exists()&&!r.join("READY").exists()&&!r.join("STOP.REQUEST").exists());
    ports_free();
    let mut s=NodeSettings::from_strings("testnet10".into(),"integrated-inproc".into(),"disable".into()).unwrap();
    s.app_dir_name=r.join("node").to_string_lossy().into_owned();
    let mut e=s.effective_node.clone();
    e.p2p_listen=Some(P2P.into());e.rpc_listen=LOCAL_RPC.into();
    e.rpc_listen_borsh=Some(BORSH.into());e.rpc_listen_json=Some(JSON.into());
    e.outbound_target=0;e.inbound_limit=0;e.disable_dns_seeding=true;e.disable_upnp=true;
    e.external_ip=None;e.connect_peers.clear();e.add_peers.clear();e.unsafe_rpc=false;
    e.enable_unsynced_mining=false;e.reset_db=false;e.no_log_files=true;e.ram_scale=0.5;
    e.async_threads=2;e.perf_metrics=false;
    s.apply_effective_node_settings(e).unwrap();
    assert!(!s.bridge_internal_cpu_miner);
    let config=ScopedRpcServerConfig::new(LOCAL_RPC.parse().unwrap(),PRIVATE_RPC.parse().unwrap(),
        vec![PeerGrant{ip:CLIENT_IP.parse().unwrap(),certificate_sha256:fingerprint()}],
        file(&r,"qa-server.pem"),file(&r,"qa-server.key.pem"),file(&r,"qa-ca.pem")).unwrap();
    let owner=KgwRealOwnerRuntime::new();
    let begin=Instant::now();
    let run=catch_unwind(AssertUnwindSafe(||{
        let state=owner.start_node_owner_session_scoped(&s,config).expect("scoped native owner start");
        assert!(state.official_core_running&&state.owner_thread_alive&&!state.bridge_owner_active);
        let local=kgw_probe_remote_rpc_once_v1(KgwNetwork::Testnet10,LOCAL_RPC).expect("local RPC unchanged");
        let peers=kgw_qa_peer_observation_v1(KgwNetwork::Testnet10,LOCAL_RPC).expect("isolated peers");
        assert_eq!(local.observed_network_id,"testnet-10");assert_eq!(peers.connected_peers,0);
        println!("P19E_SERVER_LOCAL_NATIVE_RPC_READY network={} synced={} peers=0 unsafe_rpc=false mining=false start_ms={}",local.observed_network_id,local.is_synced,begin.elapsed().as_millis());
        put_marker(&r,"READY","LOCAL_RPC_READY;REMOTE_MTLS_PENDING_CLIENT_ATTESTATION");
        let deadline=Instant::now()+Duration::from_secs(240);
        while Instant::now()<deadline && !r.join("STOP.REQUEST").exists(){std::thread::sleep(Duration::from_millis(100));}
        assert!(r.join("STOP.REQUEST").exists(),"QA deadline expired before explicit client completion");
    }));
    let start=Instant::now();
    let stopped=owner.stop_network(KgwNetwork::Testnet10).expect("native scoped owner graceful stop");
    assert!(!stopped.owner_thread_alive&&!stopped.official_core_running&&!stopped.bridge_owner_active);
    ports_free();
    assert!(Path::new(&s.app_dir_name).is_dir());
    println!("P19E_SERVER_GRACEFUL_STOP_PORTS_RELEASED db_preserved=true stop_ms={}",start.elapsed().as_millis());
    if let Err(p)=run{std::panic::resume_unwind(p);}
}
fn tls(r:&Path,leaf:&str,dns:&str)->ScopedRpcClientTls{
    ScopedRpcClientTls::new(PRIVATE_RPC.parse().unwrap(),dns.into(),file(r,"qa-ca.pem"),
        file(r,&format!("{leaf}.cert.pem")),file(r,&format!("{leaf}.key.pem"))).unwrap()
}
#[test]
fn qa_scoped_native_client(){
    let r=root("client");
    assert!(r.join("PUBLIC-CERTS-RECEIVED.json").is_file());
    let started=Instant::now();
    let receipt=kgw_probe_scoped_remote_rpc_once_v1(KgwNetwork::Testnet10,tls(&r,"approved",DNS_NAME))
        .expect("actual native scoped RPC approved peer");
    assert_eq!(receipt.observed_network_id,"testnet-10");
    assert_eq!(receipt.attestation_scope,"scoped-mtls-one-shot-read-only");
    assert!(!receipt.local_core_started&&!receipt.persistent_connection);
    println!("P19E_ACTUAL_REMOTE_KASPA_RPC_PASS network={} server={} synced={} elapsed_ms={}",receipt.observed_network_id,receipt.server_version,receipt.is_synced,started.elapsed().as_millis());
    let err=kgw_probe_scoped_remote_rpc_once_v1(KgwNetwork::Mainnet,tls(&r,"approved",DNS_NAME)).unwrap_err();
    assert!(matches!(err,KgwRealOwnerError::NodeRpcNetworkMismatch{..}));
    println!("P19E_ACTUAL_REMOTE_WRONG_NETWORK_DENIED");
    assert!(kgw_probe_scoped_remote_rpc_once_v1(KgwNetwork::Testnet10,tls(&r,"wrong-leaf",DNS_NAME)).is_err());
    println!("P19E_ACTUAL_REMOTE_UNAPPROVED_LEAF_DENIED");
    assert!(kgw_probe_scoped_remote_rpc_once_v1(KgwNetwork::Testnet10,tls(&r,"approved","wrong-p19e.test")).is_err());
    println!("P19E_ACTUAL_REMOTE_WRONG_SERVER_NAME_DENIED");
    assert!(kgw_probe_remote_rpc_once_v1(KgwNetwork::Testnet10,PRIVATE_RPC).is_err());
    println!("P19E_ACTUAL_REMOTE_PLAINTEXT_DENIED");
    // Verify the approved certificate still works following the failed attempts.
    assert_eq!(kgw_probe_scoped_remote_rpc_once_v1(KgwNetwork::Testnet10,tls(&r,"approved",DNS_NAME)).unwrap().observed_network_id,"testnet-10");
    println!("P19E_ACTUAL_REMOTE_APPROVED_RECONNECT_PASS");
}