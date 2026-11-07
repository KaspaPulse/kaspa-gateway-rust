//! Dedicated, owner-gated, normal-Release Mainnet Stratum bridge parent.
//! Only one Tailnet IPv4 bind. No public RPC, GUI, or miner management.
//! This module is not a scheduler: the Windows SCM owner launches/stops it.
use serde_json::Value;
use std::{
    io::Write,
    net::{SocketAddr, TcpListener, TcpStream},
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const ROOT: &str = r"C:\ProgramData\KGW-R26-PrivateBridge";
const MAINNET_RPC: &str = "127.0.0.1:16110";
const TAILNET_STRATUM: &str = "127.0.0.1:5555";
const METRICS_LOOPBACK: &str = "127.0.0.1:22114";
const STOP_REQUEST: &str = "KGW_R26_PRIVATE_BRIDGE_GRACEFUL_STOP_V1\n";

fn owner_grant_active() -> bool {
    let p = Path::new(ROOT).join("config").join("owner-grant.json");
    let Ok(payload) = std::fs::read(&p) else {
        return false;
    };
    if payload.len() > 4096 {
        return false;
    }
    let Ok(grant) = serde_json::from_slice::<Value>(&payload) else {
        return false;
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|x| x.as_secs())
        .unwrap_or(0);
    grant["schema"].as_u64() == Some(1)
        && grant["enabled"].as_bool() == Some(true)
        && grant["purpose"].as_str() == Some("KGW_R26_PRIVATE_BRIDGE_OWNER_APPROVED")
        && grant["network"].as_str() == Some("mainnet")
        && grant["rpc"].as_str() == Some(MAINNET_RPC)
        && grant["stratum"].as_str() == Some(TAILNET_STRATUM)
        && grant["metrics"].as_str() == Some(METRICS_LOOPBACK)
        && grant["tailnet_proxy"].as_str() == Some("100.75.231.72:19766")
        && grant["allowed_tailnet_source"].as_str() == Some("100.120.89.14")
        && grant["approved_one_asic"].as_str() == Some("192.168.8.4")
        && grant["expires_unix_s"].as_u64().is_some_and(|deadline| {
            deadline > now.saturating_add(10) && deadline < now.saturating_add(366 * 86_400)
        })
}

fn report_fail(message: &str, code: i32) -> ! {
    eprintln!("KGW_R26_PRIVATE_BRIDGE_FAIL_CLOSED;{message}");
    std::process::exit(code);
}

fn stop_native_bridge() -> bool {
    match crate::integrated_runtime_commands::kgw_kgw_disable_network_v1(
        "mainnet".to_string(),
        Some("bridge".to_string()),
    ) {
        Ok(receipt)
            if receipt.contains("graceful=true")
                && receipt.contains("forced=false")
                && receipt.contains("running=false") =>
        {
            println!("KGW_R26_PRIVATE_BRIDGE_GRACEFUL_STOP_PASS;{receipt}");
            let _ = std::io::stdout().flush();
            true
        }
        other => {
            eprintln!("KGW_R26_PRIVATE_BRIDGE_STOP_UNPROVEN;{other:?}");
            false
        }
    }
}

pub fn try_run_kgw_r26_private_bridge_parent_from_args() -> bool {
    let args: Vec<String> = std::env::args().collect();
    if !args.iter().any(|v| v == "--kgw-r26-private-bridge-parent") {
        return false;
    }
    if args.len() != 2 || args[1] != "--kgw-r26-private-bridge-parent" {
        report_fail("UNEXPECTED_COMMAND_LINE", 2);
    }
    let appdir = std::env::var_os("KASPA_GATEWAY_DATA_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_default();
    let expected_appdir = Path::new(ROOT).join("bridge-data");
    if appdir != expected_appdir || !expected_appdir.is_dir() {
        report_fail("DEDICATED_DATA_DIR_MISSING_OR_DIFFERENT", 2);
    }
    if !owner_grant_active() {
        report_fail("OWNER_GRANT_DISABLED_OR_EXPIRED", 2);
    }
    let stop_file = Path::new(ROOT).join("control").join("stop-bridge.request");
    if stop_file.exists() {
        report_fail("STALE_STOP_SIGNAL", 2);
    }
    for address in [TAILNET_STRATUM, METRICS_LOOPBACK] {
        match TcpListener::bind(address) {
            Ok(s) => drop(s),
            Err(_) => report_fail("LISTENER_CONFLICT_OR_TAILNET_DOWN", 2),
        }
    }
    let rpc_address: SocketAddr = MAINNET_RPC
        .parse()
        .unwrap_or_else(|_| report_fail("RPC_IP_INVALID", 2));
    if TcpStream::connect_timeout(&rpc_address, Duration::from_secs(2)).is_err() {
        report_fail("MAINNET_RPC_DOWN", 2);
    }
    let settings: kaspa_gateway_rk_bridge::EffectiveBridgeSettings =
        serde_json::from_value(serde_json::json!({
            "version": 1,
            "global": {
                "kaspaRpcEndpoint": MAINNET_RPC,
                "healthCheckListen": null,
                "webDashboardListen": null,
                "logToFile": false
            },
            "instances": [{
                "instanceId": "bridge-1",
                "stratumListen": TAILNET_STRATUM,
                "prometheusListen": METRICS_LOOPBACK,
                "minShareDiff": 8192,
                "logToFile": false
            }]
        }))
        .unwrap_or_else(|_| report_fail("BRIDGE_SETTINGS_SCHEMA", 2));
    if settings.instances.len() != 1
        || settings.instances[0].stratum_listen != TAILNET_STRATUM
        || settings.instances[0].prometheus_listen.as_deref() != Some(METRICS_LOOPBACK)
        || settings.global.kaspa_rpc_endpoint != MAINNET_RPC
    {
        report_fail("BRIDGE_SETTINGS_POLICY", 2);
    }

    let started = crate::integrated_runtime_commands::kgw_kgw_apply_node_settings_v1(
        "mainnet".to_string(),
        "disable".to_string(),
        "official-external-node".to_string(),
        None,
        None,
        Some("bridge".to_string()),
        None,
        None,
        None,
        None,
        None,
        Some(settings),
        None,
        None,
    );
    match started {
        Ok(receipt)
            if receipt.contains("role=bridge")
                && receipt.contains("readiness=READY")
                && receipt.contains("rpc_network=mainnet") =>
        {
            println!("KGW_R26_PRIVATE_BRIDGE_READY;{receipt}");
            let _ = std::io::stdout().flush();
        }
        other => {
            eprintln!("KGW_R26_PRIVATE_BRIDGE_START_NOT_ATTESTED;{other:?}");
            let _ = stop_native_bridge();
            std::process::exit(3);
        }
    }
    loop {
        std::thread::sleep(Duration::from_secs(3));
        if stop_file.exists() {
            let request = std::fs::read_to_string(&stop_file).unwrap_or_default();
            if request != STOP_REQUEST {
                if !stop_native_bridge() {
                    report_fail("UNTRUSTED_STOP_AND_BRIDGE_STOP_FAILED", 4);
                }
                report_fail("UNTRUSTED_STOP_REQUEST", 4);
            }
            if !stop_native_bridge() {
                report_fail("OFFICIAL_GRACEFUL_STOP_UNPROVEN", 4);
            }
            if std::fs::remove_file(&stop_file).is_err() {
                report_fail("STOP_FILE_NOT_REMOVED", 4);
            }
            return true;
        }
        if !owner_grant_active() {
            let _ = stop_native_bridge();
            report_fail("OWNER_GRANT_REVOKED_OR_EXPIRED", 4);
        }
        let status = crate::integrated_runtime_commands::kgw_runtime_owner_status_v1(
            Some("mainnet".to_string()),
            Some("bridge".to_string()),
        );
        match status {
            Ok(receipt)
                if receipt.contains("running=true")
                    && receipt.contains("network=mainnet")
                    && receipt.contains("role=bridge") => {}
            other => {
                eprintln!("KGW_R26_PRIVATE_BRIDGE_RUNTIME_LOST;{other:?}");
                let _ = stop_native_bridge();
                std::process::exit(5);
            }
        }
        if TcpStream::connect_timeout(&rpc_address, Duration::from_secs(2)).is_err() {
            let _ = stop_native_bridge();
            report_fail("MAINNET_RPC_LOST", 5);
        }
    }
}
