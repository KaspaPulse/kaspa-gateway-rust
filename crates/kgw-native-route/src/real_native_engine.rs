//! Actual Windows engine qualification; requires explicit ignored-test invocation.
//! Dedicated offline root only; cannot authorize mining or a real bridge.
#[cfg(windows)]
mod real {
 use crate::{runtime_actor::RuntimeActor,desktop_runtime_adapter::{DesktopRuntimeAdapter,Launch,Mode,Phase},worker_ipc::{ArtifactPin,WorkerManifest,sha256_file},worker_supervisor::Network,worker_admission::BridgeMode};
 use std::{fs,net::{SocketAddr,TcpListener},path::PathBuf,time::{Duration,Instant}};
 #[test] #[ignore="requires pinned native engines and dedicated isolated root"]
 fn actual_native_engine_and_rpc_witness(){
  let net=std::env::var("KGW_NATIVE_TEST_NETWORK").expect("explicit network");
  let (n,f,rev,dir)=match net.as_str(){
   "mainnet"=>(Network::Mainnet,"mainline","2607c4629fe3eddad4e957247c6955358fc96e04","MAINLINE"),
   "testnet10"=>(Network::Tn10,"mainline","2607c4629fe3eddad4e957247c6955358fc96e04","MAINLINE"),
   "testnet13"=>(Network::Tn13,"dagknight","da829d7c80c097b36560ccebadfb4cc00c5f1eb3","DAGKNIGHT"),
   "testnet14"=>(Network::Tn14,"pq","db206130e91064a22b4ddcee994f0c58d2b8a481","PQ"),_=>panic!("unrecognized network")};
  let art=PathBuf::from(std::env::var_os("KGW_NATIVE_TEST_ARTIFACT_ROOT").expect("artifact root")).canonicalize().unwrap();
  let data=PathBuf::from(std::env::var_os("KGW_NATIVE_TEST_DATA_ROOT").expect("data root")).canonicalize().unwrap();
  assert!(data.file_name().unwrap().to_string_lossy().starts_with("kgw-native-real-"));
  let node=data.join("node");let bridge=data.join("bridge");fs::create_dir(&node).unwrap();fs::create_dir(&bridge).unwrap();
  let wrapper=art.join("windows-node-qualification-host.exe");
  let engine=art.join(dir).join("kaspad.exe");let bridge_engine=art.join(dir).join("stratum-bridge.exe");
  let pin=|path:PathBuf,key:&str|{let sha256=std::env::var(key).expect("trusted build receipt");assert_eq!(sha256_file(&path).unwrap(),sha256);ArtifactPin{path,sha256}};
  let wrap=pin(wrapper,"KGW_NATIVE_WRAPPER_SHA256");
  let node_manifest=WorkerManifest{family:f.into(),revision:rev.into(),role:"node".into(),platform:"windows".into(),wrapper:wrap.clone(),engine:pin(engine,"KGW_NATIVE_ENGINE_SHA256")};
  // Even an admission bug cannot launch a real bridge through the node-only wrapper.
  let bridge_manifest=WorkerManifest{family:f.into(),revision:rev.into(),role:"bridge".into(),platform:"windows".into(),wrapper:wrap,engine:pin(bridge_engine,"KGW_NATIVE_BRIDGE_SHA256")};
  let reservation=TcpListener::bind("127.0.0.1:0").unwrap();let rpc=reservation.local_addr().unwrap();drop(reservation);
  let remote_pin=node_manifest.engine.clone();
  let rt=RuntimeActor::open(art.clone(),data.clone()).unwrap();
  let mut route=DesktopRuntimeAdapter::new(rt,[(n,Launch{manifest:node_manifest,data:node.clone(),rpc,experimental:n==Network::Tn14})].into_iter().collect());
  // Starting is not a claim of RPC readiness: permit a bounded reconciliation only
  // when the actor acknowledged start but RPC is not yet independently verified.
  if let Err(e)=route.start(n,Mode::Daemon,false){
   assert!(route.view(n).last_error.as_deref().is_some_and(|m|m.starts_with("RPC unverified;")),"native start failed: {e}");
  }
  let result=(||->Result<(),String>{
   let deadline=Instant::now()+Duration::from_secs(90);
   let o=loop{
    match route.refresh(n).and_then(|v|{
     if v.phase!=Phase::Verified||!v.rpc_attached||!v.node_running||v.bridge_running||v.synced||v.peers!=0{return Err(std::io::Error::other("desktop projection invariant"))}
     route.qualification_witness(n)
    }){Ok(o)=>break o,Err(e)=>{if Instant::now()>=deadline{return Err(format!("RPC readiness deadline: {e}"))}std::thread::sleep(Duration::from_millis(500));}}
   };
   if route.start(n,Mode::InProc,false).is_ok(){return Err("duplicate legacy-route start accepted".into())}
   if o.synced||o.connected_peers!=0{return Err("offline isolation invariant violated".into())}
   let SocketAddr::V4(remote_endpoint)=rpc else{return Err("IPv4 needed".into())};
   let target=crate::remote_attachment::RemoteTarget::new(n,remote_endpoint,o.socket_owner_pid,remote_pin.clone()).map_err(|e|e.to_string())?;
   let remote=route.attach_remote(target).map_err(|e|format!("remote attachment failed: {e}"))?;
   let rv=remote.view();
   if !rv.rpc_attached||rv.node_running||rv.bridge_running||rv.synced||rv.peers!=0||remote.network_id!=o.network_id||remote.server_version!=o.server_version{return Err("remote read-only projection mismatch".into())}
   drop(remote);
   if !route.refresh(n).map_err(|e|e.to_string())?.node_running{return Err("remote detach affected owned node".into())}
   println!("NATIVE_REMOTE_READONLY_PASS={net}");
   let p=TcpListener::bind("127.0.0.1:0").map_err(|e|e.to_string())?;let listener:SocketAddr=p.local_addr().map_err(|e|e.to_string())?;drop(p);
   let mode=if matches!(n,Network::Tn10|Network::Tn13){BridgeMode::CpuOnly}else{BridgeMode::LocalStratum(listener)};
   let err=route.qualification_negative_bridge(n,bridge_manifest,bridge.clone(),mode,n==Network::Tn14).expect_err("unsynced bridge admitted");
   if err.to_string()!="bridge admission denied"{return Err(format!("wrong admission failure: {err}"))}
   println!("NATIVE_RPC_PASS={net};network={};version={};peers={};synced={};owned_pid={};bridge_denied=true",o.network_id,o.server_version,o.connected_peers,o.synced,o.socket_owner_pid);
   Ok(())
  })();
  let stop=route.stop(n);let close=route.close();
  let stopped=stop.unwrap();close.unwrap();
  assert_eq!(stopped.phase,Phase::Stopped);assert!(!stopped.node_running&&!stopped.rpc_attached&&!stopped.bridge_running);
  assert!(!data.join("kgw-runtime-ownership.v1.lease").exists());
  let trace=fs::read_to_string(node.join("windows-host.bootstrap.log")).unwrap();
  assert!(trace.contains("graceful_exit_confirmed;active_job_processes=1"));
  println!("NATIVE_GRACEFUL_PASS={net}");result.unwrap();
 }
}
