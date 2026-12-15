//! Trusted native-only registry and desktop controller for scoped remote RPC.
//! No secrets, paths, raw PEM, or arbitrary endpoints are accepted by IPC.
//! Registration is deliberately a native enrollment boundary, not a Tauri command.
use crate::{KgwNetwork, KgwPersistentRemoteStatusV1};
use crate::kgw_persistent_remote::{
    kgw_persistent_remote_start_scoped_v1, kgw_persistent_remote_status_v1,
    kgw_persistent_remote_stop_v1,
};
use kaspa_gateway_rk_bridge::{
    BridgeOwnerRuntimeHandle, BridgeRuntimeMode, BridgeRuntimeSettings,
    bridge_service_event_from_settings_v1, start_scoped_testnet10_bridge_owner_v1,
};
pub use kaspa_grpc_client_mainline::ScopedRpcClientTls;
#[cfg(feature="rkstratum_cpu_miner")]
use crate::kgw_scoped_miner_ui::{ScopedMinerUi,LocalMinerView,RequestReceipt};
#[cfg(feature="rkstratum_cpu_miner")]
#[path="kgw_scoped_epoch.rs"]
mod scoped_epoch;
use serde::Serialize;
use std::{collections::BTreeMap, sync::{Mutex, OnceLock}};

const MAX_PROFILES: usize = 16;
// Scoped remote mining release qualification is native build evidence, not a
// WebView preference or an environment override. Observer and existing local
// worker modes are unaffected. Explicit Stop remains available.
// Qualification evidence: docs/operations/V64-TN10-SCOPED-MINER-QUALIFICATION-20261203.md
const SCOPED_MINER_GUI_RELEASE_QUALIFIED:bool=true;
fn scoped_controls_qualified()->bool{
    cfg!(all(windows,feature="rkstratum_cpu_miner"))&&SCOPED_MINER_GUI_RELEASE_QUALIFIED
}
pub fn require_scoped_miner_gui_release_v1()->Result<(),String>{
    if !scoped_controls_qualified(){
        return Err("Scoped remote mining GUI awaits live authorization and exclusive-owner release qualification".into());
    }
    Ok(())
}
fn controlled_start_allowed(qualified:bool,verified:bool,bridge_present:bool,controlled_present:bool,closing:bool)->bool{
    qualified&&verified&&!bridge_present&&!controlled_present&&!closing
}
fn native_bridge_state(bridge_present:bool,verified:bool,has_error:bool,controlled_closed:bool)->&'static str{
    if bridge_present{
        if verified&&!has_error&&!controlled_closed{"running"}else{"stopping"}
    }else if has_error{"faulted"}else{"stopped"}
}

#[derive(Clone, Debug, Serialize)]
pub struct PublicScopedProfile {
    pub id: String,
    pub network: String,
    pub endpoint: String,
}

#[derive(Clone)]
struct ApprovedProfile {
    info: PublicScopedProfile,
    config: ScopedRpcClientTls,
}

#[derive(Clone, Debug, Serialize)]
pub struct ScopedDesktopStatus {
    pub selected_profile: Option<PublicScopedProfile>,
    pub remote: Option<KgwPersistentRemoteStatusV1>,
    pub bridge_state: String,
    pub bridge_error: Option<String>,
    pub can_start_bridge: bool,
    pub mining_enabled: bool,
    pub controlled_miner_attached: bool,
    pub controlled_miner_pid: Option<u32>,
    pub controlled_miner_epoch: Option<String>,
    pub controlled_miner_release_qualified:bool,
    pub can_start_controlled_miner:bool,
    pub can_control_miner:bool,
}

