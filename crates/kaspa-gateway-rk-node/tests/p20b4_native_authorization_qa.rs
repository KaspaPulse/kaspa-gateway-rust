//! P20B4 isolated native authorization QA. No mining, no production credentials or DB.
#![cfg(feature = "official-kaspa-runtime-mainline")]
use kaspa_gateway_rk_node::{KgwNetwork,KgwRealOwnerRuntime,NodeSettings,kgw_probe_remote_rpc_once_v1};
use kaspa_gateway_rk_node::kgw_real_owner_runtime::kgw_qa_peer_observation_v1;
use kaspad_lib_mainline::args::{ScopedRpcServerConfig,PeerGrant};
use kaspa_grpc_client_mainline::{GrpcClient,ScopedRpcClientTls};
use kaspa_rpc_core_mainline::api::rpc::RpcApi;
use std::{net::TcpListener,path::{Path,PathBuf},panic::{catch_unwind,AssertUnwindSafe},time::{Duration,Instant}};

const LOCAL:&str="127.0.0.1:36310";
const P2P:&str="127.0.0.1:36311";
const BORSH:&str="127.0.0.1:37310";
const JSON:&str="127.0.0.1:38310";
const PRIVATE:&str="100.64.0.33:36329";
const CLIENT_IP:&str="100.64.0.34";
const DNS:&str="kgw-p20b4.test";
const TEST_ADDRESS:&str="kaspatest:qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqhqrxplya";
const DENIAL:&str="scoped RPC operation not authorized or node not synchronized";

fn context(server:bool)->(PathBuf,String){
    let (host,dir)=if server {("KASPAGATEWAY","KGW-V58-P20B4-SERVER-QA")}else{("DESKTOP-4HR7KO5","KGW-V58-P20B4-CLIENT-QA")};
    assert_eq!(std::env::var("KGW_P20B4_ISOLATED_QA").as_deref(),Ok("V58_NATIVE_DENIAL_NO_MINING"));
    assert_eq!(std::env::var("COMPUTERNAME").unwrap().to_ascii_uppercase(),host);
    let mode=std::env::var("KGW_P20B4_ACCESS").expect("explicit QA mode");
    assert!(matches!(mode.as_str(),"observer"|"mining-grant"));
    let r=PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap()).join(dir);
    assert!(r.join(if server{"PKI-RECEIPT.json"}else{"PUBLIC-CERTS-RECEIVED.json"}).is_file());
    (r,mode)
}
fn file(r:&Path,name:&str)->Vec<u8>{
    let p=r.join(name);let m=std::fs::metadata(&p).unwrap();
    assert!(m.is_file()&&m.len()>0&&m.len()<131072);std::fs::read(p).unwrap()
}
fn fingerprint(r:&Path)->[u8;32]{
    let s=String::from_utf8(file(r,"approved.fingerprint.txt")).unwrap();
    let s=s.trim();assert_eq!(s.len(),64);
    let mut out=[0u8;32];for(i,b)in out.iter_mut().enumerate(){*b=u8::from_str_radix(&s[i*2..i*2+2],16).unwrap();}
    out
}
fn ports_free(){for a in [LOCAL,P2P,BORSH,JSON,PRIVATE]{drop(TcpListener::bind(a).expect("QA-only port occupied"));}}
fn marker(r:&Path,name:&str,value:&str){
    let p=r.join(name);assert!(!p.exists());let tmp=r.join(format!("{name}.tmp"));
    std::fs::write(&tmp,value).unwrap();std::fs::rename(tmp,p).unwrap();
}

