//! V55 QA-only native persistent remote + bridge-only outage/reconnect lifecycle.
//! Two explicitly authorized Windows hosts; no live DB, miners or production credentials.
#![cfg(feature = "official-kaspa-runtime-mainline")]
use kaspa_gateway_rk_node::{KgwNetwork,KgwRealOwnerRuntime,NodeSettings,kgw_probe_remote_rpc_once_v1};
use kaspa_gateway_rk_node::kgw_real_owner_runtime::kgw_qa_peer_observation_v1;
use kaspa_gateway_rk_node::kgw_persistent_remote::{
    KgwPersistentRemoteStatusV1,kgw_persistent_remote_start_scoped_v1,
    kgw_persistent_remote_status_v1,kgw_persistent_remote_stop_v1
};
use kaspa_gateway_rk_bridge::{
    BridgeOwnerRuntimeHandle,BridgeRuntimeMode,BridgeRuntimeSettings,
    bridge_service_event_from_settings_v1,start_scoped_testnet10_bridge_owner_v1
};
use kaspad_lib_mainline::args::{ScopedRpcServerConfig,PeerGrant};
use kaspa_grpc_client_mainline::ScopedRpcClientTls;
use std::{net::TcpListener,path::{Path,PathBuf},panic::{catch_unwind,AssertUnwindSafe},time::{Duration,Instant}};

const LOCAL:&str="127.0.0.1:36210";
const P2P:&str="127.0.0.1:36211";
const BORSH:&str="127.0.0.1:37210";
const JSON:&str="127.0.0.1:38210";
const PRIVATE:&str="100.64.0.33:36229";
const CLIENT_IP:&str="100.64.0.34";
const DNS:&str="kgw-p19f.test";

