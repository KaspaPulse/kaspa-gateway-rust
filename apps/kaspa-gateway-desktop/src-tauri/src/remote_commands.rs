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
    let network = kaspa_gateway_rk_node::KgwNetwork::parse(&network);
    let outcome = match network {
        Ok(network) => tokio::task::spawn_blocking(move || {
            kaspa_gateway_rk_node::kgw_probe_remote_rpc_once_v1(network, &endpoint)
        })
        .await
        .map_err(|e| format!("one-shot RPC worker join error: {e}"))
        .and_then(|r| r.map_err(|e| e.to_string())),
        Err(e) => Err(e.to_string()),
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
    tokio::task::spawn_blocking(move || {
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
pub async fn kgw_remote_session_stop_v1()
-> Result<kaspa_gateway_rk_node::KgwPersistentRemoteStatusV1, String> {
    tokio::task::spawn_blocking(kaspa_gateway_rk_node::kgw_persistent_remote_stop_v1)
        .await
        .map_err(|e| format!("remote Stop worker join failed: {e}"))?
}
