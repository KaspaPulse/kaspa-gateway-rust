//! P21B native local controlled owner, actual unsynchronized Testnet10.
//! No mining, remote credentials, peers, or production database.
#![cfg(all(windows,feature="official-kaspa-runtime-mainline",feature="rkstratum_cpu_miner"))]
use kaspa_gateway_rk_node::{KgwNetwork,KgwRealOwnerRuntime,NodeSettings,kgw_probe_remote_rpc_once_v1};
use kaspa_gateway_rk_node::kgw_real_owner_runtime::kgw_qa_peer_observation_v1;
use kaspa_gateway_rk_bridge::{
 BridgeRuntimeSettings,BridgeRuntimeMode,BridgeInternalCpuMinerSettings,BridgeServiceEvent,
 BridgeOwnerRuntimeHandle,NativeObservation,bridge_service_event_from_settings_v1,
 start_controlled_testnet10_bridge_owner_v1,start_official_bridge_owner_thread_ready_v1,
 read_native_observation_v1,read_native_miner_raw_v1,
 device_status_wire::{DeviceState,ReceivedView,StatusReceiver},
 independent_miner_control::EngineId,
 independent_miner_inventory::ObservedHardware,
 independent_miner_mailbox::{OperatorMailbox,Admission,MailboxError},
 independent_miner_session::{Network,OwnerScope,OperatorRequest,Operation},
};
use std::{net::TcpListener,path::Path,panic::{catch_unwind,AssertUnwindSafe},time::{Duration,Instant}};