fn root(server:bool)->PathBuf {
    let (host,name)=if server {("KASPAGATEWAY","KGW-V55-P19F-SERVER-QA")} else {
        ("DESKTOP-TEST001","KGW-V55-P19F-CLIENT-QA")};
    assert_eq!(std::env::var("KGW_P19F_ISOLATED_QA").as_deref(),Ok("V55_NATIVE_REMOTE_BRIDGE_ONLY"));
    assert_eq!(std::env::var("COMPUTERNAME").unwrap().to_ascii_uppercase(),host);
    PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap()).join(name)
}
fn read(root:&Path,name:&str)->Vec<u8>{
    let path=root.join(name);let meta=std::fs::metadata(&path).expect("QA credential missing");
    assert!(meta.is_file() && meta.len()>0 && meta.len()<131072);
    std::fs::read(path).expect("QA credential read failed")
}
fn fingerprint(root:&Path)->[u8;32]{
    let value=String::from_utf8(read(root,"approved.fingerprint.txt")).unwrap();
    let value=value.trim();assert_eq!(value.len(),64);
    let mut result=[0;32];for (i,b) in result.iter_mut().enumerate(){*b=u8::from_str_radix(&value[2*i..2*i+2],16).unwrap();}
    assert_ne!(result,[0;32]);result
}
fn marker(root:&Path,name:&str,data:&str){
    let p=root.join(name);let tmp=root.join(format!("{name}.tmp"));
    assert!(!p.exists()&&!tmp.exists(),"prior QA evidence preserved");
    std::fs::write(&tmp,data).unwrap();std::fs::rename(tmp,p).unwrap();
}
fn ports_free(){
    for addr in [LOCAL,P2P,BORSH,JSON,PRIVATE] {drop(TcpListener::bind(addr).expect("QA port not free"));}
}
fn until<T>(seconds:u64,mut probe:impl FnMut()->Option<T>)->T{
    let deadline=Instant::now()+Duration::from_secs(seconds);
    loop {if let Some(v)=probe(){return v;}assert!(Instant::now()<deadline,"QA deadline exceeded");std::thread::sleep(Duration::from_millis(100));}
}
#[test]
fn qa_v55_native_server_cycle(){
    let r=root(true);
    let cycle=std::env::var("KGW_P19F_QA_CYCLE").unwrap();
    assert!(matches!(cycle.as_str(),"1"|"2"));
    assert!(r.join("PKI-RECEIPT.json").is_file());
    if cycle=="1" {assert!(!r.join("node").exists());}
    else {assert!(r.join("node").is_dir()&&r.join("STOPPED.1").is_file());}
    let ready=format!("READY.{cycle}");let stop=format!("STOP.{cycle}");let stopped=format!("STOPPED.{cycle}");
    for name in [&ready,&stop,&stopped] {assert!(!r.join(name).exists());}
    ports_free();
    let mut s=NodeSettings::from_strings("testnet10".into(),"integrated-inproc".into(),"disable".into()).unwrap();
    s.app_dir_name=r.join("node").to_string_lossy().into_owned();
    let mut e=s.effective_node.clone();
    e.p2p_listen=Some(P2P.into());e.rpc_listen=LOCAL.into();e.rpc_listen_borsh=Some(BORSH.into());e.rpc_listen_json=Some(JSON.into());
    e.outbound_target=0;e.inbound_limit=0;e.disable_dns_seeding=true;e.disable_upnp=true;
    e.external_ip=None;e.connect_peers.clear();e.add_peers.clear();e.unsafe_rpc=false;
    e.enable_unsynced_mining=false;e.reset_db=false;e.no_log_files=true;e.ram_scale=0.5;
    e.async_threads=2;e.perf_metrics=false;
    s.apply_effective_node_settings(e).unwrap();
    assert!(!s.bridge_internal_cpu_miner);
    let config=ScopedRpcServerConfig::new(LOCAL.parse().unwrap(),PRIVATE.parse().unwrap(),
        vec![PeerGrant{ip:CLIENT_IP.parse().unwrap(),certificate_sha256:fingerprint(&r)}],
        read(&r,"qa-server.pem"),read(&r,"qa-server.key.pem"),read(&r,"qa-ca.pem")).unwrap();
    let owner=KgwRealOwnerRuntime::new();let start=Instant::now();
    let run=catch_unwind(AssertUnwindSafe(||{
        let state=owner.start_node_owner_session_scoped(&s,config).expect("native scoped node start");
        assert!(state.official_core_running&&state.owner_thread_alive&&!state.bridge_owner_active);
        let local=kgw_probe_remote_rpc_once_v1(KgwNetwork::Testnet10,LOCAL).expect("local RPC unchanged");
        let peers=kgw_qa_peer_observation_v1(KgwNetwork::Testnet10,LOCAL).expect("isolated peers");
        assert_eq!(local.observed_network_id,"testnet-10");assert_eq!(peers.connected_peers,0);
        println!("P19F_SERVER_READY cycle={cycle} network=testnet-10 synced={} peers=0 mining=false elapsed_ms={}",local.is_synced,start.elapsed().as_millis());
        marker(&r,&ready,"LOCAL_READY_REMOTE_CLIENT_PENDING");
        until(240,||r.join(&stop).is_file().then_some(()));
    }));
    let begin=Instant::now();
    let state=owner.stop_network(KgwNetwork::Testnet10).expect("graceful isolated node stop");
    assert!(!state.owner_thread_alive&&!state.official_core_running&&!state.bridge_owner_active);
    ports_free();assert!(r.join("node").is_dir());
    marker(&r,&stopped,"PORTS_RELEASED_DB_PRESERVED");
    println!("P19F_SERVER_STOPPED cycle={cycle} ports_released=true db_preserved=true elapsed_ms={}",begin.elapsed().as_millis());
    if let Err(p)=run {std::panic::resume_unwind(p);}
}

fn tls(r:&Path)->ScopedRpcClientTls {
    ScopedRpcClientTls::new(PRIVATE.parse().unwrap(),DNS.into(),read(r,"qa-ca.pem"),
        read(r,"approved.cert.pem"),read(r,"approved.key.pem")).unwrap()
}
fn status()->KgwPersistentRemoteStatusV1{kgw_persistent_remote_status_v1().unwrap().expect("persistent owner exists")}
fn attach_bridge(r:&Path)->BridgeOwnerRuntimeHandle{
    let event=bridge_service_event_from_settings_v1(BridgeRuntimeSettings{
        network:"testnet10".into(),mode:BridgeRuntimeMode::OfficialExternalNode,
        stratum_listen:None,prometheus_listen:None,kaspa_rpc_endpoint:Some(PRIVATE.into()),
        internal_cpu_miner:Default::default(),explicit_runtime_opt_in:true,
    }).unwrap();
    let (handle,ready)=start_scoped_testnet10_bridge_owner_v1(event,tls(r)).expect("native scoped bridge-only ready");
    assert_eq!(ready.rpc_network,"testnet-10");
    assert_eq!(ready.rpc_endpoint,format!("https://{PRIVATE}"));assert_eq!(ready.listener_count(),0);
    assert!(!handle.is_finished());handle
}

