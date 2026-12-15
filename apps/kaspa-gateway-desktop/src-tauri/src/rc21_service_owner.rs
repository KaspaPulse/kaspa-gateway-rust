//! V8: real native Kaspa worker lifecycle through the accepted SCM host.
//! Manual isolated QA services plus explicit Testnet10 boot QA. No production or miners.
#![cfg(windows)]
use crate::{integrated_runtime_commands as native,rc21_service_contract as contract,startup_gui_entry,windows_scm_host::{self,OwnedRuntime},windows_service_binding,windows_service_inventory};
use contract::Slot;
use crate::{rc21_boot_gate as boot,rc21_boot_policy as boot_policy};
use kaspa_gateway_rk_node::{KgwNetwork,kgw_probe_remote_rpc_once_v1};
use serde::Deserialize;
use sha2::{Digest,Sha256};
use std::{fs::{self,File},io::{Read,Write},net::{SocketAddr,TcpListener},os::windows::fs::MetadataExt,path::{Path,PathBuf},sync::OnceLock,time::{Duration,Instant}};
const EXE:&str="KaspaGatewayRC21.exe";
static PLAN:OnceLock<Slot>=OnceLock::new();
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Approval{schema:u32,host:String,slot:String,sha256:String,qa_only:bool}
fn err<T:std::fmt::Display>(e:T)->String{e.to_string()}
fn safe_file(path:&Path)->Result<fs::Metadata,String>{
    let meta=fs::symlink_metadata(path).map_err(err)?;
    if !meta.is_file()||meta.file_attributes()&0x400!=0{return Err("Non-plain approval or executable file".into());}
    Ok(meta)
}
fn digest(path:&Path)->Result<String,String>{
    safe_file(path)?;
    let mut f=File::open(path).map_err(err)?;
    let mut h=Sha256::new();let mut b=[0u8;65536];
    loop{let n=f.read(&mut b).map_err(err)?;if n==0{break;}h.update(&b[..n]);}
    Ok(h.finalize().iter().map(|x|format!("{x:02x}")).collect())
}
fn root()->PathBuf{PathBuf::from(contract::DATA_ROOT)}
fn appdir(slot:Slot)->PathBuf{root().join("nodes").join(slot.network())}
fn data_paths(slot:Slot)->Result<(),String>{
    for path in [root(),root().join("nodes"),appdir(slot),root().join("runtime-ownership")]{
        startup_gui_entry::verify_plain_ancestry(&path).map_err(err)?;
    }
    Ok(())
}
pub(crate) fn config_matches(slot:Slot,exe:&Path)->Result<windows_service_binding::Config,String>{
    let config=windows_service_binding::inspect_config(slot.name()).map_err(err)?;
    let image=format!("\"{}\" {} {}",exe.display(),contract::SERVICE_FLAG,slot.arg());
    let deps:Vec<String>=if slot.bridge(){vec![slot.node().name().into()]}else{Vec::new()};
    let boot_qualified=if config.start_type==2{boot::load_grant(slot,&digest(exe)?)?;true}else{false};
    if config.service_type!=0x10||!boot_policy::allowed_binding(slot.arg(),config.start_type,boot_qualified)||config.image_path!=image
        ||!config.account.eq_ignore_ascii_case(r"NT AUTHORITY\LocalService")||config.dependencies!=deps{
        return Err("QA service SCM identity, account, manual start or dependencies mismatch".into());
    }
    Ok(config)
}
fn verified_installation(slot:Slot)->Result<windows_service_binding::Config,String>{
    let install=Path::new(contract::INSTALL_ROOT);
    startup_gui_entry::verify_plain_ancestry(install).map_err(err)?;
    let exe=install.join(EXE);
    let receipt=install.join(format!("approved-{}.json",slot.arg()));
    if safe_file(&receipt)?.len()>4096{return Err("Oversize QA approval".into());}
    let bytes=fs::read(&receipt).map_err(err)?;
    if bytes.len()>4096{return Err("Oversize QA approval".into());}
    let a:Approval=serde_json::from_slice(&bytes).map_err(err)?;
    let host=std::env::var("COMPUTERNAME").map_err(err)?;
    if a.schema!=1||!a.qa_only||host.is_empty()||!a.host.eq_ignore_ascii_case(&host)||a.slot!=slot.arg()
        ||!a.sha256.eq_ignore_ascii_case(&digest(&exe)?){
        return Err("QA approval host, slot or executable digest mismatch".into());
    }
    data_paths(slot)?;
    config_matches(slot,&exe)
}
pub(crate) fn installed_digest()->Result<String,String>{digest(&installed_exe())}
pub(crate) fn installed_exe()->PathBuf{Path::new(contract::INSTALL_ROOT).join(EXE)}
fn verify_approval(slot:Slot)->Result<windows_service_binding::Config,String>{
    let exe=installed_exe();
    let current=std::env::current_exe().map_err(err)?;
    if !current.to_string_lossy().eq_ignore_ascii_case(&exe.to_string_lossy())||current.canonicalize().map_err(err)?!=exe.canonicalize().map_err(err)?{
        return Err("Service is not running the explicitly installed QA executable".into());
    }
    verified_installation(slot)
}
pub(crate) fn verify_gui_binding(slot:Slot)->Result<windows_service_binding::Config,String>{
    let config=verified_installation(slot)?;
    let current=std::env::current_exe().map_err(err)?;
    if digest(&current)?!=digest(&installed_exe())?{return Err("GUI and installed QA service executable digests differ".into());}
    Ok(config)
}
fn verify_existing_database(slot:Slot)->Result<(),String>{
    let host=std::env::var("COMPUTERNAME").map_err(err)?;
    crate::rc21_db_preservation::verify_approved(Path::new(contract::INSTALL_ROOT),&appdir(slot),slot.network(),&host)
}
pub(crate) fn gui_boot_preflight(slot:Slot)->Result<(),String>{
    verify_gui_binding(slot)?;
    if slot.bridge(){verify_gui_binding(slot.node())?;bridge_listener_preflight(slot)}
    else{verify_existing_database(slot)?;free_ports(&[slot.rpc(),slot.p2p(),slot.readiness()])}
}
/// Automatic external bridge starts only behind an explicitly armed/running
/// same-network node. A manually configured node cannot be pulled up by it.
fn auto_dependency(slot:Slot)->Result<(),String>{
    let node=slot.node();
    let cfg=verified_installation(node)?;
    if cfg.start_type!=2{return Err("Automatic bridge requires its own automatic node".into());}
    let grant=boot::load_grant(node,&digest(&installed_exe())?)?;
    if boot::current_phase(&grant)?!=boot::Phase::Claimed{return Err("Automatic node consent not claimed".into());}
    let svc=windows_service_inventory::inspect(node.name()).map_err(err)?;
    if svc.state!=windows_service_inventory::State::Running{return Err("Automatic node not running".into());}
    Ok(())
}
pub(crate) fn gui_start_preflight(slot:Slot)->Result<(),String>{
    verify_gui_binding(slot)?;
    if slot.bridge(){
        verify_gui_binding(slot.node())?;
        bridge_rpc(slot)?;
        bridge_listener_preflight(slot)
    }else{
        verify_existing_database(slot)?;
        free_ports(&[slot.rpc(),slot.p2p(),slot.readiness()])
    }
}
fn bridge_listener_preflight(slot:Slot)->Result<(),String>{
    if !slot.bridge(){return Err("Bridge preflight requires a bridge slot".into());}
    if slot.rpc_only_bridge(){Ok(())}else{free_ports(&[slot.stratum()])}
}
fn free_ports(values:&[&str])->Result<(),String>{
    let mut sockets=Vec::new();
    for endpoint in values{
        let addr:SocketAddr=endpoint.parse().map_err(err)?;
        if !addr.ip().is_loopback(){return Err("QA listener must bind loopback".into());}
        sockets.push(TcpListener::bind(addr).map_err(|e|format!("QA listener unavailable: {endpoint}: {e}"))?);
    }
    Ok(())
}
fn bridge_rpc(slot:Slot)->Result<(),String>{
    let dep=windows_service_inventory::inspect(slot.node().name()).map_err(err)?;
    if dep.state!=windows_service_inventory::State::Running||dep.pid.is_none(){return Err("QA node SCM dependency is not running".into());}
    let parent=dep.pid.ok_or("Missing SCM parent PID")?;
    config_matches(slot.node(),&installed_exe())?;
    let worker=crate::rc21_service_evidence::attested_node_dependency(&root(),slot.node(),parent,&installed_exe())?;
    let network=KgwNetwork::parse(slot.network()).map_err(err)?;
    let receipt=kgw_probe_remote_rpc_once_v1(network,slot.rpc()).map_err(err)?;
    if !contract::bridge_ready(&receipt.observed_network_id,&receipt.expected_network_id,receipt.is_synced,receipt.virtual_daa_score){
        return Err("Matching QA node has not attested full synchronization".into());
    }
    let after=windows_service_inventory::inspect(slot.node().name()).map_err(err)?;
    if after.state!=windows_service_inventory::State::Running||after.pid!=Some(parent){return Err("SCM node owner changed during RPC verification".into());}
    config_matches(slot.node(),&installed_exe())?;
    if crate::rc21_service_evidence::attested_node_dependency(&root(),slot.node(),parent,&installed_exe())?!=worker{return Err("Node owner changed during RPC verification".into());}
    Ok(())
}
/// Bounded, exclusive QA-only service evidence. No production paths or network side effects.
fn receipt(slot:Slot,phase:&str,ok:bool,detail:&str)->Result<(),String>{
    let dir=root().join("service-evidence");
    match fs::create_dir(&dir){Ok(())=>(),Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>(),Err(e)=>return Err(err(e))}
    startup_gui_entry::verify_plain_ancestry(&dir).map_err(err)?;
    let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(err)?.as_nanos();
    let path=dir.join(format!("{}-{}-{now}-{phase}.json",slot.arg(),std::process::id()));
    let record=serde_json::json!({"schema":1,"slot":slot.arg(),"parent_pid":std::process::id(),"phase":phase,"success":ok,"detail":detail.chars().take(8192).collect::<String>()});
    let bytes=serde_json::to_vec_pretty(&record).map_err(err)?;
    let mut f=fs::OpenOptions::new().create_new(true).write(true).open(path).map_err(err)?;
    f.write_all(&bytes).and_then(|()|f.sync_all()).map_err(err)
}
struct Runtime{slot:Slot,started:bool,last_health:Option<Instant>,boot:Option<boot::Grant>,launch_attempted:bool,last_sync_log:Option<Instant>,sync_logs:u8,last_log_seq:u64,attestation:Option<crate::rc21_node_attestation::Publisher>,attestation_failed:bool}
impl Runtime{
    fn refresh_attestation(&mut self){
        if self.slot.bridge(){return;}
        let result=(||->Result<(),String>{
            let p=crate::rc21_service_evidence::own_node_proof(&root(),self.slot,&installed_exe())?;
            if let Some(a)=&self.attestation{a.refresh(p)?;}else{
                let addr=self.slot.readiness().parse().map_err(err)?;
                self.attestation=Some(crate::rc21_node_attestation::Publisher::start(addr,p)?);
                receipt(self.slot,"readiness-published",true,"Exact local node identity published by its own SCM parent; read-only loopback protocol")?;
            }
            Ok(())
        })();
        if let Err(e)=result{
            self.attestation.take();
            if !self.attestation_failed{let _=receipt(self.slot,"readiness-held",false,&e);}
            self.attestation_failed=true;
        }else{self.attestation_failed=false;}
    }
    fn sync_evidence(&mut self,force:bool){
        if self.slot.bridge()||self.sync_logs>=16{return;}
        if !force&&self.last_sync_log.is_some_and(|t|t.elapsed()<Duration::from_secs(30)){return;}
        self.last_sync_log=Some(Instant::now());
        let Ok(report)=native::kgw_kgw_runtime_logs_v1(Some(self.slot.network().into()),Some("node".into()),None)else{return;};
        let mut lines=Vec::new();let mut latest=self.last_log_seq;
        for e in report.entries.iter().filter(|e|e.sequence>self.last_log_seq){
            latest=latest.max(e.sequence);
            let l=e.raw_text.to_ascii_lowercase();
            if ["ibd","pruning point","syncing","headers proof","downloaded","catchup","consensus","utxo","block processing"].iter().any(|needle|l.contains(needle))
                &&!["password","token","secret","credential","api_key","private key"].iter().any(|needle|l.contains(needle)){
                lines.push(e.raw_text.chars().take(480).collect::<String>());
            }
        }
        self.last_log_seq=latest;
        if lines.is_empty(){return;}
        let detail=lines.iter().rev().take(12).rev().cloned().collect::<Vec<_>>().join("\n");
        if receipt(self.slot,"sync-log",true,&detail).is_ok(){self.sync_logs+=1;}
    }
    fn status(&self)->Result<String,String>{
        native::kgw_runtime_owner_status_v1(Some(self.slot.network().into()),Some(self.slot.role().into()))
    }
    fn check_owner(&self)->Result<(),String>{
        let s=self.status()?;
        if !contract::owner_ready(&s,self.slot,std::process::id(),&appdir(self.slot).to_string_lossy()){
            return Err("Native worker owner/readiness does not match QA service".into());
        }
        let worker=contract::field(&s,"worker_pid").and_then(|x|x.parse::<u32>().ok()).ok_or("Missing native worker PID")?;
        if self.slot.rpc_only_bridge(){
            if !contract::rpc_only_bridge_ready(&s,self.slot){return Err("RPC-only bridge readiness not attested".into());}
            crate::rc21_tcp_owner::no_tcp_listeners(worker).map_err(err)?;
            crate::rc21_tcp_owner::established_to_peer(worker,self.slot.rpc().parse().map_err(err)?).map_err(err)?;
        }else{
            crate::rc21_service_evidence::listener_is_worker(if self.slot.bridge(){self.slot.stratum()}else{self.slot.rpc()},worker)?;
        }
        Ok(())
    }
}
impl Runtime{
    fn start_inner(&mut self)->Result<(),String>{
        let s=self.slot;
        // Re-read qualified config at dispatch; native worker start has its own atomic lease.
        let config=verify_approval(s)?;
        if !s.bridge(){verify_existing_database(s)?;}
        if !s.bridge()&&config.start_type==3{
            // SCM may otherwise implicitly start a Manual dependency when an
            // incorrectly armed bridge is requested. Fail closed before worker dispatch.
            let dep=windows_service_binding::inspect_config(s.dependent_bridge().name()).map_err(err)?;
            if dep.start_type==2{return Err("Manual node cannot serve an automatic bridge".into());}
        }
        if config.start_type==2{
            if s.bridge(){auto_dependency(s)?;}
            let g=boot::load_grant(s,&digest(&installed_exe())?)?;
            boot::claim(&g)?;
            self.boot=Some(g);
            receipt(s,"boot-claimed",true,"Exact slot QA boot consent claimed before worker dispatch")?;
        }
        self.launch_attempted=true;
        let result=if s.bridge(){
            verified_installation(s.node())?;
            if self.boot.is_some(){
                // SCM START_PENDING continues to report checkpoints; never claim
                // bridge RUNNING until its worker actually owns the listener.
                // Bounded retry avoids a permanently uninterruptible start.
                let deadline=Instant::now()+Duration::from_secs(45);
                loop{
                    auto_dependency(s)?;
                    match bridge_rpc(s){
                        Ok(())=>break,
                        Err(_) if Instant::now()<deadline=>{
                            if windows_scm_host::stop_requested(){return Err("Automatic bridge startup cancelled".into());}
                            std::thread::sleep(Duration::from_secs(2));
                        }
                        Err(e)=>return Err(format!("Automatic bridge readiness timeout: {e}")),
                    }
                }
            }else{bridge_rpc(s)?;}
            bridge_listener_preflight(s)?;
            let network=kaspa_gateway_rk_bridge::BridgeRuntimeNetwork::parse(s.network()).map_err(err)?;
            let mut settings=if s.rpc_only_bridge(){kaspa_gateway_rk_bridge::EffectiveBridgeSettings::for_network(network)}else{kaspa_gateway_rk_bridge::EffectiveBridgeSettings::default()};
            settings.global.kaspa_rpc_endpoint=s.rpc().into();
            settings.global.health_check_listen=None;
            settings.global.web_dashboard_listen=None;
            if !s.rpc_only_bridge(){
                let instance=settings.instances.get_mut(0).ok_or("Missing Mainnet bridge instance")?;
                instance.stratum_listen=s.stratum().into();instance.prometheus_listen=None;
            }
            // Validate before any dispatch. Testnet has no Stratum instance.
            settings.validate_for_network(network).map_err(err)?;
            let options=kaspa_gateway_rk_bridge::BridgeStartOptions::default();
            if options.internal_cpu_miner.enabled{return Err("Automatic mining forbidden".into());}
            native::kgw_kgw_apply_node_settings_v1(s.network().into(),"disable".into(),"official-external-node".into(),None,None,Some("bridge".into()),None,None,None,None,None,Some(settings),None,Some(options))
        }else{
            free_ports(&[s.rpc(),s.p2p(),s.readiness()])?;
            let mut settings=kaspa_gateway_rk_node::EffectiveNodeSettings::default();
            settings.rpc_listen=s.rpc().into();
            settings.p2p_listen=Some(s.p2p().into());
            settings.rpc_listen_borsh=None;
            settings.rpc_listen_json=None;
            native::kgw_kgw_apply_node_settings_v1(s.network().into(),"integrated-as-daemon".into(),"disable".into(),None,None,Some("node".into()),None,None,None,None,Some(settings),None,None,None)
        }?;
        self.started=true;
        receipt(s,"native-start",result.starts_with("parallel-owned-self-worker started;"),&result)?;
        if !result.starts_with("parallel-owned-self-worker started;"){return Err("Native start receipt missing".into());}
        self.check_owner()?;
        if !s.bridge(){
            let network=KgwNetwork::parse(s.network()).map_err(err)?;
            kgw_probe_remote_rpc_once_v1(network,s.rpc()).map_err(err)?;
            self.refresh_attestation();
        }
        Ok(())
    }
    fn healthy_inner(&mut self)->Result<(),String>{
        if self.last_health.is_some_and(|v|v.elapsed()<Duration::from_secs(5)){return Ok(());}
        self.last_health=Some(Instant::now());
        self.check_owner()?;
        if self.slot.bridge(){bridge_rpc(self.slot)?;}else{self.refresh_attestation();self.sync_evidence(false);}
        Ok(())
    }
    fn stop_inner(&mut self)->Result<(),String>{
        // Failure to persist a manual suppression still leaves a claimed state,
        // which refuses every future automatic start. Always try native cleanup.
        let reason=windows_scm_host::stop_reason();
        let gate_error=self.boot.as_ref().and_then(|g|boot::before_stop(g,reason).err());
        if !self.launch_attempted{
            return if let Some(e)=gate_error{Err(e)}else{Ok(())};
        }
        self.attestation.take();
        self.sync_evidence(true);
        // Native stop targets only this parent process's registered child for the role/network.
        let result=match native::kgw_kgw_disable_network_v1(self.slot.network().into(),Some(self.slot.role().into())){
            Ok(r)=>r,
            Err(e)=>{let _=receipt(self.slot,"native-stop",false,&e);return Err(e);}
        };
        let attested=contract::graceful_stop(&result,self.slot);
        receipt(self.slot,"native-stop",attested,&result)?;
        if contract::graceful_stop(&result,self.slot)
            ||(!self.started&&result.starts_with("parallel-owned-self-worker already stopped;")&&contract::field(&result,"already_stopped")==Some("true")){
            self.started=false;
            if let Some(e)=gate_error{return Err(e);}
            if let Some(g)=&self.boot{
                boot::after_stop(g,reason,attested)?;
                receipt(self.slot,"boot-stop",attested,&format!("reason={reason:?};graceful={attested}"))?;
            }
            Ok(())
        }else{Err(format!("Graceful stop not attested: {result}"))}
    }
}
impl OwnedRuntime for Runtime{
    fn start(&mut self)->Result<(),String>{
        let result=self.start_inner();
        if let Err(e)=&result{let _=receipt(self.slot,"start-failed",false,e);}
        result
    }
    fn healthy(&mut self)->Result<(),String>{
        let result=self.healthy_inner();
        if let Err(e)=&result{let _=receipt(self.slot,"health-failed",false,e);}
        result
    }
    fn stop_gracefully(&mut self)->Result<(),String>{
        let result=self.stop_inner();
        if let Err(e)=&result{let _=receipt(self.slot,"stop-failed",false,e);}
        result
    }
}
fn factory()->Box<dyn OwnedRuntime>{
    Box::new(Runtime{slot:*PLAN.get().expect("QA service plan missing"),started:false,last_health:None,boot:None,launch_attempted:false,last_sync_log:None,sync_logs:0,last_log_seq:0,attestation:None,attestation_failed:false})
}
/// Handles only exact QA command line; no general-purpose process or arbitrary path launch.
pub fn try_run_service()->bool{
    let args:Vec<_>=std::env::args_os().collect();
    if !args.iter().skip(1).any(|a|a==contract::SERVICE_FLAG){return false;}
    let run=||->Result<(),String>{
        if args.len()!=3||args[1]!=contract::SERVICE_FLAG{return Err("Mixed or malformed QA service arguments".into());}
        let slot=Slot::parse(args[2].to_str().ok_or("Slot encoding")?)?;
        verify_approval(slot)?;
        PLAN.set(slot).map_err(|_|"QA service plan already set")?;
        // Set only the isolated QA data path before service worker threads start.
        unsafe{
            std::env::set_var("KASPA_GATEWAY_DATA_DIR",root());
            std::env::set_var("KGW_E2E_REQUIRE_LOOPBACK_BRIDGE","1");
        }
        windows_scm_host::dispatch(slot.name(),factory).map_err(err)
    };
    if let Err(e)=run(){eprintln!("RC21 QA service refused or failed: {e}");std::process::exit(2);}
    true
}
/// Bounded native read-only probe used to confirm sync and network identity.
pub fn try_run_rpc_observation()->bool{
    let args:Vec<_>=std::env::args_os().collect();
    let peers= args.iter().skip(1).any(|a|a=="--kgw-rc21-rpc-peers-v1");
    if !peers&&!args.iter().skip(1).any(|a|a==contract::RPC_FLAG){return false;}
    let run=||->Result<(),String>{
        if args.len()!=4||args[1]!=(if peers{"--kgw-rc21-rpc-peers-v1"}else{contract::RPC_FLAG}){return Err("Malformed observation arguments".into());}
        let slot=Slot::parse(args[2].to_str().ok_or("Network encoding")?)?;
        if slot.bridge(){return Err("Observation requires a node network".into());}
        let endpoint=args[3].to_str().ok_or("Endpoint encoding")?;
        let addr:SocketAddr=endpoint.parse().map_err(err)?;
        let private=match addr.ip(){std::net::IpAddr::V4(v)=>v.is_private()||v.is_loopback(),std::net::IpAddr::V6(v)=>v.is_loopback()};
        if !private||addr.port()==0{return Err("Observation requires private numeric or loopback endpoint".into());}
        if peers {
            if endpoint!=slot.rpc(){return Err("Peer diagnostic requires exact QA RPC endpoint".into());}
            // Attest the actual isolated SCM node both before and after the diagnostic.
            let svc=windows_service_inventory::inspect(slot.name()).map_err(err)?;
            if svc.state!=windows_service_inventory::State::Running{return Err("QA node is not running".into());}
            let pid=svc.pid.ok_or("QA SCM PID unavailable")?;
            let worker=crate::rc21_service_evidence::verify_service_worker(&root(),slot,pid,&installed_exe())?;
            let r=kaspa_gateway_rk_node::kgw_real_owner_runtime::kgw_qa_peer_observation_v1(KgwNetwork::parse(slot.network()).map_err(err)?,endpoint).map_err(err)?;
            if crate::rc21_service_evidence::verify_service_worker(&root(),slot,pid,&installed_exe())?!=worker{return Err("QA owner changed during observation".into());}
            println!("{}",serde_json::to_string(&r).map_err(err)?);return Ok(());
        }
        let r=kgw_probe_remote_rpc_once_v1(KgwNetwork::parse(slot.network()).map_err(err)?,endpoint).map_err(err)?;
        println!("{}",serde_json::to_string(&r).map_err(err)?);
        Ok(())
    };
    if let Err(e)=run(){eprintln!("RC21 RPC observation failed: {e}");std::process::exit(2);}
    true
}