const ROOT:&str=r"D:\KGW-V62-SCOPED-MINER-CONTROLS\P21B-ISOLATED-CONTROLLED-TN10-QA";
const RPC:&str="127.0.0.1:36210";
const P2P:&str="127.0.0.1:36211";
const BORSH:&str="127.0.0.1:37210";
const JSON:&str="127.0.0.1:38210";
const NO_STRATUM:&str="127.0.0.1:39766";
const NO_PROM:&str="127.0.0.1:12114";
// Test fixture address only: never used for any mining or template request.
const REWARD:&str="kaspatest:qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqhqrxplya";
fn ports_free(){for a in [RPC,P2P,BORSH,JSON,NO_STRATUM,NO_PROM]{drop(TcpListener::bind(a).expect("QA port unavailable"));}}
fn event(controlled:bool)->BridgeServiceEvent{
 let e=bridge_service_event_from_settings_v1(BridgeRuntimeSettings{
  network:"testnet10".into(),mode:BridgeRuntimeMode::OfficialExternalNode,
  stratum_listen:Some(NO_STRATUM.into()),prometheus_listen:Some(NO_PROM.into()),
  kaspa_rpc_endpoint:Some(RPC.into()),
  internal_cpu_miner:BridgeInternalCpuMinerSettings{address:controlled.then(||REWARD.to_string()),..Default::default()},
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
fn observed_stopped(view:&NativeObservation,scope:OwnerScope,seq:u64)->ReceivedView{
 let end=Instant::now()+Duration::from_secs(6);
 loop{
  if let Some(bytes)=read_native_observation_v1(view,seq){
   let mut receiver=StatusReceiver::new(scope).unwrap();receiver.receive(&bytes,Instant::now()).unwrap();
   let received=receiver.view(Instant::now()).unwrap();
   assert!(received.frame.session_open&&!received.frame.measurements_current);
   assert_eq!(received.frame.worker_pid,scope.worker_pid);
   assert_eq!(received.frame.bridge_epoch,scope.bridge_epoch.to_string());
   assert_eq!(received.frame.devices.len(),1);
   let cpu=&received.frame.devices[0];
   assert_eq!(cpu.device_id,"cpu");assert_eq!(cpu.last_state,DeviceState::Stopped);
   assert!(!cpu.requested);assert!(cpu.live.is_none());
   assert!(received.combined_live_hashrate_hs.is_none());
   return received;
  }
  assert!(Instant::now()<end,"native stopped observation absent");
  std::thread::sleep(Duration::from_millis(20));
 }
}
fn request(operator:&OperatorMailbox,scope:OwnerScope,sequence:u64,operation:Operation)->Admission{
 let receipt=operator.submit(OperatorRequest{scope,sequence,operation},Instant::now()).unwrap();
 let end=Instant::now()+Duration::from_secs(4);
 loop{
  if let Some(a)=receipt.try_receive().expect("native receipt channel lost"){return a;}
  assert!(Instant::now()<end,"native request receipt missing");
  std::thread::sleep(Duration::from_millis(10));
 }
}
fn run_controlled(h:&BridgeOwnerRuntimeHandle,operator:&OperatorMailbox,view:&NativeObservation,scope:OwnerScope){
 let initial=observed_stopped(view,scope,1);
 println!("P21B_NATIVE_CONTROLLED_OWNER_STOPPED pid={} epoch={} threads={} metrics=unavailable synced=false",scope.worker_pid,scope.bridge_epoch,initial.frame.devices[0].max_threads.unwrap());
 assert!(read_native_miner_raw_v1(view).is_none(),"local legacy worker must not pretend scoped raw source");
 println!("P21B_NO_FAKE_SCOPED_LOG_SOURCE");
 let wrong=OwnerScope{bridge_epoch:scope.bridge_epoch+1,..scope};
 let r=operator.submit(OperatorRequest{scope:wrong,sequence:1,operation:Operation::Enable{engine:EngineId::Cpu,enabled:true}},Instant::now());
 assert!(matches!(r,Err(MailboxError::WrongOwner)));
 println!("P21B_WRONG_OWNER_REJECTED");
 let cpu=request(operator,scope,1,Operation::Enable{engine:EngineId::Cpu,enabled:true});
 assert_eq!(cpu.result,Err(MailboxError::SafetyClosed));assert_eq!(cpu.next_sequence,Some(1));
 println!("P21B_ACTUAL_UNSYNCED_CPU_ADMISSION_DENIED");
 let all=request(operator,scope,1,Operation::Select{engines:vec![EngineId::Cpu,EngineId::Gpu("GPU-qa-unregistered".into())]});
 assert_eq!(all.result,Err(MailboxError::SafetyClosed));assert_eq!(all.next_sequence,Some(1));
 println!("P21B_UNSYNCED_COMBINED_REQUEST_DENIED");
 for seq in 2..=5{observed_stopped(view,scope,seq);std::thread::sleep(Duration::from_millis(275));}
 attest_node();assert!(!h.is_finished());
 println!("P21B_NO_START_OR_DELAYED_METRICS");
 let stop=request(operator,scope,1,Operation::StopAll);
 assert!(stop.result.is_ok());assert_eq!(stop.next_sequence,Some(2));
 observed_stopped(view,scope,6);
 println!("P21B_EXPLICIT_STOP_ADMISSION_VERIFIED");
}
#[test]
fn p21b_native_controlled_owner_unsynced_lifecycle(){
 assert_eq!(std::env::var("KGW_P21B_ISOLATED_QA").as_deref(),Ok("V62_NATIVE_LOCAL_NO_MINING"));
 assert_eq!(std::env::var("COMPUTERNAME").unwrap().to_ascii_uppercase(),"KASPAGATEWAY");
 assert!(!Path::new(ROOT).exists(),"preserve previous evidence");ports_free();std::fs::create_dir(ROOT).unwrap();
 let mut s=NodeSettings::from_strings("testnet10".into(),"integrated-inproc".into(),"disable".into()).unwrap();
 s.app_dir_name=Path::new(ROOT).join("node").to_string_lossy().into_owned();
 let mut e=s.effective_node.clone();e.p2p_listen=Some(P2P.into());e.rpc_listen=RPC.into();e.rpc_listen_borsh=Some(BORSH.into());e.rpc_listen_json=Some(JSON.into());
 e.outbound_target=0;e.inbound_limit=0;e.disable_dns_seeding=true;e.disable_upnp=true;e.external_ip=None;e.connect_peers.clear();e.add_peers.clear();e.unsafe_rpc=false;
 e.enable_unsynced_mining=false;e.reset_db=false;e.no_log_files=true;e.ram_scale=0.5;e.async_threads=2;e.perf_metrics=false;s.apply_effective_node_settings(e).unwrap();assert!(!s.bridge_internal_cpu_miner);
 let owner=KgwRealOwnerRuntime::new();
 let result=catch_unwind(AssertUnwindSafe(||{
  let state=owner.start_node_owner_session(&s).expect("isolated local node");
  assert!(state.owner_thread_alive&&state.official_core_running&&!state.bridge_owner_active);attest_node();
  // Deliberate CPU-only QA scope, not a claim of complete GPU inventory.
  let hardware=ObservedHardware{cpu_logical_threads:std::thread::available_parallelism().unwrap().get().min(256) as u16,gpus:vec![]};
  let scope=OwnerScope{network:Network::Testnet10,worker_pid:std::process::id(),bridge_epoch:21001};
  let (h,ready,operator,view)=start_controlled_testnet10_bridge_owner_v1(event(true),scope,&hardware).expect("actual controlled local bridge");
  let check=catch_unwind(AssertUnwindSafe(||{
   assert_eq!(ready.rpc_network,"testnet-10");assert_eq!(ready.rpc_endpoint,RPC);assert_eq!(ready.listener_count(),0);
   for a in [NO_STRATUM,NO_PROM]{drop(TcpListener::bind(a).unwrap());}
   run_controlled(&h,&operator,&view,scope);
  }));
  operator.close();let start=Instant::now();h.join().expect("controlled owner graceful join");
  assert!(read_native_observation_v1(&view,7).is_none());
  let r=operator.submit(OperatorRequest{scope,sequence:2,operation:Operation::StopAll},Instant::now());
  assert!(matches!(r,Err(MailboxError::Closed)));
  println!("P21B_NATIVE_CONTROLLED_JOINED observation_invalidated=true elapsed_ms={}",start.elapsed().as_millis());
  if let Err(p)=check{std::panic::resume_unwind(p);}
  attest_node();
  let (h,r)=start_official_bridge_owner_thread_ready_v1(event(false)).expect("bridge reservation released");
  let check=catch_unwind(AssertUnwindSafe(||{assert_eq!(r.rpc_network,"testnet-10");assert_eq!(r.listener_count(),0);}));
  h.join().expect("replacement bridge joined");if let Err(p)=check{std::panic::resume_unwind(p);}
  println!("P21B_RESERVATION_RELEASED_AFTER_JOIN");attest_node();
 }));
 let stop=Instant::now();let state=owner.stop_network(KgwNetwork::Testnet10).expect("isolated node graceful stop");
 assert!(!state.owner_thread_alive&&!state.official_core_running&&!state.bridge_owner_active);ports_free();assert!(Path::new(&s.app_dir_name).is_dir());
 println!("P21B_NODE_JOINED ports_released=true db_preserved=true elapsed_ms={}",stop.elapsed().as_millis());
 if let Err(p)=result{std::panic::resume_unwind(p);}
}