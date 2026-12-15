//! Opt-in persistent read-only Remote RPC controller commands.
//! Never starts local mining, accepts RPC failures as positive Tauri IPC envelopes
//! to prevent WebDriver interpreting expected errors as rejected host commands.
use serde::Serialize;
use std::time::Instant;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KgwRemoteProbeEnvelopeV2 {
    pub ok: bool,
    pub result: Option<kaspa_gateway_rk_node::KgwRemoteRpcProbeReceiptV1>,
    pub error: Option<String>,
    pub native_elapsed_ms: u128,
    pub local_core_started: bool,
    pub persistent_connection: bool,
}

#[tauri::command]
pub async fn kgw_remote_probe_envelope_v2(
    network: String,
    endpoint: String,
) -> KgwRemoteProbeEnvelopeV2 {
    let begin = Instant::now();
    let request = kaspa_gateway_rk_node::KgwNetwork::parse(&network)
        .map_err(|e| e.to_string())
        .and_then(|network| {
            let target = kaspa_gateway_rk_bridge::legacy_rpc_target_v1(&endpoint)?;
            Ok((network, target.to_string()))
        });
    let outcome = match request {
        Ok((network, endpoint)) => tokio::task::spawn_blocking(move || {
            kaspa_gateway_rk_node::kgw_probe_remote_rpc_once_v1(network, &endpoint)
        })
        .await
        .map_err(|e| format!("one-shot RPC worker join error: {e}"))
        .and_then(|r| r.map_err(|e| e.to_string())),
        Err(error) => Err(error),
    };
    let elapsed = begin.elapsed().as_millis();
    match outcome {
        Ok(value) => KgwRemoteProbeEnvelopeV2 {
            ok: true,
            result: Some(value),
            error: None,
            native_elapsed_ms: elapsed,
            local_core_started: false,
            persistent_connection: false,
        },
        Err(error) => KgwRemoteProbeEnvelopeV2 {
            ok: false,
            result: None,
            error: Some(error),
            native_elapsed_ms: elapsed,
            local_core_started: false,
            persistent_connection: false,
        },
    }
}

#[tauri::command]
pub async fn kgw_remote_session_start_v1(
    network: String,
    endpoint: String,
) -> Result<kaspa_gateway_rk_node::KgwPersistentRemoteStatusV1, String> {
    let network = kaspa_gateway_rk_node::KgwNetwork::parse(&network).map_err(|e| e.to_string())?;
    let endpoint = kaspa_gateway_rk_bridge::legacy_rpc_target_v1(&endpoint)?.to_string();
    tokio::task::spawn_blocking(move || {
        #[cfg(feature = "official-kaspa-runtime-mainline")]
        { return kaspa_gateway_rk_node::kgw_scoped_desktop::start_legacy_remote_v1(network, &endpoint); }
        #[cfg(not(feature = "official-kaspa-runtime-mainline"))]
        kaspa_gateway_rk_node::kgw_persistent_remote_start_v1(network, &endpoint)
    })
    .await
    .map_err(|e| format!("remote start worker join failed: {e}"))?
}

#[tauri::command]
pub fn kgw_remote_session_status_v1()
-> Result<Option<kaspa_gateway_rk_node::KgwPersistentRemoteStatusV1>, String> {
    kaspa_gateway_rk_node::kgw_persistent_remote_status_v1()
}

#[tauri::command]
pub async fn kgw_remote_session_stop_v1(network: Option<String>)
-> Result<kaspa_gateway_rk_node::KgwPersistentRemoteStatusV1, String> {
    let network = network.as_deref().map(kaspa_gateway_rk_node::KgwNetwork::parse).transpose().map_err(|e| e.to_string())?;
    tokio::task::spawn_blocking(move || {
        #[cfg(feature = "official-kaspa-runtime-mainline")]
        {
            if let Some(network) = network {
                return kaspa_gateway_rk_node::kgw_scoped_desktop::stop_legacy_remote_for_network_v1(network);
            }
            return kaspa_gateway_rk_node::kgw_scoped_desktop::stop_any_remote_v1();
        }
        #[cfg(not(feature = "official-kaspa-runtime-mainline"))]
        kaspa_gateway_rk_node::kgw_persistent_remote::kgw_persistent_remote_stop_for_network_v1(network)
    })
        .await
        .map_err(|e| format!("remote Stop worker join failed: {e}"))?
}