#[test]
fn qa_v55_persistent_remote_and_bridge_outage(){
    let r=root(false);assert!(r.join("PUBLIC-CERTS-RECEIVED.json").is_file());
    for name in ["CLIENT.READY","CLIENT.OUTAGE","CLIENT.RECONNECTED","CLIENT.DONE"]{assert!(!r.join(name).exists());}
    let mut bridge:Option<BridgeOwnerRuntimeHandle>=None;let mut persistent=false;
    let run=catch_unwind(AssertUnwindSafe(||{
        kgw_persistent_remote_start_scoped_v1(KgwNetwork::Testnet10,tls(&r)).expect("persistent native start");persistent=true;
        let first=until(30,||{let s=status();(s.attached&&s.network_verified&&s.successful_heartbeats>=2).then_some(s)});
        assert_eq!(first.generation,1);assert!(!first.local_core_started&&!first.mining_enabled);
        assert!(kgw_persistent_remote_start_scoped_v1(KgwNetwork::Testnet10,tls(&r)).is_err());
        bridge=Some(attach_bridge(&r));
        println!("P19F_PERSISTENT_AND_NATIVE_BRIDGE_READY generation={} heartbeats={} mining=false listeners=0",first.generation,first.successful_heartbeats);
        marker(&r,"CLIENT.READY","READY_TO_STOP_SERVER_CYCLE1");
        let down=until(90,||{let s=status();(!s.attached&&!s.network_verified&&s.connection_failures>0).then_some(s)});
        until(20,||bridge.as_ref().unwrap().is_finished().then_some(()));
        assert!(bridge.take().unwrap().join().is_err(),"lost RPC must yield bridge terminal error");
        println!("P19F_OUTAGE_FAIL_CLOSED generation={} failures={} bridge_ended=true",down.generation,down.connection_failures);
        marker(&r,"CLIENT.OUTAGE","READY_TO_START_SERVER_CYCLE2");
        let up=until(120,||{let s=status();(s.attached&&s.network_verified&&s.generation>=2&&s.reconnections>=1&&s.successful_heartbeats>first.successful_heartbeats).then_some(s)});
        assert_eq!(up.endpoint,format!("https://{PRIVATE}"));assert!(!up.local_core_started&&!up.mining_enabled);
        bridge=Some(attach_bridge(&r));
        println!("P19F_PERSISTENT_RECONNECT_AND_EXPLICIT_BRIDGE_RESTART_PASS generation={} reconnections={}",up.generation,up.reconnections);
        marker(&r,"CLIENT.RECONNECTED","RECONNECTED_WITH_ORIGINAL_CREDENTIALS");
        bridge.take().unwrap().join().expect("explicit bridge stop");
        let end=kgw_persistent_remote_stop_v1().expect("persistent native stop");persistent=false;
        assert!(!end.attached&&!end.network_verified&&!end.persistent_connection);
        assert!(kgw_persistent_remote_status_v1().unwrap().is_none());
        println!("P19F_NATIVE_BRIDGE_AND_PERSISTENT_STOP_PASS");
        kgw_persistent_remote_start_scoped_v1(KgwNetwork::Mainnet,tls(&r)).expect("wrong-network probe start");persistent=true;
        let bad=until(30,||{let s=status();(s.state=="identity_mismatch").then_some(s)});
        assert!(!bad.attached&&!bad.network_verified);assert_eq!(bad.successful_heartbeats,0);
        std::thread::sleep(Duration::from_secs(2));
        assert_eq!(status().state,"identity_mismatch");
        let _=kgw_persistent_remote_stop_v1().expect("wrong-network terminal cleanup");persistent=false;
        println!("P19F_PERSISTENT_WRONG_NETWORK_TERMINAL_PASS");
        marker(&r,"CLIENT.DONE","ALL_NATIVE_QA_CLIENT_CHECKS_COMPLETE");
    }));
    if let Some(h)=bridge.take(){let _=h.join();}
    if persistent{let _=kgw_persistent_remote_stop_v1();}
    if let Err(p)=run{std::panic::resume_unwind(p);}
}