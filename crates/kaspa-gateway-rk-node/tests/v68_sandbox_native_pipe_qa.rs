//! V68: native unsynced Testnet10 node + child bridge in an offline Windows Sandbox.
//! Opt-in, ignored by default; never run on the host. Based on P21C without
//! changing its original host restriction. The sandbox discards its local DB.
//! No peers, no mining, no external listeners or credentials.
#![cfg(all(windows,feature="official-kaspa-runtime-mainline",feature="rkstratum_cpu_miner"))]
use kaspa_gateway_rk_node::{KgwNetwork,KgwRealOwnerRuntime,NodeSettings,kgw_probe_remote_rpc_once_v1};
use kaspa_gateway_rk_node::kgw_real_owner_runtime::kgw_qa_peer_observation_v1;
use kaspa_gateway_rk_bridge::{
 BridgeRuntimeSettings,BridgeRuntimeMode,BridgeInternalCpuMinerSettings,
 bridge_service_event_from_settings_v1,start_controlled_testnet10_bridge_owner_v1,
 read_native_observation_v1,read_native_miner_raw_v1,
 independent_miner_inventory::ObservedHardware,
 independent_miner_session::{Network,OwnerScope},
 independent_miner_winpipe::{PipeServer,ParentPipe,connect_child},
 independent_miner_pipe::{serve_with_status,PipeError},
 device_status_wire::{DeviceState,StatusReceiver},
};
use std::{net::TcpListener,path::Path,panic::{catch_unwind,AssertUnwindSafe},time::{Duration,Instant},
 process::{Child,Command,Stdio},fs::OpenOptions,io::BufReader};