/// Keep remote session ownership inside the same GUI-close barrier as the
/// parallel node/bridge workers. No secrets or enrollment data are involved.
pub(crate) fn begin_remote_gui_close_v1() -> Result<bool,String> {
    #[cfg(feature = "official-kaspa-runtime-mainline")]
    { return kaspa_gateway_rk_node::kgw_scoped_desktop::begin_gui_close_v1(); }
    #[cfg(not(feature = "official-kaspa-runtime-mainline"))]
    { Ok(kaspa_gateway_rk_node::kgw_persistent_remote_status_v1()?.is_some()) }
}
pub(crate) fn cancel_remote_gui_close_v1() {
    #[cfg(feature = "official-kaspa-runtime-mainline")]
    { let _=kaspa_gateway_rk_node::kgw_scoped_desktop::cancel_gui_close_v1(); }
}
pub(crate) fn shutdown_remote_for_gui_close_v1() -> Result<(),String> {
    #[cfg(feature = "official-kaspa-runtime-mainline")]
    { return kaspa_gateway_rk_node::kgw_scoped_desktop::shutdown_for_gui_close_v1(); }
    #[cfg(not(feature = "official-kaspa-runtime-mainline"))]
    {
        if kaspa_gateway_rk_node::kgw_persistent_remote_status_v1()?.is_some(){
            kaspa_gateway_rk_node::kgw_persistent_remote_stop_v1()?;
        }
        Ok(())
    }
}

// Explicit profile-id-only IPC. Native enrollment is the sole trusted source
// of approved configurations; the WebView never receives credential material.
#[tauri::command]
pub fn kgw_scoped_desktop_profiles_v1() -> Result<serde_json::Value, String> {
    #[cfg(feature = "official-kaspa-runtime-mainline")]
    {
        #[cfg(windows)]
        crate::scoped_profile_enrollment::require_bootstrap()?;
        let profiles=kaspa_gateway_rk_node::kgw_scoped_desktop::profiles_v1()?;
        return serde_json::to_value(profiles).map_err(|_| "profile response encoding failed".into());
    }
    #[cfg(not(feature = "official-kaspa-runtime-mainline"))]
    Err("native mainline scoped RPC is not available in this build".into())
}

#[tauri::command]
pub async fn kgw_scoped_desktop_status_v1() -> Result<serde_json::Value, String> {
    #[cfg(feature = "official-kaspa-runtime-mainline")]
    {
        #[cfg(windows)]
        crate::scoped_profile_enrollment::require_bootstrap()?;
        let status=tokio::task::spawn_blocking(kaspa_gateway_rk_node::kgw_scoped_desktop::status_v1)
            .await.map_err(|_| "scoped native status worker failed")??;
        return serde_json::to_value(status).map_err(|_| "scoped status encoding failed".into());
    }
    #[cfg(not(feature = "official-kaspa-runtime-mainline"))]
    Err("native mainline scoped RPC is not available in this build".into())
}

#[tauri::command]
pub async fn kgw_scoped_desktop_start_v1(profile_id: String) -> Result<serde_json::Value, String> {
    #[cfg(feature = "official-kaspa-runtime-mainline")]
    {
        #[cfg(windows)]
        crate::scoped_profile_enrollment::require_bootstrap()?;
        let status=tokio::task::spawn_blocking(move || kaspa_gateway_rk_node::kgw_scoped_desktop::start_v1(&profile_id))
            .await.map_err(|_| "scoped native start worker failed")??;
        return serde_json::to_value(status).map_err(|_| "scoped status encoding failed".into());
    }
    #[cfg(not(feature = "official-kaspa-runtime-mainline"))]
    { let _=profile_id; Err("native mainline scoped RPC is not available in this build".into()) }
}

#[tauri::command]
pub async fn kgw_scoped_desktop_bridge_start_v1() -> Result<serde_json::Value, String> {
    #[cfg(feature = "official-kaspa-runtime-mainline")]
    {
        let status=tokio::task::spawn_blocking(kaspa_gateway_rk_node::kgw_scoped_desktop::bridge_start_v1)
            .await.map_err(|_| "scoped native bridge start worker failed")??;
        return serde_json::to_value(status).map_err(|_| "scoped status encoding failed".into());
    }
    #[cfg(not(feature = "official-kaspa-runtime-mainline"))]
    Err("native mainline scoped RPC is not available in this build".into())
}

#[tauri::command]
pub async fn kgw_scoped_desktop_bridge_stop_v1() -> Result<serde_json::Value, String> {
    #[cfg(feature = "official-kaspa-runtime-mainline")]
    {
        let status=tokio::task::spawn_blocking(kaspa_gateway_rk_node::kgw_scoped_desktop::bridge_stop_v1)
            .await.map_err(|_| "scoped native bridge stop worker failed")??;
        return serde_json::to_value(status).map_err(|_| "scoped status encoding failed".into());
    }
    #[cfg(not(feature = "official-kaspa-runtime-mainline"))]
    Err("native mainline scoped RPC is not available in this build".into())
}