#[derive(Default)]
struct Owner {
    profiles: BTreeMap<String, ApprovedProfile>,
    active: Option<String>,
    bridge: Option<BridgeOwnerRuntimeHandle>,
    bridge_error: Option<String>,
    #[cfg(feature="rkstratum_cpu_miner")]
    controlled:Option<ScopedMinerUi>,
    closing: bool,
}
static OWNER: OnceLock<Mutex<Owner>> = OnceLock::new();
fn owner() -> &'static Mutex<Owner> { OWNER.get_or_init(|| Mutex::new(Owner::default())) }
fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
fn ensure_open(o:&Owner)->Result<(),String>{
    if o.closing {Err("desktop shutdown in progress; native start refused".into())}else{Ok(())}
}
fn check_profile(id:&str, network:KgwNetwork) -> Result<(),String> {
    if !valid_id(id) { return Err("invalid approved profile identifier".into()); }
    if network != KgwNetwork::Testnet10 { return Err("scoped desktop bridge is qualified only for Testnet10".into()); }
    Ok(())
}
fn matching_verified(remote: Option<&KgwPersistentRemoteStatusV1>, profile: &PublicScopedProfile) -> bool {
    remote.is_some_and(|s| s.endpoint == profile.endpoint && s.network == profile.network
        && s.attached && s.network_verified && s.persistent_connection
        && !s.local_core_started && !s.mining_enabled && s.state == "attached")
}