#[test]
fn qa_authorization_server(){
    let (r,mode)=context(true);
    let db=r.join(format!("node-{mode}"));
    let ready=format!("READY-{mode}");
    let stop=format!("STOP-{mode}.REQUEST");
    assert!(!db.exists()&&!r.join(&ready).exists()&&!r.join(&stop).exists());
    ports_free();
    let mut s=NodeSettings::from_strings("testnet10".into(),"integrated-inproc".into(),"disable".into()).unwrap();
    s.app_dir_name=db.to_string_lossy().into_owned();
    let mut e=s.effective_node.clone();
    e.p2p_listen=Some(P2P.into());e.rpc_listen=LOCAL.into();
    e.rpc_listen_borsh=Some(BORSH.into());e.rpc_listen_json=Some(JSON.into());
    e.outbound_target=0;e.inbound_limit=0;e.disable_dns_seeding=true;e.disable_upnp=true;
    e.external_ip=None;e.connect_peers.clear();e.add_peers.clear();e.unsafe_rpc=false;
    e.enable_unsynced_mining=false;e.reset_db=false;e.no_log_files=true;e.ram_scale=0.5;
    e.async_threads=2;e.perf_metrics=false;s.apply_effective_node_settings(e).unwrap();
    assert!(!s.bridge_internal_cpu_miner);
    let grant=PeerGrant{ip:CLIENT_IP.parse().unwrap(),certificate_sha256:fingerprint(&r)};
    let config=if mode=="observer"{
        ScopedRpcServerConfig::new(LOCAL.parse().unwrap(),PRIVATE.parse().unwrap(),vec![grant],
            file(&r,"qa-server.pem"),file(&r,"qa-server.key.pem"),file(&r,"qa-ca.pem"))
    }else{
        ScopedRpcServerConfig::new_testnet10_mining(LOCAL.parse().unwrap(),PRIVATE.parse().unwrap(),vec![],vec![grant],
            file(&r,"qa-server.pem"),file(&r,"qa-server.key.pem"),file(&r,"qa-ca.pem"))
    }.unwrap();
    let owner=KgwRealOwnerRuntime::new();
    let begin=Instant::now();
    let run=catch_unwind(AssertUnwindSafe(||{
        let state=owner.start_node_owner_session_scoped(&s,config).expect("native scoped owner");
        assert!(state.official_core_running&&state.owner_thread_alive&&!state.bridge_owner_active);
        let local=kgw_probe_remote_rpc_once_v1(KgwNetwork::Testnet10,LOCAL).unwrap();
        let peers=kgw_qa_peer_observation_v1(KgwNetwork::Testnet10,LOCAL).unwrap();
        assert_eq!(local.observed_network_id,"testnet-10");assert!(!local.is_synced);assert_eq!(peers.connected_peers,0);
        println!("P20B4_SERVER_READY mode={mode} network=testnet-10 synced=false peers=0 mining=false start_ms={}",begin.elapsed().as_millis());
        marker(&r,&ready,"ISOLATED_NATIVE_RPC_READY;REMOTE_AUTHORIZATION_PENDING");
        let deadline=Instant::now()+Duration::from_secs(180);
        while Instant::now()<deadline&&!r.join(&stop).exists(){std::thread::sleep(Duration::from_millis(100));}
        assert!(r.join(&stop).exists(),"explicit stop deadline expired");
        let local=kgw_probe_remote_rpc_once_v1(KgwNetwork::Testnet10,LOCAL).unwrap();
        assert!(!local.is_synced);
    }));
    let t=Instant::now();
    let stopped=owner.stop_network(KgwNetwork::Testnet10).expect("graceful QA stop");
    assert!(!stopped.owner_thread_alive&&!stopped.official_core_running&&!stopped.bridge_owner_active);
    ports_free();assert!(db.is_dir());
    println!("P20B4_SERVER_STOPPED mode={mode} ports_released=true db_preserved=true stop_ms={}",t.elapsed().as_millis());
    if let Err(p)=run{std::panic::resume_unwind(p);}
}
async fn require_denied<T,E:std::fmt::Display>(f:impl std::future::Future<Output=Result<T,E>>,name:&str,mode:&str){
    match tokio::time::timeout(Duration::from_secs(8),f).await{
        Ok(Err(e))=>{assert!(e.to_string().contains(DENIAL),"wrong error for {name}: {e}");println!("P20B4_REMOTE_EXPLICIT_DENIAL mode={mode} method={name}");}
        Ok(Ok(_))=>panic!("unauthorized method allowed: {name}"),
        Err(_)=>panic!("timeout is not proof of denial: {name}")
    }
}
#[test]
fn qa_authorization_client(){
    let(r,mode)=context(false);
    let rt=tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    rt.block_on(async{
        let cfg=ScopedRpcClientTls::new(PRIVATE.parse().unwrap(),DNS.into(),file(&r,"qa-ca.pem"),file(&r,"approved.cert.pem"),file(&r,"approved.key.pem")).unwrap();
        let c=tokio::time::timeout(Duration::from_secs(8),GrpcClient::connect_scoped(cfg)).await.unwrap().unwrap();
        let info=tokio::time::timeout(Duration::from_secs(8),c.get_server_info()).await.unwrap().unwrap();
        assert_eq!(info.network_id.to_string(),"testnet-10");assert!(!info.is_synced);
        assert!(!tokio::time::timeout(Duration::from_secs(8),c.get_sync_status()).await.unwrap().unwrap());
        println!("P20B4_REMOTE_READINESS_PASS mode={mode} network=testnet-10 synced=false");
        require_denied(c.get_system_info(),"GetSystemInfo",&mode).await;
        require_denied(c.get_peer_addresses(),"GetPeerAddresses",&mode).await;
        let addr=TEST_ADDRESS.try_into().expect("static test fixture address");
        require_denied(c.get_block_template(addr,vec![]),"GetBlockTemplate",&mode).await;
        let info=tokio::time::timeout(Duration::from_secs(8),c.get_server_info()).await.unwrap().unwrap();
        assert_eq!(info.network_id.to_string(),"testnet-10");assert!(!info.is_synced);
        tokio::time::timeout(Duration::from_secs(5),c.disconnect()).await.unwrap().unwrap();
        println!("P20B4_REMOTE_STILL_HEALTHY_AND_DISCONNECTED mode={mode}");
    });
}