#[tauri::command]
pub async fn kgw_scoped_desktop_stop_v1() -> Result<serde_json::Value, String> {
    #[cfg(feature = "official-kaspa-runtime-mainline")]
    {
        let status=tokio::task::spawn_blocking(kaspa_gateway_rk_node::kgw_scoped_desktop::stop_v1)
            .await.map_err(|_| "scoped native stop worker failed")??;
        return serde_json::to_value(status).map_err(|_| "scoped status encoding failed".into());
    }
    #[cfg(not(feature = "official-kaspa-runtime-mainline"))]
    Err("native mainline scoped RPC is not available in this build".into())
}

// Read-only source-specific local view. The controlled start boundary remains
// native-only until exclusive ownership and live remote admission are qualified.
#[tauri::command]
pub async fn kgw_scoped_desktop_miner_view_v1()->Result<serde_json::Value,String>{
    #[cfg(all(feature="official-kaspa-runtime-mainline",feature="rkstratum_cpu_miner"))]
    {
        let result=tokio::task::spawn_blocking(kaspa_gateway_rk_node::kgw_scoped_desktop::controlled_miner_view_v1)
            .await.map_err(|_|"native miner view worker failed")??;
        serde_json::to_value(result).map_err(|_|"native miner view encoding failed".into())
    }
    #[cfg(not(all(feature="official-kaspa-runtime-mainline",feature="rkstratum_cpu_miner")))]
    {Ok(serde_json::Value::Null)}
}

// Explicit scoped GUI actions. These cannot release the native qualification
// gate or accept credentials, endpoints, hardware claims or automatic start.
#[tauri::command]
pub async fn kgw_scoped_desktop_miner_start_v1(profile_id:String,reward_address:String)->Result<serde_json::Value,String>{
    #[cfg(all(windows,feature="official-kaspa-runtime-mainline",feature="rkstratum_cpu_miner"))]
    {
        kaspa_gateway_rk_node::kgw_scoped_desktop::require_scoped_miner_gui_release_v1()?;
        crate::scoped_profile_enrollment::require_bootstrap()?;
        if profile_id.is_empty()||profile_id.len()>64||!profile_id.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'||b==b'_')
            ||reward_address.len()>160||!reward_address.starts_with("kaspatest:")||reward_address.trim()!=reward_address{
            return Err("explicit approved profile and Testnet10 reward required".into());
        }
        let status=tokio::task::spawn_blocking(move||{
            let _startup=crate::memory_pressure::reserve_startup()?;
            crate::memory_pressure::admit_now(crate::memory_pressure::Workload::Heavy)?;
            let hardware=crate::integrated_runtime_commands::kgw_worker_observed_hardware_v3();
            kaspa_gateway_rk_node::kgw_scoped_desktop::bridge_start_controlled_native_v1(&profile_id,reward_address,&hardware)
        }).await.map_err(|_|"native controlled bridge start worker failed")??;
        return serde_json::to_value(status).map_err(|_|"controlled bridge response encoding failed".into());
    }
    #[cfg(not(all(windows,feature="official-kaspa-runtime-mainline",feature="rkstratum_cpu_miner")))]
    {let _=(profile_id,reward_address);Err("scoped native mining control unavailable".into())}
}
#[tauri::command]
pub async fn kgw_scoped_desktop_miner_request_v1(worker_pid:u32,bridge_epoch:String,operation:String)->Result<serde_json::Value,String>{
    #[cfg(all(windows,feature="official-kaspa-runtime-mainline",feature="rkstratum_cpu_miner"))]
    {
        kaspa_gateway_rk_node::kgw_scoped_desktop::require_scoped_miner_gui_release_v1()?;
        let epoch=bridge_epoch.parse::<u64>().map_err(|_|"invalid native owner epoch")?;
        if worker_pid==0||epoch==0||epoch.to_string()!=bridge_epoch||operation.is_empty()||operation.len()>256
            ||!operation.bytes().all(|b|b==b' '||b.is_ascii_graphic()){
            return Err("invalid bounded scoped miner request".into());
        }
        let receipt=tokio::task::spawn_blocking(move||{
            kaspa_gateway_rk_node::kgw_scoped_desktop::controlled_miner_request_v1(worker_pid,epoch,&operation)
        }).await.map_err(|_|"native miner request worker failed")??;
        return serde_json::to_value(receipt).map_err(|_|"native miner receipt encoding failed".into());
    }
    #[cfg(not(all(windows,feature="official-kaspa-runtime-mainline",feature="rkstratum_cpu_miner")))]
    {let _=(worker_pid,bridge_epoch,operation);Err("scoped native mining control unavailable".into())}
}
