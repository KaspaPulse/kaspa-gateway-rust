//! RC21 actual OS/owner observations, intentionally separate from draft desired state.
//! Never treat absence of a GUI-owned worker as absence of an external kaspad.
use serde::Serialize;

#[cfg(any(windows, test))]
mod reader;

#[derive(Serialize)]
struct Observation {
    name: String,
    state: String,
    pid: Option<u32>,
    detail: Option<String>,
}
#[derive(Serialize)]
struct RuntimeEvidence {
    network: String,
    role: String,
    owned_worker: Option<String>,
    observation_error: Option<String>,
}
#[derive(Serialize)]
pub struct OsEvidence {
    host: String,
    login: Observation,
    services: Vec<Observation>,
    runtime: Vec<RuntimeEvidence>,
    service_dispatch_available: bool,
    activation_available: bool,
    scope: &'static str,
}
#[cfg(windows)]
fn login() -> Observation {
    use crate::windows_login_registration::{Registration, inspect};
    let result = std::env::current_exe().and_then(|p| inspect(&p));
    let (state, detail) = match result {
        Ok(Registration::Disabled) => ("DISABLED", None),
        Ok(Registration::Enabled) => ("ENABLED", None),
        Ok(Registration::Conflict) => (
            "CONFLICT",
            Some("Existing registration belongs to another executable; unchanged".into()),
        ),
        Err(_) => ("UNKNOWN", Some("Sign-in status unavailable".into())),
    };
    Observation {
        name: "Windows sign-in".into(),
        state: state.into(),
        pid: None,
        detail,
    }
}
#[cfg(windows)]
fn services() -> Vec<Observation> {
    crate::windows_service_inventory::RC21_SERVICES
        .iter()
        .map(|name| match crate::windows_service_inventory::inspect(name) {
            Ok(s) => Observation {
                name: (*name).into(),
                state: s.state.label().into(),
                pid: s.pid,
                detail: if s.win32_exit_code == 0 {
                    None
                } else {
                    Some(format!("Windows exit code {}", s.win32_exit_code))
                },
            },
            Err(_) => Observation {
                name: (*name).into(),
                state: "UNKNOWN".into(),
                pid: None,
                detail: Some("Service status unavailable".into()),
            },
        })
        .collect()
}
#[tauri::command]
pub async fn kgw_startup_os_evidence_v1() -> Result<OsEvidence, String> {
    #[cfg(not(windows))]
    return Err("Windows-only startup evidence".into());
    #[cfg(windows)]
    {
        static GATE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
        reader::read_once(&GATE, collect).await
    }
}

#[cfg(windows)]
fn collect() -> Result<OsEvidence, String> {
    let host = std::env::var("COMPUTERNAME").map_err(|_| "Host identity unavailable")?;
    let mut runtime = Vec::new();
    for network in ["mainnet", "testnet10"] {
        for role in ["node", "bridge"] {
            let result = crate::integrated_runtime_commands::kgw_runtime_owner_status_v1(
                Some(network.into()),
                Some(role.into()),
            );
            let (owned_worker, observation_error) = match result
                .as_deref()
                .ok()
                .and_then(|status| reader::running(status, network, role))
            {
                Some(value) => (Some(format!("running={value}")), None),
                None => (None, Some("Worker status unavailable".into())),
            };
            runtime.push(RuntimeEvidence {
                network: network.into(),
                role: role.into(),
                owned_worker,
                observation_error,
            });
        }
    }
    Ok(OsEvidence {
        host,
        login: login(),
        services: services(),
        runtime,
        activation_available: false,
        service_dispatch_available: false,
        scope: "TESTONLY: Windows registry/SCM and this GUI's owned runtime only; external nodes are not inferred stopped",
    })
}