/// A native enrollment provider must authenticate and approve this profile first.
/// No UI command invokes this function with user-supplied credentials.
pub fn register_approved_profile_v1(
    id: &str,
    network: KgwNetwork,
    config: ScopedRpcClientTls,
) -> Result<PublicScopedProfile,String> {
    check_profile(id,network)?;
    let mut o=owner().lock().map_err(|_|"scoped desktop owner lock poisoned")?;
    ensure_open(&o)?;
    if o.active.is_some() || o.bridge.is_some() { return Err("stop the scoped owner before changing enrollment".into()); }
    if o.profiles.contains_key(id) || o.profiles.len()>=MAX_PROFILES {
        return Err("duplicate profile or profile limit reached".into());
    }
    let info=PublicScopedProfile{id:id.into(),network:network.as_str().into(),endpoint:config.url()};
    o.profiles.insert(id.into(),ApprovedProfile{info:info.clone(),config});
    Ok(info)
}
/// Replace the full approved set atomically, only from a trusted native provider.
pub fn replace_approved_profiles_v1(
    profiles:Vec<(String,KgwNetwork,ScopedRpcClientTls)>
)->Result<usize,String>{
    if profiles.len()>MAX_PROFILES{return Err("approved profile limit exceeded".into());}
    let mut prepared=BTreeMap::new();
    for (id,network,config) in profiles{
        check_profile(&id,network)?;
        let info=PublicScopedProfile{id:id.clone(),network:network.as_str().into(),endpoint:config.url()};
        if prepared.insert(id,ApprovedProfile{info,config}).is_some(){return Err("duplicate approved profile".into());}
    }
    let mut o=owner().lock().map_err(|_|"scoped desktop owner lock poisoned")?;
    ensure_open(&o)?;
    if o.active.is_some()||o.bridge.is_some()||kgw_persistent_remote_status_v1()?.is_some(){
        return Err("stop remote ownership before changing enrollment".into());
    }
    let count=prepared.len();o.profiles=prepared;Ok(count)
}
pub fn remove_approved_profile_v1(id:&str)->Result<(),String>{
    if !valid_id(id){return Err("invalid profile id".into());}
    let mut o=owner().lock().map_err(|_|"scoped desktop owner lock poisoned")?;
    ensure_open(&o)?;
    if o.active.is_some()||o.bridge.is_some(){return Err("stop the scoped owner before removing enrollment".into());}
    o.profiles.remove(id).ok_or("profile not enrolled")?;
    Ok(())
}
pub fn profiles_v1()->Result<Vec<PublicScopedProfile>,String>{
    let o=owner().lock().map_err(|_|"scoped desktop owner lock poisoned")?;
    Ok(o.profiles.values().map(|p|p.info.clone()).collect())
}
fn close_controlled(o:&mut Owner){
    #[cfg(feature="rkstratum_cpu_miner")]
    if let Some(c)=o.controlled.as_mut(){c.close();}
    #[cfg(not(feature="rkstratum_cpu_miner"))]
    let _=o;
}
fn forget_controlled(o:&mut Owner){
    close_controlled(o);
    #[cfg(feature="rkstratum_cpu_miner")]
    {o.controlled=None;}
}
fn controlled_attached(o:&Owner)->bool{
    #[cfg(feature="rkstratum_cpu_miner")]
    {o.controlled.is_some()}
    #[cfg(not(feature="rkstratum_cpu_miner"))]
    {let _=o;false}
}
fn controlled_closed(o:&Owner)->bool{
    #[cfg(feature="rkstratum_cpu_miner")]
    {o.controlled.as_ref().is_some_and(ScopedMinerUi::closed)}
    #[cfg(not(feature="rkstratum_cpu_miner"))]
    {let _=o;false}
}
fn request_closed_control_stop(o:&mut Owner){
    if let Some(h)=o.bridge.as_ref(){
        h.request_stop();
        o.bridge_error.get_or_insert_with(||"native miner control closed; bridge stop requested".into());
    }
}
fn snapshot(o:&mut Owner)->Result<ScopedDesktopStatus,String>{
    let profile=o.active.as_ref().and_then(|id|o.profiles.get(id)).map(|p|p.info.clone());
    let remote=if profile.is_some(){kgw_persistent_remote_status_v1()?}else{None};
    let ready=profile.as_ref().is_some_and(|p|matching_verified(remote.as_ref(),p));
    if o.bridge.as_ref().is_some_and(|h|h.is_finished()) {
        forget_controlled(o);
        if let Some(h)=o.bridge.take() {
            if h.join().is_err(){o.bridge_error=Some("native bridge ended; explicit restart required".into());}
        }
    }
    if !ready {
        close_controlled(o);
        if let Some(h)=o.bridge.as_ref() {
            h.request_stop();
            o.bridge_error=Some("verified remote attachment lost; bridge stop requested".into());
        }
    }
    let control_closed=controlled_closed(o);
    if control_closed{request_closed_control_stop(o);}
    let bridge_state=native_bridge_state(o.bridge.is_some(),ready,o.bridge_error.is_some(),control_closed);
    #[cfg(feature="rkstratum_cpu_miner")]
    let (miner_pid,miner_epoch)=o.controlled.as_ref().map(|c|{let scope=c.scope();(Some(scope.worker_pid),Some(scope.bridge_epoch.to_string()))}).unwrap_or((None,None));
    #[cfg(not(feature="rkstratum_cpu_miner"))]
    let (miner_pid,miner_epoch)=(None,None);
    let qualified=scoped_controls_qualified();
    #[cfg(feature="rkstratum_cpu_miner")]
    let control_open=o.controlled.as_ref().is_some_and(|c|!c.closed());
    #[cfg(not(feature="rkstratum_cpu_miner"))]
    let control_open=false;
    Ok(ScopedDesktopStatus{selected_profile:profile,remote,bridge_state:bridge_state.into(),
        bridge_error:o.bridge_error.clone(),can_start_bridge:ready&&o.bridge.is_none()&&!o.closing,
        // The persistent remote session itself remains read-only. Actual engine
        // states are available only from the separate local native observation.
        mining_enabled:false,controlled_miner_attached:controlled_attached(o),controlled_miner_pid:miner_pid,controlled_miner_epoch:miner_epoch,
        controlled_miner_release_qualified:qualified,
        can_start_controlled_miner:controlled_start_allowed(qualified,ready,o.bridge.is_some(),controlled_attached(o),o.closing),
        can_control_miner:qualified&&ready&&bridge_state=="running"&&control_open&&!o.closing})
}
pub fn status_v1()->Result<ScopedDesktopStatus,String>{
    let mut o=owner().lock().map_err(|_|"scoped desktop owner lock poisoned")?;
    snapshot(&mut o)
}
pub fn start_v1(id:&str)->Result<ScopedDesktopStatus,String>{
    if !valid_id(id){return Err("invalid approved profile identifier".into());}
    let mut o=owner().lock().map_err(|_|"scoped desktop owner lock poisoned")?;
    ensure_open(&o)?;
    if o.active.is_some()||o.bridge.is_some(){return Err("scoped remote already owned; explicit Stop required".into());}
    let profile=o.profiles.get(id).cloned().ok_or("no approved native enrollment for this profile")?;
    kgw_persistent_remote_start_scoped_v1(KgwNetwork::Testnet10,profile.config)?;
    o.active=Some(id.into());o.bridge_error=None;
    snapshot(&mut o)
}
pub fn bridge_start_v1()->Result<ScopedDesktopStatus,String>{
    let mut o=owner().lock().map_err(|_|"scoped desktop owner lock poisoned")?;
    ensure_open(&o)?;
    let state=snapshot(&mut o)?;
    if !state.can_start_bridge{return Err("verified scoped remote attachment required; no mining or listener authorized".into());}
    let info=state.selected_profile.ok_or("no active scoped profile")?;
    let profile=o.profiles.get(&info.id).cloned().ok_or("profile not enrolled")?;
    let endpoint=info.endpoint.strip_prefix("https://").ok_or("invalid scoped endpoint")?;
    let event=bridge_service_event_from_settings_v1(BridgeRuntimeSettings{
        network:"testnet10".into(),mode:BridgeRuntimeMode::OfficialExternalNode,
        stratum_listen:None,prometheus_listen:None,kaspa_rpc_endpoint:Some(endpoint.into()),
        internal_cpu_miner:Default::default(),explicit_runtime_opt_in:true,
    }).map_err(|_|"native bridge settings refused")?;
    let (h,ready)=start_scoped_testnet10_bridge_owner_v1(event,profile.config)
        .map_err(|_|"native scoped bridge attachment refused")?;
    let live=kgw_persistent_remote_status_v1();
    if ready.rpc_network!="testnet-10"||ready.rpc_endpoint!=info.endpoint||ready.listener_count()!=0
        || !live.as_ref().is_ok_and(|s|matching_verified(s.as_ref(),&info)) {
        let _=h.join();
        return Err("scoped bridge readiness no longer matches verified remote".into());
    }
    o.bridge=Some(h);o.bridge_error=None;snapshot(&mut o)
}
fn stop_bridge(o:&mut Owner)->Result<(),String>{
    forget_controlled(o);
    if let Some(h)=o.bridge.take(){
        if h.join().is_err(){
            o.bridge_error=Some("native bridge stop reported a terminal failure".into());
            return Err("native bridge stop reported a terminal failure".into());
        }
    }
    o.bridge_error=None;Ok(())
}
/// Explicit native controlled attachment. A trusted desktop caller supplies
/// the selected profile identity and independently observed local hardware.
/// The GUI release gate and explicit reward selection remain required.
/// Server-side mining grant
/// and same-client synchronized Testnet10 verification remain mandatory.
#[cfg(feature="rkstratum_cpu_miner")]
pub fn bridge_start_controlled_native_v1(
    expected_profile_id:&str,reward:String,hardware:&kaspa_gateway_rk_bridge::independent_miner_inventory::ObservedHardware,
)->Result<ScopedDesktopStatus,String>{
    use kaspa_gateway_rk_bridge::{
        BridgeInternalCpuMinerSettings,start_scoped_controlled_testnet10_bridge_owner_v1,
        independent_miner_session::{Network,OwnerScope},
    };
    require_scoped_miner_gui_release_v1()?;
    if !valid_id(expected_profile_id){return Err("invalid approved profile identifier".into());}
    if reward.is_empty()||reward.len()>160||reward.trim()!=reward{return Err("explicit Testnet10 reward required".into());}
    let mut o=owner().lock().map_err(|_|"scoped desktop owner lock poisoned")?;
    ensure_open(&o)?;
    let state=snapshot(&mut o)?;
    if !state.can_start_controlled_miner{return Err("verified remote and exclusive stopped scoped bridge required".into());}
    let info=state.selected_profile.ok_or("no active scoped profile")?;
    if info.id!=expected_profile_id{return Err("selected native profile changed; explicit new request required".into());}
    let profile=o.profiles.get(&info.id).cloned().ok_or("profile not enrolled")?;
    let endpoint=info.endpoint.strip_prefix("https://").ok_or("invalid scoped endpoint")?;
    let event=bridge_service_event_from_settings_v1(BridgeRuntimeSettings{
        network:"testnet10".into(),mode:BridgeRuntimeMode::OfficialExternalNode,
        stratum_listen:None,prometheus_listen:None,kaspa_rpc_endpoint:Some(endpoint.into()),
        internal_cpu_miner:BridgeInternalCpuMinerSettings{address:Some(reward),..Default::default()},
        explicit_runtime_opt_in:true,
    }).map_err(|_|"native controlled bridge settings refused")?;
    let epoch=scoped_epoch::next_epoch()?;
    let scope=OwnerScope{network:Network::Testnet10,worker_pid:std::process::id(),bridge_epoch:epoch};
    let (h,ready,operator,observation)=start_scoped_controlled_testnet10_bridge_owner_v1(event,profile.config,scope,hardware)
        .map_err(|_|"native mining grant and synchronized attachment not verified")?;
    let live=kgw_persistent_remote_status_v1();
    if ready.rpc_network!="testnet-10"||ready.rpc_endpoint!=info.endpoint||ready.listener_count()!=0
        || !live.as_ref().is_ok_and(|s|matching_verified(s.as_ref(),&info)){
        operator.close();let _=h.join();return Err("controlled bridge readiness no longer matches verified remote".into());
    }
    let control=match ScopedMinerUi::new(operator,observation){
        Ok(control)=>control,Err(e)=>{let _=h.join();return Err(e);}
    };
    o.controlled=Some(control);o.bridge=Some(h);o.bridge_error=None;
    snapshot(&mut o)
}
/// Read exclusively the local controlled owner's observation and raw messages.
#[cfg(feature="rkstratum_cpu_miner")]
pub fn controlled_miner_view_v1()->Result<Option<LocalMinerView>,String>{
    let mut o=owner().lock().map_err(|_|"scoped desktop owner lock poisoned")?;
    let _=snapshot(&mut o)?;
    o.controlled.as_mut().map(ScopedMinerUi::view).transpose()
}
/// Requests are accepted only against the already-owned exact local session.
/// No auto-start, re-enrollment, automatic retry, or remote log retrieval.
#[cfg(feature="rkstratum_cpu_miner")]
pub fn controlled_miner_request_v1(pid:u32,epoch:u64,operation:&str)->Result<RequestReceipt,String>{
    require_scoped_miner_gui_release_v1()?;
    if pid==0||epoch==0{return Err("invalid local controlled owner identity".into());}
    let mut o=owner().lock().map_err(|_|"scoped desktop owner lock poisoned")?;
    ensure_open(&o)?;
    let state=snapshot(&mut o)?;
    if !state.can_control_miner{return Err("controlled native owner not ready".into());}
    let (result,closed)={
        let control=o.controlled.as_mut().ok_or("no controlled native owner")?;
        let result=control.request(pid,epoch,operation);
        (result,control.closed())
    };
    if closed{request_closed_control_stop(&mut o);}
    result
}