const ROOT:&str=r"C:\KGW-V68-NATIVE-QA";
const RPC:&str="127.0.0.1:36210";
const P2P:&str="127.0.0.1:36211";
const BORSH:&str="127.0.0.1:37210";
const JSON:&str="127.0.0.1:38210";
const NO_STRATUM:&str="127.0.0.1:39766";
const NO_PROM:&str="127.0.0.1:12114";
const REWARD:&str="kaspatest:qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqhqrxplya";
#[link(name="advapi32")]
unsafe extern "system" {
 fn GetUserNameW(buffer:*mut u16,len:*mut u32)->i32;
}
fn actual_windows_user()->Option<String>{
 let mut buffer=[0u16;257];
 let mut len=buffer.len() as u32;
 let ok=unsafe{GetUserNameW(buffer.as_mut_ptr(),&mut len)};
 if ok==0||len==0||len as usize>buffer.len(){return None;}
 String::from_utf16(&buffer[..len as usize-1]).ok()
}
fn require_scope(){
 assert_eq!(std::env::var("KGW_V68_SANDBOX_QA").as_deref(),Ok("OFFLINE_NATIVE_PIPE_NO_MINING"));
 assert_eq!(actual_windows_user().as_deref(),Some("WDAGUtilityAccount"),"real Windows sandbox user required");
 assert!(!Path::new(r"C:\KGW-V67\repo").exists(),"host repository must not be exposed");
 let current=std::env::current_exe().unwrap().canonicalize().unwrap();
 let expected=Path::new(r"C:\KGWQA\v68-native-pipe.exe").canonicalize().unwrap();
 assert_eq!(current,expected,"exact sandbox-local executable");
 // Defense in depth: reject even an opted-in guest with an active network
 // adapter or default route. The host launcher separately verifies .wsb
 // Networking=Disable before launch. Failure to inspect is a denial.
 let output=Command::new(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe")
  .args(["-NoProfile","-NonInteractive","-Command",
  "$ErrorActionPreference='Stop'; if (@(Get-NetAdapter | Where-Object Status -eq 'Up').Count -ne 0) { exit 71 }; if (@(Get-NetRoute | Where-Object { $_.DestinationPrefix -in @('0.0.0.0/0','::/0') }).Count -ne 0) { exit 72 }; exit 0"])
  .output().expect("offline guest network inspection");
 assert!(output.status.success(),"offline guest attestation denied: {}",output.status);
 println!("V68_SANDBOX_SCOPE_OFFLINE_ATTESTED");
}
fn ports_free(){for a in [RPC,P2P,BORSH,JSON,NO_STRATUM,NO_PROM]{drop(TcpListener::bind(a).expect("QA port unavailable"));}}
fn attest_node(){
 let rpc=kgw_probe_remote_rpc_once_v1(KgwNetwork::Testnet10,RPC).unwrap();
 assert_eq!(rpc.observed_network_id,"testnet-10");assert!(!rpc.is_synced);
 let p=kgw_qa_peer_observation_v1(KgwNetwork::Testnet10,RPC).unwrap();
 assert_eq!(p.observed_network_id,"testnet-10");assert!(!p.is_synced);assert_eq!(p.connected_peers,0);assert_eq!(p.outbound_peers,0);assert_eq!(p.ibd_peers,0);
}
#[test]
#[ignore = "requires explicitly opted-in offline Windows Sandbox"]
fn v68_controlled_child(){
 let Ok(parent)=std::env::var("KGW_V68_NATIVE_PARENT_PID")else{return;};
 require_scope();let parent:u32=parent.parse().unwrap();
 let epoch:u64=std::env::var("KGW_V68_NATIVE_EPOCH").unwrap().parse().unwrap();
 assert!(Path::new(ROOT).join("node").is_dir());attest_node();
 let file=connect_child(parent,epoch,Duration::from_secs(5)).expect("kernel verified exact parent");
 let mut reader=BufReader::new(file.try_clone().unwrap());let mut writer=file;
 let scope=OwnerScope{network:Network::Testnet10,worker_pid:std::process::id(),bridge_epoch:epoch};
 let e=bridge_service_event_from_settings_v1(BridgeRuntimeSettings{
  network:"testnet10".into(),mode:BridgeRuntimeMode::OfficialExternalNode,
  stratum_listen:Some(NO_STRATUM.into()),prometheus_listen:Some(NO_PROM.into()),
  kaspa_rpc_endpoint:Some(RPC.into()),
  internal_cpu_miner:BridgeInternalCpuMinerSettings{address:Some(REWARD.into()),..Default::default()},
  explicit_runtime_opt_in:true,
 }).unwrap();assert!(!e.internal_cpu_miner.enabled);
 let hardware=ObservedHardware{cpu_logical_threads:std::thread::available_parallelism().unwrap().get().min(2) as u16,gpus:vec![]};
 let (h,ready,operator,view)=start_controlled_testnet10_bridge_owner_v1(e,scope,&hardware).expect("actual child controlled bridge");
 let result=catch_unwind(AssertUnwindSafe(||{
  assert_eq!(ready.rpc_network,"testnet-10");assert_eq!(ready.rpc_endpoint,RPC);assert_eq!(ready.listener_count(),0);
  assert!(read_native_miner_raw_v1(&view).is_none(),"legacy local pipe never claims scoped raw source");
  let mark=Path::new(ROOT).join("CHILD-READY");
  std::fs::write(mark.with_extension("tmp"),format!("{}",scope.worker_pid)).unwrap();std::fs::rename(mark.with_extension("tmp"),mark).unwrap();
  println!("V68_NATIVE_CHILD_NATIVE_BRIDGE_READY pid={}",scope.worker_pid);
  let result=serve_with_status(operator,&mut reader,&mut writer,|seq|read_native_observation_v1(&view,seq));
  assert_eq!(result,Err(PipeError::Rejected),"expected explicit unsynced rejection");
  println!("V68_NATIVE_CHILD_REJECTION_DISARMED_PIPE");
 }));
 h.join().expect("actual child owner join");
 assert!(read_native_observation_v1(&view,100).is_none());
 println!("V68_NATIVE_CHILD_OWNER_JOINED");
 if let Err(p)=result{std::panic::resume_unwind(p);}
}
fn spawn_child(epoch:u64)->Child{
 let stdout=OpenOptions::new().create_new(true).write(true).open(Path::new(ROOT).join("child.stdout.log")).unwrap();
 let stderr=OpenOptions::new().create_new(true).write(true).open(Path::new(ROOT).join("child.stderr.log")).unwrap();
 Command::new(std::env::current_exe().unwrap()).args(["--ignored","--exact","v68_controlled_child","--nocapture","--test-threads=1"])
  .env("KGW_V68_NATIVE_PARENT_PID",std::process::id().to_string()).env("KGW_V68_NATIVE_EPOCH",epoch.to_string())
  .stdin(Stdio::null()).stdout(Stdio::from(stdout)).stderr(Stdio::from(stderr)).spawn().unwrap()
}
fn stopped_view(pipe:&ParentPipe,receiver:&mut StatusReceiver){
 let end=Instant::now()+Duration::from_secs(5);
 loop{
  if let Some((seq,bytes))=pipe.status().expect("actual native status exchange"){
   receiver.receive(&bytes,Instant::now()).unwrap();let v=receiver.view(Instant::now()).unwrap();
   assert_eq!(v.frame.sequence,seq.to_string());assert!(v.frame.session_open&&!v.frame.measurements_current);
   assert_eq!(v.frame.devices.len(),1);
   let cpu=&v.frame.devices[0];assert_eq!(cpu.device_id,"cpu");assert_eq!(cpu.last_state,DeviceState::Stopped);
   assert!(!cpu.requested);assert!(cpu.live.is_none());assert!(v.combined_live_hashrate_hs.is_none());
   return;
  }
  assert!(Instant::now()<end,"native observation unavailable");std::thread::sleep(Duration::from_millis(30));
 }
}
#[test]
#[ignore = "requires explicitly opted-in offline Windows Sandbox"]
fn v68_actual_parent_child_control_pipe(){
 require_scope();assert!(std::env::var("KGW_V68_NATIVE_PARENT_PID").is_err());
 assert!(!Path::new(ROOT).exists(),"preserve QA evidence");ports_free();std::fs::create_dir(ROOT).unwrap();
 let mut s=NodeSettings::from_strings("testnet10".into(),"integrated-inproc".into(),"disable".into()).unwrap();
 s.app_dir_name=Path::new(ROOT).join("node").to_string_lossy().into_owned();
 let mut e=s.effective_node.clone();e.p2p_listen=Some(P2P.into());e.rpc_listen=RPC.into();e.rpc_listen_borsh=Some(BORSH.into());e.rpc_listen_json=Some(JSON.into());
 e.outbound_target=0;e.inbound_limit=0;e.disable_dns_seeding=true;e.disable_upnp=true;e.external_ip=None;e.connect_peers.clear();e.add_peers.clear();e.unsafe_rpc=false;e.enable_unsynced_mining=false;e.reset_db=false;e.no_log_files=true;e.ram_scale=0.5;e.async_threads=2;e.perf_metrics=false;
 s.apply_effective_node_settings(e).unwrap();assert!(!s.bridge_internal_cpu_miner);
 let owner=KgwRealOwnerRuntime::new();
 let result=catch_unwind(AssertUnwindSafe(||{
  let st=owner.start_node_owner_session(&s).unwrap();assert!(st.official_core_running&&!st.bridge_owner_active);attest_node();
  let server=PipeServer::new().expect("actual Windows local pipe");let epoch=server.epoch();
  let mut child=spawn_child(epoch);let child_pid=child.id();
  let child_result=catch_unwind(AssertUnwindSafe(||{
   let pipe=server.accept(child_pid,Duration::from_secs(20)).expect("kernel verified exact child");
   assert_eq!(pipe.scope().worker_pid,child_pid);assert_eq!(pipe.scope().bridge_epoch,epoch);
   let end=Instant::now()+Duration::from_secs(25);
   let ready=Path::new(ROOT).join("CHILD-READY");
   while !ready.is_file(){assert!(Instant::now()<end,"child readiness deadline");assert!(child.try_wait().unwrap().is_none(),"child exited early");std::thread::sleep(Duration::from_millis(20));}
   assert_eq!(std::fs::read_to_string(ready).unwrap(),child_pid.to_string());
   println!("V68_NATIVE_KERNEL_ATTESTED_PARENT_CHILD pid={child_pid}");
   let mut receiver=StatusReceiver::new(pipe.scope()).unwrap();
   stopped_view(&pipe,&mut receiver);println!("V68_NATIVE_ACTUAL_PIPE_STATUS_NO_FAKE_METRICS");
   let receipt=pipe.request("stop-all").expect("stop admission over real pipe");
   assert!(receipt.accepted);assert_eq!(receipt.sequence,1);assert_eq!(receipt.next_sequence,2);
   println!("V68_NATIVE_ACTUAL_PIPE_STOP_ADMITTED_NOT_EXECUTED");
   stopped_view(&pipe,&mut receiver);
   attest_node();
   let receipt=pipe.request_admission("enable cpu").expect("verified negative admission");
   assert!(!receipt.accepted);assert_eq!(receipt.error_code,Some("safety_closed"));assert_eq!(receipt.sequence,2);
   assert!(!pipe.is_open());assert!(pipe.request("enable cpu").is_err());assert!(pipe.status().is_err());
   println!("V68_NATIVE_ACTUAL_PIPE_UNSYNCED_START_DENIED_AND_CLOSED");
  }));
  // Parent pipe is dropped on both success and unwind. Only the exact spawned
  // QA child may be terminated if it cannot exit by its own bounded deadline.
  let end=Instant::now()+Duration::from_secs(15);
  let status=loop{
   if let Some(status)=child.try_wait().unwrap(){break status;}
   if Instant::now()>=end{let _=child.kill();let _=child.wait();panic!("QA child did not join; forced QA-only cleanup");}
   std::thread::sleep(Duration::from_millis(30));
  };
  let out=std::fs::read_to_string(Path::new(ROOT).join("child.stdout.log")).unwrap();
  let err=std::fs::read_to_string(Path::new(ROOT).join("child.stderr.log")).unwrap();print!("{out}");eprint!("{err}");
  if let Err(p)=child_result{std::panic::resume_unwind(p);}
  assert!(status.success());
  for m in ["V68_NATIVE_CHILD_NATIVE_BRIDGE_READY","V68_NATIVE_CHILD_REJECTION_DISARMED_PIPE","V68_NATIVE_CHILD_OWNER_JOINED"]{assert!(out.contains(m));}
  attest_node();println!("V68_NATIVE_NODE_REMAINS_HEALTHY_AFTER_PIPE_CLOSE");
 }));
 let t=Instant::now();let st=owner.stop_network(KgwNetwork::Testnet10).expect("isolated node graceful stop");
 assert!(!st.official_core_running&&!st.owner_thread_alive&&!st.bridge_owner_active);ports_free();assert!(Path::new(&s.app_dir_name).is_dir());
 println!("V68_NATIVE_ISOLATED_NODE_JOINED ports_released=true db_preserved=true elapsed_ms={}",t.elapsed().as_millis());
 if let Err(p)=result{std::panic::resume_unwind(p);}
}