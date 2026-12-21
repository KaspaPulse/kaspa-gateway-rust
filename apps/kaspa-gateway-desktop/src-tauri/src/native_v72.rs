//! Windows desktop ownership for the native passive node. No mining authority.
use kgw_native::{desktop_runtime_adapter::{DesktopRuntimeAdapter as Adapter,Launch,Mode,Phase},worker_supervisor::Network,worker_ipc::{WorkerManifest,ArtifactPin}};
use std::{sync::{Mutex,MutexGuard},collections::HashMap,io,net::SocketAddr};
use kaspa_gateway_rk_node::{NodeSettings,KaspadNodeKind};
struct Session{route:Adapter,network:Network,label:String}
static OWNER:Mutex<Option<Session>>=Mutex::new(None);
pub(super) static TRANSITION:Mutex<()>=Mutex::new(());
fn lock()->Result<MutexGuard<'static,Option<Session>>,String>{
 OWNER.try_lock().map_err(|_|"registry_busy=true;runtime_state=reconciling".to_owned())
}
pub(super) fn active()->Result<bool,String>{Ok(lock()?.is_some())}
fn project(s:&Session)->String{
 let v=s.route.view(s.network);
 let state=match v.phase{Phase::Verified if v.synced=>"READY",Phase::Verified=>"SYNCING",Phase::Starting=>"STARTING",Phase::Stopped=>"STOPPED",Phase::Uncertain=>"RPC_UNAVAILABLE"};
 let proof = v.verified_pid.map(|pid|format!("pid={pid};readiness=READY;runtime_state=running;")).unwrap_or_default();
 format!("parallel-owned-self-worker status;{proof}role=node;runtime_role=node;network={};running={};node_running={};rpc_ready={};synced={};connected_peers={};semantic_readiness={state};bridge_running=false;node_mode={};same_exe=false;external_kaspad_exe=true",s.label,v.node_running,v.node_running,v.rpc_attached,v.synced,v.peers,if s.network==Network::Tn14 {"integrated-as-daemon;isolated=true"} else {"integrated-as-passive-sync"})
}
fn open(settings:&NodeSettings)->io::Result<Session>{
 let label=settings.network.as_str().to_string();
 let network=match label.as_str(){"mainnet"=>Network::Mainnet,"testnet10"=>Network::Tn10,_=>return Err(io::Error::other("trusted passive peers required"))};
 let rpc:SocketAddr=settings.rpc_endpoint.parse().map_err(|_|io::Error::other("explicit IPv4 RPC required"))?;
 if !rpc.is_ipv4()||!rpc.ip().is_loopback()||rpc.port()==0{return Err(io::Error::other("local RPC required"))}
 let art=std::env::current_exe()?.parent().ok_or_else(||io::Error::other("missing binary directory"))?.join("kgw-v72").canonicalize()?;
 let root=std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or_else(||io::Error::other("no local application data"))?).join("KaspaGateway").join("native-v72");
 let data=root.join(&label);std::fs::create_dir_all(&data)?;
 let digest=include_str!("native_v72_host.sha256").trim();
 let manifest=WorkerManifest{family:"mainline".into(),revision:"2607c4629fe3eddad4e957247c6955358fc96e04".into(),role:"node".into(),platform:"windows".into(),wrapper:ArtifactPin{path:art.join("windows-passive-sync-host.exe"),sha256:digest.into()},engine:ArtifactPin{path:art.join("kaspad.exe"),sha256:"d626dde47cfe20f16572e0741a0baf023cd04c345ca10b748956c57352c151b1".into()}};
 for pin in [&manifest.wrapper,&manifest.engine]{if kgw_native::worker_ipc::sha256_file(&pin.path)?!=pin.sha256{return Err(io::Error::other("native package identity mismatch"))}}
 let mut route=Adapter::open(art,root,HashMap::new())?;
 if let Err(e)=route.register_passive(network,Launch{manifest,data,rpc,experimental:false},digest){route.close()?;return Err(e)}
 Ok(Session{route,network,label})
}
fn open_pq(settings: &NodeSettings) -> io::Result<Session> {
    let rpc: SocketAddr = settings.rpc_endpoint.parse().map_err(|_| io::Error::other("invalid TN14 RPC"))?;
    if !rpc.is_ipv4() || !rpc.ip().is_loopback() || rpc.port() == 0 {
        return Err(io::Error::other("TN14 requires local IPv4 RPC"));
    }
    let art = std::env::current_exe()?.parent().ok_or_else(|| io::Error::other("missing app directory"))?.join("kgw-v72").canonicalize()?;
    let root = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or_else(||io::Error::other("no application data"))?)
        .join("KaspaGateway").join("native-v72-pq");
    let data = root.join("testnet14");
    std::fs::create_dir_all(&data)?;
    let network = Network::Tn14;
    let manifest = WorkerManifest {
        family: "pq".into(), revision: "db206130e91064a22b4ddcee994f0c58d2b8a481".into(),
        role: "node".into(), platform: "windows".into(),
        wrapper: ArtifactPin { path: art.join("windows-node-qualification-host.exe"), sha256: "3faafd548be3cb40df23fdcf8fd3e5d59844ca2885efd11fb3ccf5c254eb19e9".into() },
        engine: ArtifactPin { path: art.join("PQ").join("kaspad.exe"), sha256: "ddd882fd6d849707d5a7a5fa11bdbec54c49f8a6e94c76721efdf3d1a0bcd867".into() },
    };
    let launch = Launch {manifest, data:data.canonicalize()?, rpc, experimental:true};
    let route = Adapter::open(art,root.canonicalize()?,HashMap::from([(network,launch)]))?;
    Ok(Session { route,network,label:"testnet14".into() })
}
pub(super) fn start(role:&str,settings:&NodeSettings)->Result<Option<String>,String>{
 let mut guard=lock()?;
 if guard.as_ref().is_some_and(|s|s.network==Network::Tn14) && settings.network.as_str()!="testnet14" && settings.node_kind!=KaspadNodeKind::IntegratedAsPassiveSync {return Ok(None)}
 if guard.is_some(){return Err("native owner active; reconcile before switching routes".into())}
 if settings.network.as_str()=="testnet14" {
    if role!="node" || settings.node_kind!=KaspadNodeKind::IntegratedAsDaemon {
        return Err("TN14 is available only as a manual isolated daemon. Bridge and mining are disabled.".into());
    }
    if super::kgw_existing_node_selection_v49("testnet14")?.is_some() || settings.archival || settings.enable_utxo_index || settings.effective_node.reset_db || settings.effective_node.unsafe_rpc {
        return Err("TN14 isolated mode requires a dedicated store and standard local RPC settings".into());
    }
    let session=guard.insert(open_pq(settings).map_err(|e|e.to_string())?);
    if let Err(e)=session.route.start(session.network,Mode::Daemon,false) {
        if !session.route.view(session.network).last_error.as_deref().is_some_and(|m|m.starts_with("RPC unverified;")) {
            let mut failed=guard.take().ok_or("missing TN14 owner")?;
            let stopped=failed.route.stop(Network::Tn14);
            if stopped.is_err(){*guard=Some(failed);return Err(format!("TN14 startup uncertain; stop required: {e}"))}
            failed.route.close().map_err(|err|err.to_string())?;
            return Err(e.to_string());
        }
    }
    let deadline=std::time::Instant::now()+std::time::Duration::from_secs(45);
    while session.route.view(session.network).verified_pid.is_none() {
        if std::time::Instant::now() >= deadline {
            session.route.stop(session.network).map_err(|e|e.to_string())?;
            guard.take().ok_or("missing TN14 owner")?.route.close().map_err(|e|e.to_string())?;
            return Err("TN14 RPC identity could not be verified; node stopped".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
        let _=session.route.refresh(session.network);
    }
    return Ok(Some(project(session)));
 }
 if role!="node"||settings.node_kind!=KaspadNodeKind::IntegratedAsPassiveSync{return Ok(None)}
 if !super::kgw_parallel_self_workers().lock().map_err(|_|"registry unavailable")?.is_empty(){return Err("existing worker active".into())}
 if super::kgw_existing_node_selection_v49(settings.network.as_str())?.is_some(){return Err("existing data selection requires explicit migration".into())}
 if sysinfo::System::new_all().processes().values().any(|p|p.name().to_string_lossy().eq_ignore_ascii_case("kaspad.exe")){return Err("external kaspad active; no duplicate start".into())}
 let session=guard.insert(open(settings).map_err(|e|e.to_string())?);
 session.route.start(session.network,Mode::PassiveSync,false).map_err(|e|e.to_string())?;
 Ok(Some(project(session)))
}
fn matches_session(s:&Session,n:Option<&str>,r:Option<&str>)->bool{
 n.is_none_or(|v|v.eq_ignore_ascii_case(&s.label)||v=="all"||(v=="testnet"&&s.network==Network::Tn10))&&r.is_none_or(|v|v.eq_ignore_ascii_case("node")||v=="all"||v.is_empty())
}
pub(super) fn status(n:Option<&str>,r:Option<&str>)->Result<Option<String>,String>{
 let mut guard=lock()?;
 let Some(s)=guard.as_mut().filter(|s|matches_session(s,n,r)) else{return Ok(None)};
 let _=s.route.refresh(s.network);
 Ok(Some(project(s)))
}
pub(super) fn stop(n:Option<&str>,r:Option<&str>)->Result<Option<String>,String>{
 let mut guard=lock()?;
 let Some(s)=guard.as_mut().filter(|s|matches_session(s,n,r)) else{return Ok(None)};
 s.route.stop(s.network).map_err(|e|e.to_string())?;
 let response=format!("{};graceful=true;forced=false",project(s));
 guard.take().ok_or("missing owner")?.route.close().map_err(|e|e.to_string())?;
 Ok(Some(response))
}