pub fn bridge_stop_v1()->Result<ScopedDesktopStatus,String>{
    let mut o=owner().lock().map_err(|_|"scoped desktop owner lock poisoned")?;
    if o.active.is_none(){return Err("no active scoped remote profile".into());}
    stop_bridge(&mut o)?;snapshot(&mut o)
}
fn stop_owned_remote(o:&mut Owner)->Result<KgwPersistentRemoteStatusV1,String>{
    let bridge=stop_bridge(o);
    let remote=kgw_persistent_remote_stop_v1();
    if matches!(kgw_persistent_remote_status_v1(),Ok(None)){o.active=None;}
    bridge?;
    remote
}
/// Scoped Stop must never terminate an unrelated legacy remote session.
pub fn stop_v1()->Result<ScopedDesktopStatus,String>{
    let mut o=owner().lock().map_err(|_|"scoped desktop owner lock poisoned")?;
    if o.active.is_none(){return Err("no active scoped remote profile".into());}
    stop_owned_remote(&mut o)?;
    snapshot(&mut o)
}
/// Legacy IPC uses the same lock; no race between a scoped Start and legacy Stop.
pub fn stop_any_remote_v1()->Result<KgwPersistentRemoteStatusV1,String>{
    let mut o=owner().lock().map_err(|_|"scoped desktop owner lock poisoned")?;
    if o.active.is_some(){stop_owned_remote(&mut o)}else{kgw_persistent_remote_stop_v1()}
}
/// Disconnect only the plain RPC session displayed in this network tab.
pub fn stop_legacy_remote_for_network_v1(network: KgwNetwork) -> Result<KgwPersistentRemoteStatusV1, String> {
    let owner = owner().lock().map_err(|_| "scoped desktop owner lock poisoned")?;
    if owner.active.is_some() || owner.bridge.is_some() {
        return Err("Use the authenticated bridge controls to disconnect its session".into());
    }
    crate::kgw_persistent_remote::kgw_persistent_remote_stop_for_network_v1(Some(network))
}
pub fn start_legacy_remote_v1(network:KgwNetwork,endpoint:&str)->Result<KgwPersistentRemoteStatusV1,String>{
    let o=owner().lock().map_err(|_|"scoped desktop owner lock poisoned")?;
    ensure_open(&o)?;
    if o.active.is_some()||o.bridge.is_some(){return Err("explicit scoped Stop required".into());}
    crate::kgw_persistent_remote::kgw_persistent_remote_start_v1(network,endpoint)
}
/// Claim the GUI close gate without blocking the native window thread.
/// The same owner lock protects Start and enrollment; no new session may
/// begin while a verified shutdown is in progress.
pub fn begin_gui_close_v1()->Result<bool,String>{
    let mut o=owner().try_lock().map_err(|_|"remote owner busy; close remains guarded")?;
    let remote=crate::kgw_persistent_remote::remote_close_requires_worker()?;
    o.closing=true;
    Ok(remote||o.active.is_some()||o.bridge.is_some()||controlled_attached(&o))
}
pub fn cancel_gui_close_v1()->Result<(),String>{
    let mut o=owner().lock().map_err(|_|"scoped desktop owner lock poisoned")?;
    o.closing=false;Ok(())
}
pub fn shutdown_for_gui_close_v1()->Result<(),String>{
    let mut o=owner().lock().map_err(|_|"scoped desktop owner lock poisoned")?;
    if !o.closing{return Err("desktop close gate not acquired".into());}
    if o.active.is_some(){
        stop_owned_remote(&mut o)?;
    }else if o.bridge.is_some(){
        return Err("inconsistent scoped bridge ownership".into());
    }else if kgw_persistent_remote_status_v1()?.is_some(){
        kgw_persistent_remote_stop_v1()?;
    }
    if crate::kgw_persistent_remote::remote_close_requires_worker()?||o.active.is_some()||o.bridge.is_some(){
        return Err("native remote shutdown not verified".into());
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn release_qualification_does_not_admit_an_unverified_owner(){
        let qualified_platform=cfg!(all(windows,feature="rkstratum_cpu_miner"));
        assert_eq!(scoped_controls_qualified(),qualified_platform);
        assert_eq!(require_scoped_miner_gui_release_v1().is_ok(),qualified_platform);
        let s=snapshot(&mut Owner::default()).unwrap();
        assert_eq!(s.controlled_miner_release_qualified,qualified_platform);
        assert!(s.selected_profile.is_none()&&s.remote.is_none());
        assert!(!s.can_start_bridge&&!s.can_start_controlled_miner&&!s.can_control_miner);
        assert!(!s.controlled_miner_attached&&!s.mining_enabled);
        assert!(s.controlled_miner_pid.is_none()&&s.controlled_miner_epoch.is_none());
        assert_eq!(s.bridge_state,"stopped");
    }
    #[test] fn closed_control_reports_stopping_until_owner_termination(){
        // RPC can remain authenticated after an uncertain request disarms the
        // local operator. That interval must never be presented as running,
        // even before the caller has recorded a terminal error.
        assert_eq!(native_bridge_state(true,true,false,true),"stopping");
        assert_eq!(native_bridge_state(true,true,true,true),"stopping");
        assert_eq!(native_bridge_state(false,true,true,false),"faulted");
        assert_eq!(native_bridge_state(false,true,false,false),"stopped");
        // An ordinary read-only bridge has no controlled port to close.
        assert_eq!(native_bridge_state(true,true,false,false),"running");
    }
    #[test] fn controlled_start_requires_all_native_conditions(){
        assert!(controlled_start_allowed(true,true,false,false,false));
        for v in [(false,true,false,false,false),(true,false,false,false,false),
            (true,true,true,false,false),(true,true,false,true,false),(true,true,false,false,true)]{
            assert!(!controlled_start_allowed(v.0,v.1,v.2,v.3,v.4));
        }
    }
    #[test] fn closing_gate_blocks_new_ownership(){
        let mut o=Owner::default();assert!(ensure_open(&o).is_ok());
        o.closing=true;assert!(ensure_open(&o).is_err());
    }
    #[test] fn profile_ids_are_bounded_and_not_paths(){
        for id in ["","../key","x/y","a b","a:b","a.b"]{assert!(!valid_id(id));}
        assert!(!valid_id(&"a".repeat(65)));assert!(valid_id("ASUS_TN10-1"));
    }
    #[test] fn qualified_network_only(){
        assert!(check_profile("qa",KgwNetwork::Testnet10).is_ok());
        assert!(check_profile("qa",KgwNetwork::Mainnet).is_err());
        assert!(check_profile("qa",KgwNetwork::Testnet13).is_err());
    }
    #[test] fn no_profile_means_no_connection_or_bridge(){
        let mut o=Owner::default();
        let s=snapshot(&mut o).unwrap();
        assert!(s.selected_profile.is_none()&&s.remote.is_none()&&!s.can_start_bridge&&!s.mining_enabled&&!s.controlled_miner_attached);
        assert_eq!(s.bridge_state,"stopped");
    }
    #[test] fn bridge_needs_exact_native_verified_profile(){
        let p=PublicScopedProfile{id:"qa".into(),network:"testnet10".into(),endpoint:"https://100.64.1.1:36229".into()};
        let mut s=KgwPersistentRemoteStatusV1{network:p.network.clone(),endpoint:p.endpoint.clone(),state:"attached".into(),
            attached:true,network_verified:true,generation:1,successful_heartbeats:2,reconnections:0,connection_failures:0,last_verified_at_ms:1,
            server_version:Some("2.1.0".into()),last_error:None,local_core_started:false,mining_enabled:false,persistent_connection:true};
        assert!(matching_verified(Some(&s),&p));
        s.network_verified=false;assert!(!matching_verified(Some(&s),&p));
        s.network_verified=true;s.endpoint="grpc://100.64.1.1:36229".into();assert!(!matching_verified(Some(&s),&p));
        s.endpoint=p.endpoint.clone();s.state="reconnecting".into();assert!(!matching_verified(Some(&s),&p));
        s.state="attached".into();s.mining_enabled=true;assert!(!matching_verified(Some(&s),&p));
        assert!(!matching_verified(None,&p));
    }
}