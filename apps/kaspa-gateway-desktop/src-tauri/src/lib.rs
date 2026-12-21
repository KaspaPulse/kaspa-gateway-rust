/* KGW_RUNTIME_MAIN_WINDOW_ICON_START */
fn kgw_set_runtime_main_window_icon(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    use tauri::Manager;

    let Some(window) = app.get_webview_window("main") else {
        return Ok(());
    };

    let icon = tauri::image::Image::new(include_bytes!("../icons/icon.rgba"), 128, 128);
    window.set_icon(icon)?;

    Ok(())
}
/* KGW_RUNTIME_MAIN_WINDOW_ICON_END */

#[cfg(all(windows, feature = "tn13-native"))]
mod tn13_worker;
mod address_book;
mod address_commands;
mod app_logger;
pub mod commands;
mod db_state;
mod db_status_commands;
mod diagnostics;
mod explorer_services;
mod export_commands;
mod export_ipc_budget;
mod export_open_guard;
mod export_secure_write;
mod export_system;
mod i18n_commands;
mod integrated_runtime_commands;
mod kcv_history_archive;
mod kcv_lookup;
mod kcv_native_commands;
mod kgw_single_asic_canary;
mod r26_private_bridge_service;
pub use r26_private_bridge_service::try_run_kgw_r26_private_bridge_parent_from_args;
mod live_metrics;
mod memory_pressure;
mod local_raw_logs;
#[tauri::command]
async fn kgw_local_node_raw_log_v1(network:String,stream:String)->Result<serde_json::Value,String>{
    if !matches!(network.as_str(),"mainnet"|"testnet10")||!matches!(stream.as_str(),"stdout"|"stderr"){
        return Err("Unsupported local node log selection".into());
    }
    let net=network.clone();
    let out=stream.clone();
    let permit = local_raw_logs::try_read_permit()
        .ok_or_else(|| "Local raw log reader busy".to_string())?;
    let r = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        local_raw_logs::read_configured(&net, &out)
    })
    .await
    .map_err(|_| "Local raw log worker unavailable".to_string())?;
    Ok(match r{
        Ok(Some(s))=>serde_json::json!({"version":1,"network":network,"stream":stream,"configured":true,"available":true,"pid":s.pid,"text":s.text}),
        Ok(None)=>serde_json::json!({"version":1,"network":network,"stream":stream,"configured":false,"available":false,"text":null}),
        Err(e)=>serde_json::json!({"version":1,"network":network,"stream":stream,"configured":true,"available":false,"text":null,"reason":e}),
    })
}

#[cfg(windows)]
mod owner_memory;
#[cfg(windows)]
mod webview_recovery_policy;
#[cfg(windows)]
mod webview_browser_watch;
#[cfg(windows)]
mod webview_recovery;
mod transaction_commands;
mod transaction_routes;
#[cfg(feature = "e2e-local-transaction-api")]
#[path = "op612r13_fixture_policy.rs"]
mod op612r13_fixture_policy;

#[cfg(feature = "e2e-local-transaction-api")]
pub fn assert_op612r13_test_fixture_or_exit() {
    if let Err(error) = op612r13_fixture_policy::vetted_fixture_url_from_environment() {
        eprintln!("OP612R13_STARTUP_FAIL_CLOSED: {error}");
        std::process::exit(2);
    }
}

mod config_commands;
mod data_enforcement_commands;
mod migration;
mod network_full;
mod persistent_logs;
mod price_service;
mod python_migration_real;
mod real_reports;
mod release_qa;
mod remote_commands;
#[cfg(all(windows, feature="official-kaspa-runtime-mainline"))]
mod scoped_profile_enrollment;
#[cfg(all(windows, feature="official-kaspa-runtime-mainline"))]
mod native_enrollment;
#[cfg(all(windows, feature="official-kaspa-runtime-mainline"))]
mod scoped_node_worker_v64;
#[cfg(all(windows, feature="official-kaspa-runtime-mainline"))]
mod scoped_preflight_v64;

/// Trusted local CLI only. Its receipts contain public metadata, never keys.
pub fn try_run_kgw_native_enrollment_from_args() -> bool {
    #[cfg(all(windows, feature="official-kaspa-runtime-mainline"))]
    {
        use std::io::Write;
        let args: Vec<String> = std::env::args().collect();
        let Some(position) = args.iter().position(|arg| arg == native_enrollment::CLI_FLAG) else {
            return false;
        };
        if position != 1 {
            eprintln!("Native enrollment refused: mixed entry mode");
            std::process::exit(2);
        }
        match native_enrollment::run_native_cli(&args[2..]) {
            Ok(receipt) => match serde_json::to_string(&receipt) {
                Ok(public_receipt) => {
                    println!("{public_receipt}");
                    let _ = std::io::stdout().flush();
                    return true;
                }
                Err(_) => {
                    eprintln!("Native enrollment public receipt encoding failed");
                    std::process::exit(2);
                }
            },
            Err(error) => {
                eprintln!("Native enrollment refused: {error}");
                std::process::exit(2);
            }
        }
    }
    #[cfg(not(all(windows, feature="official-kaspa-runtime-mainline")))]
    { false }
}

/// Bounded, read-only template authorization proof using one sealed profile.
pub fn try_run_kgw_scoped_preflight_from_args() -> bool {
    #[cfg(all(windows, feature="official-kaspa-runtime-mainline"))]
    {
        use std::io::Write;
        let args: Vec<String> = std::env::args().collect();
        let Some(position) = args.iter().position(|arg| arg == scoped_preflight_v64::CLI_FLAG) else {
            return false;
        };
        if position != 1 {
            eprintln!("Scoped preflight refused: mixed entry mode");
            std::process::exit(2);
        }
        match scoped_preflight_v64::run_native_cli(&args[2..]) {
            Ok(evidence) => {
                let passed = evidence.passed();
                match serde_json::to_string(&evidence) {
                    Ok(public_evidence) => {
                        println!("{public_evidence}");
                        let _ = std::io::stdout().flush();
                        if !passed { std::process::exit(3); }
                        return true;
                    }
                    Err(_) => {
                        eprintln!("Scoped preflight evidence encoding failed");
                        std::process::exit(2);
                    }
                }
            }
            Err(error) => {
                eprintln!("Scoped preflight refused: {error}");
                std::process::exit(2);
            }
        }
    }
    #[cfg(not(all(windows, feature="official-kaspa-runtime-mainline")))]
    { false }
}

mod runtime_commands;
mod security_audit;
mod security_hardening;
mod settings;
mod settings_commands;
mod startup_settings;
#[cfg(any(test, feature = "e2e-test"))]
mod startup_os_evidence;
#[cfg(windows)]
mod windows_login_registration;
#[cfg(windows)]
mod windows_service_inventory;
#[cfg(windows)]
mod windows_service_binding;
#[cfg(windows)]
mod windows_gui_guard;
#[cfg(windows)]
mod startup_gui_entry;
#[cfg(windows)]
mod startup_login_activation;
#[cfg(windows)]
mod rc21_startup_actual;
#[cfg(windows)]
mod operator_session_startup_v50;
#[cfg(windows)]
mod windows_scm_host;
#[cfg(windows)]
mod rc21_service_contract;
#[cfg(windows)]
mod rc21_boot_policy;
#[cfg(windows)]
mod rc21_boot_gate;
#[cfg(windows)]
mod rc21_service_owner;
#[cfg(windows)]
mod rc21_tcp_owner;
#[cfg(windows)]
mod rc21_service_evidence;
#[cfg(windows)]
mod rc21_process_identity;
#[cfg(windows)]
mod rc21_node_attestation;
#[cfg(windows)]
mod rc21_db_preservation;
#[cfg(windows)]
mod rc21_service_ui_policy;
#[cfg(windows)]
mod rc21_service_controls;
#[cfg(windows)]
mod window_fit_policy;
#[cfg(windows)]
mod window_fit;
#[cfg(windows)]
pub fn rc21_run_service_or_observation() -> bool { rc21_service_owner::try_run_service() || rc21_service_owner::try_run_rpc_observation() || rc21_startup_actual::try_run_observation() }

#[cfg(windows)]
pub fn rc21_prepare_startup_entry() -> Result<(), String> { startup_login_activation::prepare_entry(&std::env::args_os().collect::<Vec<_>>()).map_err(|e|e.to_string()) }
#[cfg(windows)]
pub fn rc21_guarded_gui_run() { 
    match startup_gui_entry::acquire_current_user() {
        Ok(Some(_guard)) => run(),
        Ok(None) => { eprintln!("RC21 GUI already active; duplicate refused"); std::process::exit(0); },
        Err(e) => { eprintln!("RC21 GUI guard unavailable: {e}"); std::process::exit(2); },
    }
}
mod top_addresses_commands;
mod top_addresses_deep;
mod transaction_analysis;
mod ui_wiring;

/* KGW_UI_TRACE_GATE_DEFAULT_OFF_R20
 * Central UI trace gate.
 * Default: no KGW_BUTTON_TRACE output.
 * Enable for dev diagnostics with:
 *   PowerShell: $env:KGW_UI_TRACE="1"
 * Supported truthy values: 1, true, yes, on, debug.
 */
fn kgw_ui_trace_level_v1() -> Option<&'static str> {
    match std::env::var("KGW_UI_TRACE") {
        Ok(value) => match value.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" | "user" => Some("user"),
            "full" => Some("full"),
            "debug" => Some("debug"),
            _ => None,
        },
        Err(_) => None,
    }
}

#[allow(dead_code)]
fn kgw_ui_trace_date_yyyymmdd_v37() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};

    let Ok(duration) = SystemTime::now().duration_since(UNIX_EPOCH) else {
        return "unknown-date".to_string();
    };

    let days = (duration.as_secs() / 86_400) as i64;
    let (year, month, day) = kgw_ui_trace_civil_from_days_v37(days);
    format!("{year:04}{month:02}{day:02}")
}

#[allow(dead_code)]
fn kgw_ui_trace_civil_from_days_v37(days_since_unix_epoch: i64) -> (i32, u32, u32) {
    let z = days_since_unix_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = y + if m <= 2 { 1 } else { 0 };

    (year as i32, m as u32, d as u32)
}

fn kgw_ui_trace_json_escape_v37(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 16);

    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch.is_control() => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }

    out
}

fn kgw_ui_trace_file_sink_enabled_v40() -> bool {
    match std::env::var("KGW_UI_TRACE_FILE") {
        Ok(value) => matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on" | "file"
        ),
        Err(_) => false,
    }
}

fn kgw_ui_trace_log_dir_v37() -> Option<std::path::PathBuf> {
    if let Some(dir) = std::env::var_os("KGW_UI_TRACE_DIR") {
        return Some(std::path::PathBuf::from(dir));
    }

    if !kgw_ui_trace_file_sink_enabled_v40() {
        return None;
    }

    let current_dir = std::env::current_dir().ok()?;
    Some(current_dir.join("dev-traces"))
}

// KGW_TRACE_UNIQUE_SESSION_ZIP_R69F2
use std::io::Write;
// Backend trace file session owner:
// - one unique .log per process/run when KGW_UI_TRACE_FILE=1 and KGW_UI_TRACE_DIR is set
// - console output remains controlled by KGW_UI_TRACE
// - file output remains controlled by KGW_UI_TRACE_FILE/KGW_UI_TRACE_DIR
// - writes session-start once
// - writes session-end on app close finalization
// - zips .log and removes original .log only after zip succeeds
struct KgwTraceSessionR69F2 {
    log_path: std::path::PathBuf,
    zip_path: std::path::PathBuf,
    file: std::sync::Mutex<Option<std::fs::File>>,
    started_unix_ms: u128,
    finalized: std::sync::Mutex<bool>,
}

impl KgwTraceSessionR69F2 {
    fn new(dir: std::path::PathBuf) -> Result<Self, String> {
        std::fs::create_dir_all(&dir)
            .map_err(|error| format!("create trace dir failed: {error}"))?;

        let now_ms = kgw_trace_unix_ms_r69f2();
        let pid = std::process::id();
        let base_name = format!(
            "kgw-ui-trace-{}-pid{}",
            kgw_trace_timestamp_for_file_r69f2(now_ms),
            pid
        );
        let log_path = dir.join(format!("{base_name}.log"));
        let zip_path = dir.join(format!("{base_name}.zip"));

        let mut file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&log_path)
            .map_err(|error| format!("open trace session file failed: {error}"))?;

        writeln!(
            file,
            "{{\"event\":\"session-start\",\"owner\":\"KGW_TRACE_BACKEND_GATE_OWNER\",\"pid\":{},\"unix_ms\":{},\"log_path\":\"{}\"}}",
            pid,
            now_ms,
            kgw_trace_json_escape_r69f2(&format!("{base_name}.log"))
        )
        .map_err(|error| format!("write trace session-start failed: {error}"))?;

        let _ = file.flush();

        Ok(Self {
            log_path,
            zip_path,
            file: std::sync::Mutex::new(Some(file)),
            started_unix_ms: now_ms,
            finalized: std::sync::Mutex::new(false),
        })
    }

    fn write_line(&self, line: &str) {
        if let Ok(mut file_guard) = self.file.lock()
            && let Some(file) = file_guard.as_mut()
        {
            let _ = writeln!(file, "{line}");
            let _ = file.flush();
        }
    }

    fn finalize(&self) {
        let mut finalized = match self.finalized.lock() {
            Ok(value) => value,
            Err(_) => return,
        };

        if *finalized {
            return;
        }

        *finalized = true;

        let ended_ms = kgw_trace_unix_ms_r69f2();
        let elapsed_ms = ended_ms.saturating_sub(self.started_unix_ms);

        if let Ok(mut file_guard) = self.file.lock()
            && let Some(mut file) = file_guard.take()
        {
            let _ = writeln!(
                file,
                "{{\"event\":\"session-end\",\"owner\":\"KGW_TRACE_BACKEND_GATE_OWNER\",\"pid\":{},\"unix_ms\":{},\"elapsed_ms\":{}}}",
                std::process::id(),
                ended_ms,
                elapsed_ms
            );
            let _ = file.flush();
            let _ = file.sync_all();
        }

        match kgw_zip_trace_log_r69f2(&self.log_path, &self.zip_path) {
            Ok(()) => {
                let _ = std::fs::remove_file(&self.log_path);
                eprintln!(
                    "[KGW_TRACE_SESSION][R69F2] zipped={} removed_log={}",
                    self.zip_path.file_name().unwrap_or_default().to_string_lossy(),
                    self.log_path.file_name().unwrap_or_default().to_string_lossy()
                );
            }
            Err(error) => {
                eprintln!(
                    "[KGW_TRACE_SESSION][R69F2] zip_failed log={} zip={} error={}",
                    self.log_path.file_name().unwrap_or_default().to_string_lossy(),
                    self.zip_path.file_name().unwrap_or_default().to_string_lossy(),
                    app_logger::diagnostic_text(&error)
                );
            }
        }
    }
}

static KGW_TRACE_SESSION_R69F2: std::sync::OnceLock<Option<std::sync::Arc<KgwTraceSessionR69F2>>> =
    std::sync::OnceLock::new();

fn kgw_trace_unix_ms_r69f2() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or_default()
}

fn kgw_trace_timestamp_for_file_r69f2(unix_ms: u128) -> String {
    format!("{unix_ms}")
}

fn kgw_trace_json_escape_r69f2(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
}

fn kgw_trace_session_r69f2() -> Option<std::sync::Arc<KgwTraceSessionR69F2>> {
    KGW_TRACE_SESSION_R69F2
        .get_or_init(|| {
            if !kgw_ui_trace_file_sink_enabled_v40() {
                return None;
            }

            let dir = kgw_ui_trace_log_dir_v37()?;

            match KgwTraceSessionR69F2::new(dir) {
                Ok(session) => Some(std::sync::Arc::new(session)),
                Err(error) => {
                    eprintln!("[KGW_TRACE_SESSION][R69F2] init_failed error={}", app_logger::diagnostic_text(&error));
                    None
                }
            }
        })
        .as_ref()
        .cloned()
}

fn kgw_trace_write_file_line_r69f2(line: &str) {
    if let Some(session) = kgw_trace_session_r69f2() {
        session.write_line(line);
    }
}

fn kgw_trace_finalize_session_r69f2() {
    if let Some(Some(session)) = KGW_TRACE_SESSION_R69F2.get() {
        session.finalize();
    }
}

fn kgw_zip_trace_log_r69f2(
    log_path: &std::path::Path,
    zip_path: &std::path::Path,
) -> Result<(), String> {
    let zip_file =
        std::fs::File::create(zip_path).map_err(|error| format!("create zip failed: {error}"))?;
    let mut zip = zip::ZipWriter::new(zip_file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);

    let entry_name = log_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("kgw-ui-trace.log");

    zip.start_file(entry_name, options)
        .map_err(|error| format!("start zip entry failed: {error}"))?;

    let mut log_file =
        std::fs::File::open(log_path).map_err(|error| format!("open log failed: {error}"))?;
    let mut buffer = Vec::new();

    use std::io::Read;
    log_file
        .read_to_end(&mut buffer)
        .map_err(|error| format!("read log failed: {error}"))?;

    zip.write_all(&buffer)
        .map_err(|error| format!("write zip entry failed: {error}"))?;

    zip.finish()
        .map_err(|error| format!("finish zip failed: {error}"))?;

    Ok(())
}

fn kgw_ui_trace_append_file_v37(
    level: &str,
    scope: &str,
    net: &str,
    action: &str,
    phase: &str,
    details: &str,
) {
    let now = format!("{:?}", std::time::SystemTime::now());
    let line = format!(
        "{{\"ts\":\"{}\",\"level\":\"{}\",\"scope\":\"{}\",\"net\":\"{}\",\"action\":\"{}\",\"phase\":\"{}\",\"details\":\"{}\"}}",
        kgw_ui_trace_json_escape_v37(&now),
        kgw_ui_trace_json_escape_v37(level),
        kgw_ui_trace_json_escape_v37(scope),
        kgw_ui_trace_json_escape_v37(net),
        kgw_ui_trace_json_escape_v37(action),
        kgw_ui_trace_json_escape_v37(phase),
        kgw_ui_trace_json_escape_v37(details)
    );

    kgw_trace_write_file_line_r69f2(&line);
}

fn kgw_ui_trace_should_print_v1(level: &str, action: &str, phase: &str, details: &str) -> bool {
    let text = format!("{action} {phase} {details}").to_ascii_lowercase();

    let is_programmatic = text.contains("programmatic")
        || text.contains("input-programmatic")
        || text.contains("change-programmatic")
        || text.contains("programmatic-input")
        || text.contains("programmatic-change");

    let is_bootstrap = text.contains("owner-installed")
        || text.contains("bootstrap")
        || text.contains("probe")
        || text.contains("initial")
        || text.contains("invoke-proxy-installed");

    let is_owner_disabled = phase.contains("disabled")
        || text.contains("v19-disabled")
        || text.contains("\"reason\":\"initial\"");

    match level {
        "debug" => true,
        "full" => !is_bootstrap,
        "user" => !is_programmatic && !is_bootstrap && !is_owner_disabled,
        _ => false,
    }
}

#[tauri::command]
fn kgw_start_trace_frontend_v1(
    stage: String,
    network: String,
    action: String,
    result: String,
    details: Option<String>,
) -> bool {
    let sensitive = [&stage, &network, &action, &result]
        .iter()
        .any(|value| integrated_runtime_commands::kgw_diagnostic_sensitive_v1(value));
    integrated_runtime_commands::kgw_start_trace_emit_v1(
        "frontend",
        &stage,
        &network,
        &action,
        if sensitive { "[redacted]" } else { &result },
        if sensitive { Some("[redacted]") } else { details.as_deref() },
    );

    integrated_runtime_commands::kgw_start_trace_enabled_v1()
}

#[tauri::command]
fn kgw_memory_pressure_v1() -> Result<serde_json::Value, String> {
    use memory_pressure::Workload;
    let s = memory_pressure::sample()?;
    #[cfg(windows)]
    let owned_memory=integrated_runtime_commands::kgw_owned_memory_snapshot_v1();
    #[cfg(not(windows))]
    let owned_memory=serde_json::Value::Null;
    Ok(serde_json::json!({
        "owned_memory":owned_memory,"version":1,"source":"windows_get_performance_info","physical_total_bytes":s.physical_total,
        "physical_available_bytes":s.physical_available,"commit_charge_bytes":s.commit_charge,
        "commit_limit_bytes":s.commit_limit,"commit_headroom_bytes":s.commit_headroom(),
        "commit_used_permille":s.commit_permille(),"sampled_ms":s.sampled_ms,
        "pressure":s.pressure()?.label(),"heavy_start_allowed":s.admit(Workload::Heavy).is_ok(),
        "light_start_allowed":s.admit(Workload::Light).is_ok()
    }))
}

fn kgw_safe_ui_trace_fields(fields: [&str; 5]) -> [String; 5] {
    let mut clean = fields.map(app_logger::diagnostic_text);
    if clean[..4].iter().any(|value| value == "[redacted]") {
        // Some events carry the sensitive field name in the action and only
        // its value in details. Never log those fields independently.
        clean[4] = "[redacted]".into();
    }
    clean
}

#[cfg(test)]
#[test]
fn ui_trace_keeps_nonsecret_progress_and_protects_contextual_details() {
    let trace = kgw_safe_ui_trace_fields(["settings", "ui", "apiKey", "input", "demo-value"]);
    assert_eq!(trace[4], "[redacted]");
    let trace = kgw_safe_ui_trace_fields(["bridge", "testnet10", "run", "ok", "cpu=2\naccepted=1"]);
    assert_eq!(trace[4], "cpu=2 accepted=1");
}

#[tauri::command]
fn kgw_frontend_button_trace_v1(
    scope: String,
    net: String,
    action: String,
    phase: String,
    details: String,
) -> bool {
    let Some(trace_level) = kgw_ui_trace_level_v1() else {
        return false;
    };

    if !kgw_ui_trace_should_print_v1(trace_level, &action, &phase, &details) {
        return false;
    }

    // Use the same sanitized fields for the console and the zipped trace.
    let [scope, net, action, phase, details] =
        kgw_safe_ui_trace_fields([&scope, &net, &action, &phase, &details]);

    println!(
        "[KGW_BUTTON_TRACE] level={} scope={} net={} action={} phase={} details={}",
        trace_level, scope, net, action, phase, details
    );

    kgw_ui_trace_append_file_v37(trace_level, &scope, &net, &action, &phase, &details);

    true
}

fn kgw_clipboard_normalize_network_v1(network: &str) -> Result<String, String> {
    let clean = network.trim().to_ascii_lowercase();
    match clean.as_str() {
        "mainnet" | "testnet10" | "testnet13" | "testnet14" => Ok(clean),
        _ => Err(format!(
            "clipboard_write_failed=true;reason=unsupported-network;network={};message=Copy Log received an unsupported network.",
            kgw_clipboard_safe_field_v1(network, "unknown")
        )),
    }
}

fn kgw_clipboard_normalize_runtime_role_v1(runtime_role: Option<&str>) -> String {
    let clean = runtime_role
        .unwrap_or("unknown")
        .trim()
        .to_ascii_lowercase();

    match clean.as_str() {
        "node" | "bridge" => clean,
        _ => "unknown".to_string(),
    }
}

fn kgw_clipboard_normalize_bridge_instance_id_v1(
    bridge_instance_id: Option<&str>,
) -> Option<String> {
    let clean = bridge_instance_id?
        .chars()
        .filter(|ch| !ch.is_control() && *ch != '\0' && *ch != '\r' && *ch != '\n')
        .collect::<String>()
        .trim()
        .to_string();

    if clean.is_empty() {
        None
    } else {
        Some(clean.chars().take(128).collect())
    }
}

fn kgw_clipboard_safe_field_v1(value: &str, fallback: &str) -> String {
    let clean = value
        .chars()
        .map(|ch| {
            if ch == '\r' || ch == '\n' || ch.is_control() {
                ' '
            } else {
                ch
            }
        })
        .collect::<String>()
        .trim()
        .to_string();

    if clean.is_empty() {
        fallback.to_string()
    } else {
        clean.chars().take(160).collect()
    }
}

fn kgw_clipboard_safe_error_v1(error: &str) -> String {
    let clean = kgw_clipboard_safe_field_v1(error, "clipboard write failed");
    let lowered = clean.to_ascii_lowercase();
    if lowered.contains("secret")
        || lowered.contains("token")
        || lowered.contains("private")
        || lowered.contains("mnemonic")
        || lowered.contains("wallet")
        || lowered.contains("address")
    {
        "clipboard write failed with a sensitive native error".to_string()
    } else {
        clean
    }
}

fn kgw_clipboard_character_count_v1(text: &str) -> u64 {
    text.chars().count() as u64
}

fn kgw_clipboard_line_count_v1(text: &str) -> u64 {
    if text.is_empty() {
        0
    } else {
        text.split('\n').count() as u64
    }
}

fn kgw_clipboard_sha256_v1(text: &str) -> String {
    use sha2::{Digest, Sha256};

    let digest = Sha256::digest(text.as_bytes());
    digest
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>()
}

fn kgw_clipboard_trace_details_v1(
    character_count: u64,
    line_count: u64,
    sha256: &str,
    implementation: &str,
    extra: serde_json::Value,
) -> String {
    serde_json::json!({
        "characterCount": character_count,
        "lineCount": line_count,
        "sha256": sha256,
        "implementation": implementation,
        "extra": extra,
    })
    .to_string()
}

#[allow(clippy::too_many_arguments)] // Mirrors the validated clipboard IPC metadata contract.
fn kgw_copy_text_to_clipboard_inner_v1<F>(
    network: String,
    runtime_role: Option<String>,
    bridge_instance_id: Option<String>,
    text: String,
    metadata_character_count: u64,
    metadata_line_count: u64,
    metadata_sha256: Option<String>,
    writer: F,
) -> Result<String, String>
where
    F: FnOnce(String) -> Result<(), String>,
{
    let network = kgw_clipboard_normalize_network_v1(&network)?;
    let runtime_role = kgw_clipboard_normalize_runtime_role_v1(runtime_role.as_deref());
    let bridge_instance_id =
        kgw_clipboard_normalize_bridge_instance_id_v1(bridge_instance_id.as_deref());
    let character_count = kgw_clipboard_character_count_v1(&text);
    let line_count = kgw_clipboard_line_count_v1(&text);
    let sha256 = kgw_clipboard_sha256_v1(&text);
    let implementation = "tauri-plugin-clipboard-manager";
    let supplied_sha256 = metadata_sha256
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("");

    integrated_runtime_commands::kgw_start_trace_emit_v1(
        "native",
        "native.clipboard_write_entered",
        &network,
        "copy-log",
        "entered",
        Some(&kgw_clipboard_trace_details_v1(
            character_count,
            line_count,
            &sha256,
            implementation,
            serde_json::json!({
                "runtimeRole": runtime_role.clone(),
                "bridgeInstanceId": bridge_instance_id.clone(),
                "metadataCharacterCount": metadata_character_count,
                "metadataLineCount": metadata_line_count,
                "metadataSha256Present": !supplied_sha256.is_empty(),
            }),
        )),
    );

    let fail = |reason: &str, message: String| -> String {
        integrated_runtime_commands::kgw_start_trace_emit_v1(
            "native",
            "native.clipboard_write_failed",
            &network,
            "copy-log",
            "error",
            Some(&kgw_clipboard_trace_details_v1(
                character_count,
                line_count,
                &sha256,
                implementation,
                serde_json::json!({
                    "runtimeRole": runtime_role.clone(),
                    "bridgeInstanceId": bridge_instance_id.clone(),
                    "reason": reason,
                    "safeError": kgw_clipboard_safe_error_v1(&message),
                }),
            )),
        );
        message
    };

    if text.trim().is_empty() {
        return Err(fail(
            "empty-log-buffer",
            format!(
                "clipboard_write_failed=true;network={network};reason=empty-log-buffer;message=Copy Log requires a non-empty raw log buffer."
            ),
        ));
    }

    if character_count != metadata_character_count || line_count != metadata_line_count {
        return Err(fail(
            "metadata-mismatch",
            format!(
                "clipboard_write_failed=true;network={network};reason=metadata-mismatch;actual_characters={character_count};actual_lines={line_count};metadata_characters={metadata_character_count};metadata_lines={metadata_line_count};message=Copy Log metadata did not match the supplied text."
            ),
        ));
    }

    if !supplied_sha256.is_empty() && supplied_sha256 != sha256 {
        return Err(fail(
            "sha256-mismatch",
            format!(
                "clipboard_write_failed=true;network={network};reason=sha256-mismatch;message=Copy Log SHA-256 metadata did not match the supplied text."
            ),
        ));
    }

    match writer(text) {
        Ok(()) => {
            integrated_runtime_commands::kgw_start_trace_emit_v1(
                "native",
                "native.clipboard_write_succeeded",
                &network,
                "copy-log",
                "ok",
                Some(&kgw_clipboard_trace_details_v1(
                    character_count,
                    line_count,
                    &sha256,
                    implementation,
                    serde_json::json!({
                        "runtimeRole": runtime_role.clone(),
                        "bridgeInstanceId": bridge_instance_id.clone(),
                        "confirmed": true,
                    }),
                )),
            );

            Ok(format!(
                "clipboard_write_v1;network={network};characters={character_count};lines={line_count};sha256={sha256};implementation={implementation};copied=true"
            ))
        }
        Err(error) => Err(fail(
            "native-clipboard-error",
            format!(
                "clipboard_write_failed=true;network={network};reason=native-clipboard-error;error={}",
                error
            ),
        )),
    }
}

#[allow(clippy::too_many_arguments)] // Stable Tauri IPC contract consumed by the desktop frontend.
#[tauri::command]
fn kgw_copy_text_to_clipboard_v1(
    app: tauri::AppHandle,
    network: String,
    runtime_role: Option<String>,
    bridge_instance_id: Option<String>,
    text: String,
    character_count: u64,
    line_count: u64,
    sha256: Option<String>,
) -> Result<String, String> {
    kgw_copy_text_to_clipboard_inner_v1(
        network,
        runtime_role,
        bridge_instance_id,
        text,
        character_count,
        line_count,
        sha256,
        |value| {
            use tauri_plugin_clipboard_manager::ClipboardExt;
            app.clipboard()
                .write_text(value)
                .map_err(|error| error.to_string())
        },
    )
}

#[cfg(test)]
mod kgw_clipboard_tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn char_count(text: &str) -> u64 {
        text.chars().count() as u64
    }

    #[test]
    fn clipboard_success_returns_success_after_writer_accepts_text() {
        let copied = Arc::new(Mutex::new(None::<String>));
        let copied_for_writer = Arc::clone(&copied);
        let text = "mainnet raw line 1\r\nmainnet raw line 2".to_string();
        let sha256 = kgw_clipboard_sha256_v1(&text);

        let result = kgw_copy_text_to_clipboard_inner_v1(
            "mainnet".to_string(),
            Some("node".to_string()),
            None,
            text.clone(),
            char_count(&text),
            2,
            Some(sha256.clone()),
            move |value| {
                *copied_for_writer.lock().unwrap() = Some(value);
                Ok(())
            },
        )
        .expect("clipboard success should be returned after writer success");

        assert!(result.contains("clipboard_write_v1"));
        assert!(result.contains("network=mainnet"));
        assert!(result.contains("copied=true"));
        assert!(result.contains(&format!("sha256={sha256}")));
        assert_eq!(copied.lock().unwrap().as_deref(), Some(text.as_str()));
    }

    #[test]
    fn clipboard_failure_propagates_original_native_error() {
        let text = "testnet10 raw line".to_string();
        let error = kgw_copy_text_to_clipboard_inner_v1(
            "testnet10".to_string(),
            Some("node".to_string()),
            None,
            text.clone(),
            char_count(&text),
            1,
            Some(kgw_clipboard_sha256_v1(&text)),
            |_value| Err("native clipboard permission denied".to_string()),
        )
        .expect_err("native clipboard failure must remain an error");

        assert!(error.contains("clipboard_write_failed=true"));
        assert!(error.contains("network=testnet10"));
        assert!(error.contains("native clipboard permission denied"));
    }

    #[test]
    fn empty_clipboard_content_is_rejected_before_writer() {
        let error = kgw_copy_text_to_clipboard_inner_v1(
            "mainnet".to_string(),
            Some("node".to_string()),
            None,
            "   \r\n  ".to_string(),
            7,
            2,
            None,
            |_value| panic!("empty content must not reach the clipboard writer"),
        )
        .expect_err("empty clipboard text must be rejected");

        assert!(error.contains("empty-log-buffer"));
        assert!(error.contains("network=mainnet"));
    }

    #[test]
    fn clipboard_trace_excludes_raw_content_and_records_hash() {
        let _trace_guard = integrated_runtime_commands::kgw_start_trace_test_enable_v1();
        let _ = integrated_runtime_commands::kgw_start_trace_test_take_lines_v1();

        let text = "mainnet secret raw content should not appear".to_string();
        let sha256 = kgw_clipboard_sha256_v1(&text);
        let result = kgw_copy_text_to_clipboard_inner_v1(
            "mainnet".to_string(),
            Some("bridge".to_string()),
            Some("bridge-a".to_string()),
            text.clone(),
            char_count(&text),
            1,
            Some(sha256.clone()),
            |_value| Ok(()),
        )
        .expect("clipboard trace success should succeed");

        assert!(result.contains("copied=true"));

        let trace = integrated_runtime_commands::kgw_start_trace_test_take_lines_v1().join("\n");
        assert!(trace.contains("native.clipboard_write_entered"));
        assert!(trace.contains("native.clipboard_write_succeeded"));
        assert!(trace.contains(&sha256));
        assert!(trace.contains("\\\"runtimeRole\\\":\\\"bridge\\\""));
        assert!(trace.contains("\\\"bridgeInstanceId\\\":\\\"bridge-a\\\""));
        assert!(!trace.contains("secret raw content"));
        assert!(!trace.contains(&text));
    }
}

#[tauri::command]
fn kgw_open_exported_file_v1(path: String) -> Result<(), String> {
    use std::path::PathBuf;

    let local_app_data = std::env::var_os("LOCALAPPDATA")
        .ok_or_else(|| "LOCALAPPDATA is not available".to_string())?;
    let exports_root = PathBuf::from(local_app_data)
        .join("KaspaGateway")
        .join("exports");
    let checked_path =
        export_open_guard::validate_target(std::path::Path::new(&path), &exports_root)?;

    #[cfg(target_os = "windows")]
    export_open_guard::open_checked_windows(&checked_path)?;

    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(&checked_path)
            .spawn()
            .map_err(|e| format!("failed to open exported file: {e}"))?;
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(&checked_path)
            .spawn()
            .map_err(|e| format!("failed to open exported file: {e}"))?;
    }

    Ok(())
}

pub fn run() {
    use tauri::{Emitter, Manager};

    app_logger::init_tracing_bridge();
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init());
    let builder = if kgw_ui_trace_level_v1().is_some() {
        builder.append_invoke_initialization_script(
            "\n;Object.defineProperty(globalThis,'__KGW_UI_TRACE_ENABLED__',{value:true});\n",
        )
    } else {
        builder
    };

    #[cfg(feature = "e2e-test")]
    let builder = builder
        .plugin(tauri_plugin_wdio_webdriver::init())
        .plugin(tauri_plugin_wdio::init());

    #[cfg(feature = "e2e-test")]
    let builder = {
        let guest_script =
            include_str!("../../../../e2e/node_modules/@wdio/tauri-plugin/dist-js/index.js");
        let export_offset = guest_script
            .rfind("\nexport {")
            .unwrap_or(guest_script.len());
        let mut initialization_script = guest_script[..export_offset].to_owned();
        initialization_script.push_str("\nif (!isInitialized) { initPromise = init(); }\n");
        initialization_script.push_str(
            r#"
(() => {
  const installMutableCoreFacade = (attempt) => {
    const tauri = window.__TAURI__;
    const originalCore = tauri?.core;
    if (originalCore && typeof originalCore.invoke === 'function') {
      const originalInvoke = originalCore.invoke.bind(originalCore);
      const facade = Object.create(originalCore);
      Object.defineProperty(facade, 'invoke', {
        value: originalInvoke,
        writable: true,
        configurable: true,
        enumerable: true
      });
      window.__wdio_original_core__ = originalCore;
      tauri.core = facade;
      setupInvokeInterception();
      if (!tauri.core?._wdioInvokeInterceptor) {
        window.__wdio_mutable_core_facade_error__ =
          'WDIO invoke interception did not install on mutable core facade';
        return;
      }
      window.__wdio_mutable_core_facade__ = true;
      return;
    }
    if (attempt >= 100) {
      window.__wdio_mutable_core_facade_error__ =
        'Tauri global core unavailable after bounded initialization wait';
      return;
    }
    window.setTimeout(() => installMutableCoreFacade(attempt + 1), 50);
  };
  installMutableCoreFacade(0);
})();
"#,
        );
        builder.append_invoke_initialization_script(&initialization_script)
    };

    #[cfg(feature = "e2e-test")]
    let context = tauri::generate_context!("tauri.e2e.conf.json");
    #[cfg(not(feature = "e2e-test"))]
    let context = tauri::generate_context!();

    builder
        .manage(commands::DesktopRuntimeState::default())
        .manage(diagnostics::LogState::default())
        .invoke_handler({
            let generated: fn(tauri::ipc::Invoke) -> bool = tauri::generate_handler![
            kgw_memory_pressure_v1,
            kgw_local_node_raw_log_v1,
            kcv_lookup::kgw_kcv_lookup_v1,
            kcv_lookup::kgw_kcv_events_page_v1,
            kcv_lookup::kgw_kcv_fallback_page_v1,
            kcv_history_archive::kgw_kcv_archive_advance_v1,
            kcv_history_archive::kgw_kcv_archive_status_v1,
            kcv_history_archive::kgw_kcv_archive_page_v1,
            kcv_native_commands::kgw_kcv_verify_native_genesis_v1,
            integrated_runtime_commands::kgw_runtime_owner_summary_v1,
            integrated_runtime_commands::kgw_runtime_owner_status_v1,
            integrated_runtime_commands::kgw_probe_remote_rpc_v1,
            remote_commands::kgw_remote_probe_envelope_v2,
            remote_commands::kgw_remote_session_start_v1,
            remote_commands::kgw_remote_session_status_v1,
            remote_commands::kgw_remote_session_stop_v1,
            remote_commands::kgw_scoped_desktop_profiles_v1,
            remote_commands::kgw_scoped_desktop_status_v1,
            remote_commands::kgw_scoped_desktop_start_v1,
            remote_commands::kgw_scoped_desktop_stop_v1,
            remote_commands::kgw_scoped_desktop_bridge_start_v1,
            remote_commands::kgw_scoped_desktop_bridge_stop_v1,
            remote_commands::kgw_scoped_desktop_miner_view_v1,
            remote_commands::kgw_scoped_desktop_miner_start_v1,
            remote_commands::kgw_scoped_desktop_miner_request_v1,
            integrated_runtime_commands::kgw_runtime_owner_plan_v1,
            integrated_runtime_commands::kgw_all_parallel_node_bridge_plans_v1,
            integrated_runtime_commands::kgw_kgw_runtime_logs_v1,
            integrated_runtime_commands::kgw_kgw_runtime_clear_logs_v1,
            integrated_runtime_commands::kgw_kgw_real_owner_summary_v1,
            integrated_runtime_commands::kgw_kgw_real_owner_feature_status_v1,
            integrated_runtime_commands::kgw_kgw_apply_node_settings_v1,
            integrated_runtime_commands::kgw_independent_miner_request_v1,
            integrated_runtime_commands::kgw_independent_miner_status_v1,
            integrated_runtime_commands::kgw_local_miner_raw_log_v1,
            integrated_runtime_commands::kgw_local_miner_raw_pair_v1,
            integrated_runtime_commands::kgw_node_settings_preview_v1,
            integrated_runtime_commands::kgw_runtime_settings_preview_v1,
            integrated_runtime_commands::kgw_settings_context_v1,
            integrated_runtime_commands::kgw_kgw_disable_network_v1,
            integrated_runtime_commands::kgw_shutdown_all_runtime_workers_v1,
            integrated_runtime_commands::kgw_kgw_smoke_start_network_v1,
            integrated_runtime_commands::kgw_kgw_smoke_stop_network_v1,
            integrated_runtime_commands::kgw_kgw_node_bridge_service_plan_v1,
            commands::open_external_url,
            commands::kgw_open_chain_record_v1,
            transaction_commands::explorer_list_transactions_grouped_rust,
            transaction_commands::explorer_transaction_day_summaries_rust,
            db_status_commands::kgw_settings_database_status,
            db_status_commands::kgw_settings_database_compact,
            db_status_commands::kgw_settings_database_clear_caches,
            db_status_commands::kgw_settings_database_backup,
            db_status_commands::kgw_settings_database_restore_latest,
            db_status_commands::kgw_settings_database_delete,
            price_service::kgw_get_kaspa_prices,
            top_addresses_commands::fetch_top_addresses_rust,
            address_commands::delete_saved_address,
            address_commands::save_address,
            address_commands::validate_kaspa_address,
            address_commands::get_all_addresses,
            app_logger::kgw_log_file_path,
            app_logger::kgw_log_read,
            app_logger::kgw_log_clear,
            app_logger::kgw_log_append,
            transaction_routes::explorer_transactions,
            transaction_routes::explorer_cancel_transactions,
            transaction_routes::explorer_delete_transactions_for_address,
            live_metrics::kgw_live_metrics_snapshot,
            live_metrics::kgw_live_metrics_refresh_now,
            explorer_services::explorer_export,
            explorer_services::explorer_balance,
            explorer_services::explorer_saved_addresses,
            data_enforcement_commands::api_probe,
            data_enforcement_commands::data_enforcement_report,
            security_audit::security_audit_report,
            security_audit::security_recovery_manifest,
            security_audit::security_secret_scan,
            export_commands::export_report,
            export_commands::export_preview,
            export_commands::export_default_path,
            i18n_commands::i18n_import_translations,
            i18n_commands::i18n_report,
            i18n_commands::i18n_get_active_language,
            i18n_commands::i18n_save_language,
            i18n_commands::i18n_load_catalog,
            i18n_commands::i18n_languages,
            settings_commands::settings_api_endpoint_editor,
            settings_commands::settings_profile_add,
            settings_commands::settings_profile_rename,
            settings_commands::settings_profile_delete,
            settings_commands::settings_profile_select,
            settings_commands::settings_reset_selected_endpoint,
            settings_commands::settings_secure_get_masked,
            settings_commands::settings_secure_store,
            settings_commands::settings_validate_custom_path,
            settings_commands::settings_import_config,
            settings_commands::settings_reset,
            settings_commands::settings_save,
            settings_commands::settings_load,
            settings_commands::settings_defaults,
            startup_settings::kgw_startup_preview_load_v1,
            startup_settings::kgw_startup_preview_save_v1,
            #[cfg(feature = "e2e-test")]
            startup_os_evidence::kgw_startup_os_evidence_v1,
            #[cfg(windows)]
            startup_login_activation::kgw_login_activation_status_v1,
            #[cfg(windows)]
            startup_login_activation::kgw_login_activation_set_v1,
            #[cfg(windows)]
            rc21_startup_actual::kgw_startup_actual_status_v1,
            #[cfg(windows)]
            rc21_startup_actual::kgw_startup_actual_set_v1,
            #[cfg(windows)]
            rc21_service_controls::kgw_qa_services_status_v1,
            #[cfg(windows)]
            rc21_service_controls::kgw_qa_service_action_v1,
            persistent_logs::persistent_log_stats,
            persistent_logs::persistent_log_clear,
            persistent_logs::persistent_log_tail,
            persistent_logs::persistent_log_list,
            persistent_logs::persistent_log_append,
            top_addresses_commands::top_addresses_load_currency_rates,
            top_addresses_commands::top_addresses_save_currency_rates,
            top_addresses_commands::top_addresses_load_known_names,
            top_addresses_commands::top_addresses_save_known_names,
            top_addresses_commands::top_addresses_search,
            top_addresses_commands::top_addresses_fetch_api,
            address_book::address_book_import_json,
            address_book::address_book_import_csv,
            address_book::address_book_export_json,
            address_book::address_book_export_csv,
            address_book::address_book_stats,
            release_qa::final_release_qa_report,
            security_hardening::security_hardening_report,
            security_hardening::create_recovery_snapshot,
            security_hardening::security_validate_path,
            security_hardening::security_validate_process_args,
            security_hardening::security_redact_text,
            ui_wiring::feature_wiring_report,
            python_migration_real::real_python_migration_run,
            python_migration_real::real_python_migration_preview,
            real_reports::export_real_report,
            real_reports::real_report_preview,
            real_reports::default_real_report_path,
            network_full::full_network_analytics_report,
            transaction_analysis::address_direction_breakdown,
            transaction_analysis::local_rich_list,
            transaction_analysis::analyze_all_transactions,
            transaction_analysis::analyze_address_flow,
            runtime_commands::tail_process_log,
            runtime_commands::real_bridge_runtime_report,
            runtime_commands::real_node_runtime_report,
            runtime_commands::real_node_default_runtime_settings,
            runtime_commands::real_bridge_default_runtime_settings,
            runtime_commands::real_node_runtime_command_preview,
            runtime_commands::real_bridge_runtime_command_preview,
            runtime_commands::real_node_runtime_apply_settings,
            runtime_commands::real_bridge_runtime_apply_settings,
            config_commands::config_import_python_config,
            config_commands::config_save,
            config_commands::config_load,
            config_commands::config_default,
            commands::desktop_ping,
            commands::app_info,
            commands::runtime_check,
            commands::api_network_url,
            commands::settings_fetch_address_names,
            commands::node_capabilities,
            commands::dashboard_report,
            commands::ui_sections,
            commands::list_addresses,
            commands::add_address,
            commands::delete_address,
            commands::rename_address,
            commands::explorer_fetch_balance,
            commands::network_analytics_report,
            commands::load_node_settings,
            commands::save_node_settings,
            commands::node_command_preview,
            commands::node_start,
            commands::node_stop,
            commands::node_status,
            commands::load_bridge_settings,
            commands::save_bridge_settings,
            commands::bridge_command_preview,
            commands::bridge_start,
            commands::bridge_stop,
            commands::bridge_status,
            diagnostics::append_log,
            diagnostics::list_logs,
            diagnostics::clear_logs,
            diagnostics::kgw_app_version_v1,
            diagnostics::diagnostics_report,
            settings::load_full_settings,
            settings::save_full_settings,
            settings::reset_full_settings,
            export_system::default_export_path,
            export_system::export_data,
            migration::preview_python_migration,
            migration::migrate_python_data,
            kgw_start_trace_frontend_v1,
            kgw_frontend_button_trace_v1,
            kgw_copy_text_to_clipboard_v1,
            kgw_open_exported_file_v1,
        ];
            move |invoke: tauri::ipc::Invoke| {
                // The WebView IPC JSON is already parsed by Tauri. Bound the
                // export payload BEFORE typed deserialization/report building.
                // This is not a network/body transport pre-parse cap.
                if matches!(
                    invoke.message.command(),
                    "export_report" | "export_preview"
                ) {
                    if let Err(reason) =
                        export_ipc_budget::check_export_invoke_body(invoke.message.payload())
                    {
                        invoke.resolver.reject(reason);
                        return true;
                    }
                }
                generated(invoke)
            }
        })
        .setup(|app| {
            #[cfg(all(windows, feature="official-kaspa-runtime-mainline"))]
            if let Err(error)=scoped_profile_enrollment::bootstrap(){
                app_logger::log_error("scoped_profile_enrollment",&error);
            }
            crate::settings_commands::register_secure_settings_verifier()?;
            std::thread::Builder::new()
                .name("kgw-settings-migration".into())
                .spawn(|| {
                    if crate::settings_commands::migrate_legacy_secure_settings().is_err() {
                        app_logger::log_error("secure_settings", "Secure settings migration incomplete. Check the original Windows account.");
                    }
                })?;
            kgw_set_runtime_main_window_icon(app)?;
            #[cfg(windows)]
            window_fit::startup(app)?;
            #[cfg(windows)]
            if let Err(error)=webview_recovery::start(app.handle()) {
                app_logger::log_error("webview_recovery",&format!("WebView recovery observer unavailable: {error}"));
            }
            #[cfg(not(windows))]
            if let Some(w)=app.get_webview_window("main"){w.show()?;}

            let app_handle = app.handle().clone();
            std::thread::Builder::new()
                .name("kgw-runtime-refresh-pulse".to_string())
                .spawn(move || {
                    let mut sequence = 0_u64;
                    loop {
                        std::thread::sleep(std::time::Duration::from_millis(700));
                        sequence = sequence.saturating_add(1);
                        if app_handle
                            .emit("kgw://runtime/live-refresh", sequence)
                            .is_err()
                        {
                            break;
                        }
                    }
                })?;

            #[cfg(windows)]
            operator_session_startup_v50::schedule_registered_login();
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                #[cfg(windows)]
                if window.label()=="main" && operator_session_startup_v50::cancel_on_close(){api.prevent_close();return;}
                #[cfg(windows)]
                if window.label()=="main" && !webview_recovery::begin_close(){api.prevent_close();return;}
                // A GUI-only session has no app-owned workers to stop.
                // Exit on Tauri's event-loop thread without starting the
                // background worker-shutdown path.
                let remote_owned=match crate::remote_commands::begin_remote_gui_close_v1(){
                    Ok(owned)=>owned,
                    Err(error)=>{
                        api.prevent_close();
                        eprintln!("[KGW_REMOTE_CLOSE_REFUSED] {error}");
                        #[cfg(windows)]
                        webview_recovery::cancel_close();
                        return;
                    }
                };
                if !remote_owned && matches!(
                    crate::integrated_runtime_commands::kgw_has_owned_parallel_runtime_workers_v1(),
                    Ok(false)
                ) {
                    // Never leave the GUI process alive without a main window.
                    // No application-owned workers exist: request Tauri's exit
                    // from the event-loop thread itself, instead of just
                    // closing the HWND and relying on its implicit shutdown.
                    api.prevent_close();
                    kgw_trace_finalize_session_r69f2();
                    window.app_handle().exit(0);
                    return;
                }
                static KGW_CLOSE_SHUTDOWN_STARTED: std::sync::atomic::AtomicBool =
                    std::sync::atomic::AtomicBool::new(false);
                api.prevent_close();
                if KGW_CLOSE_SHUTDOWN_STARTED.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    return;
                }

                let closing_window = window.clone();
                if let Err(error) = closing_window.hide() { eprintln!("Could not hide closing window: {error}"); }
                let app = window.app_handle().clone();
                std::thread::spawn(move || {
                    match crate::remote_commands::shutdown_remote_for_gui_close_v1()
                        .and_then(|_|crate::integrated_runtime_commands::kgw_shutdown_all_runtime_workers_v1())
                    {
                        Ok(_) => {
                            kgw_trace_finalize_session_r69f2();
                            app.exit(0);
                        }
                        Err(error) => {
                            eprintln!(
                                "[KGW_GRACEFUL_SHUTDOWN_ALL_FAILED] application exit prevented: {error}"
                            );
                            let _ = closing_window.show();
                            let _ = closing_window.set_focus();
                            crate::remote_commands::cancel_remote_gui_close_v1();
                            KGW_CLOSE_SHUTDOWN_STARTED
                                .store(false, std::sync::atomic::Ordering::SeqCst);
                            #[cfg(windows)]
                            webview_recovery::cancel_close();
                        }
                    }
                });
            }
        })
        .build(context)
        .expect("error while building Kaspa Gateway desktop app")
        .run(|_app,event| {
            #[cfg(windows)]
            if let tauri::RunEvent::ExitRequested{code:None,api,..}=event {
                if webview_recovery::prevent_implicit_exit(){api.prevent_exit();}
            }
        });
}

fn kgw_init_bridge_self_worker_raw_tracing_r23() {
    static INIT: std::sync::Once = std::sync::Once::new();

    INIT.call_once(|| {
        let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
            tracing_subscriber::EnvFilter::new(
                "info,kaspa_stratum_bridge=debug,kaspa_gateway_rk_bridge=debug",
            )
        });

        let _ = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_ansi(false)
            .with_target(true)
            .with_level(true)
            .with_writer(std::io::stderr)
            .try_init();
    });
}

const KGW_STARTUP_CONTROL_VERSION_V1: u8 = 1;
const KGW_STOP_CONTROL_VERSION_V1: u8 = 1;

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct KgwStartupControlMessageV1<'a> {
    version: u8,
    outcome: &'a str,
    runtime_role: &'a str,
    network: &'a str,
    evidence: Option<&'a str>,
    error: Option<&'a str>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct KgwStopRequestMessageV1 {
    version: u8,
    command: String,
    runtime_role: String,
    network: String,
    worker_pid: u32,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct KgwStopOutcomeMessageV1<'a> {
    version: u8,
    outcome: &'a str,
    runtime_role: &'a str,
    network: &'a str,
    worker_pid: u32,
    all_owned_components_terminal: bool,
    evidence: Option<&'a str>,
    error: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KgwOwnedRuntimeTerminalityV1 {
    ProvenTerminal,
    NotProven,
}

#[derive(Debug)]
struct KgwOfficialShutdownFailureV1 {
    error: String,
    terminality: KgwOwnedRuntimeTerminalityV1,
}

impl KgwOfficialShutdownFailureV1 {
    fn terminal(error: impl Into<String>) -> Self {
        Self {
            error: error.into(),
            terminality: KgwOwnedRuntimeTerminalityV1::ProvenTerminal,
        }
    }

    fn not_proven(error: impl Into<String>) -> Self {
        Self {
            error: error.into(),
            terminality: KgwOwnedRuntimeTerminalityV1::NotProven,
        }
    }
}

// Observation shutdown is separate evidence, not official node/bridge stdout.
// Always preserve the owner shutdown result and its terminality.
fn kgw_merge_observer_shutdown_v1(
    observer: Result<(), String>,
    owner: Result<String, KgwOfficialShutdownFailureV1>,
) -> Result<String, KgwOfficialShutdownFailureV1> {
    match (observer, owner) {
        (Ok(()), result) => result,
        (Err(error), Ok(_)) => Err(KgwOfficialShutdownFailureV1::terminal(
            format!("component=runtime-observer;{error}"),
        )),
        (Err(error), Err(mut failure)) => {
            failure.error = format!("component=runtime-observer;{error} | {}", failure.error);
            Err(failure)
        }
    }
}

#[derive(Debug)]
enum KgwPostReadyStopOutcomeV1 {
    Stopped,
    Failed(KgwOfficialShutdownFailureV1),
    ParentLostFailed(KgwOfficialShutdownFailureV1),
    RuntimeFailed(KgwOfficialShutdownFailureV1),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KgwPostReadyStopActionV1 {
    Return,
    ExitFailure,
    HoldForParentForce,
}

fn kgw_post_ready_stop_action_v1(outcome: &KgwPostReadyStopOutcomeV1) -> KgwPostReadyStopActionV1 {
    match outcome {
        KgwPostReadyStopOutcomeV1::Stopped => KgwPostReadyStopActionV1::Return,
        KgwPostReadyStopOutcomeV1::Failed(failure)
            if failure.terminality == KgwOwnedRuntimeTerminalityV1::ProvenTerminal =>
        {
            KgwPostReadyStopActionV1::ExitFailure
        }
        KgwPostReadyStopOutcomeV1::Failed(_) => KgwPostReadyStopActionV1::HoldForParentForce,
        KgwPostReadyStopOutcomeV1::ParentLostFailed(failure) => {
            let _ = failure;
            KgwPostReadyStopActionV1::ExitFailure
        }
        KgwPostReadyStopOutcomeV1::RuntimeFailed(failure) => {
            // A spontaneous inner-owner failure is different from an ordinary
            // Stop failure: exiting the outer self-worker is itself the bounded
            // terminal fallback for every thread/component in this process.
            // Holding here would preserve the false-Running condition this
            // supervision path exists to eliminate.
            let _ = failure;
            KgwPostReadyStopActionV1::ExitFailure
        }
    }
}

struct KgwOwnedShutdownComponentV1 {
    name: String,
    shutdown: Box<dyn FnOnce() -> Result<String, KgwOfficialShutdownFailureV1> + Send + 'static>,
}

fn kgw_shutdown_all_owned_components_v1(
    components: Vec<KgwOwnedShutdownComponentV1>,
) -> Result<Vec<String>, KgwOfficialShutdownFailureV1> {
    let mut evidence = Vec::with_capacity(components.len());
    let mut failures = Vec::new();
    let mut terminality = KgwOwnedRuntimeTerminalityV1::ProvenTerminal;

    for component in components {
        match (component.shutdown)() {
            Ok(component_evidence) => evidence.push(component_evidence),
            Err(failure) => {
                if failure.terminality == KgwOwnedRuntimeTerminalityV1::NotProven {
                    terminality = KgwOwnedRuntimeTerminalityV1::NotProven;
                }
                failures.push(format!("component={};{}", component.name, failure.error));
            }
        }
    }

    if failures.is_empty() {
        Ok(evidence)
    } else {
        Err(KgwOfficialShutdownFailureV1 {
            error: failures.join(" | "),
            terminality,
        })
    }
}

fn kgw_startup_control_path_from_args_v1(args: &[String]) -> Option<std::path::PathBuf> {
    let path = kgw_self_worker_arg_value(args, "--startup-control-path")?;
    let path = std::path::PathBuf::from(path);
    let expected_parent = std::env::temp_dir()
        .join("KaspaGateway")
        .join("startup-control");
    if !path.is_absolute()
        || path.parent() != Some(expected_parent.as_path())
        || path.extension().and_then(std::ffi::OsStr::to_str) != Some("json")
    {
        return None;
    }
    Some(path)
}

fn kgw_stop_control_path_from_args_v1(
    args: &[String],
    argument: &str,
    suffix: &str,
) -> Option<std::path::PathBuf> {
    let path = std::path::PathBuf::from(kgw_self_worker_arg_value(args, argument)?);
    let expected_parent = std::env::temp_dir()
        .join("KaspaGateway")
        .join("stop-control");
    let file_name = path.file_name().and_then(std::ffi::OsStr::to_str)?;
    if !path.is_absolute()
        || path.parent() != Some(expected_parent.as_path())
        || path.extension().and_then(std::ffi::OsStr::to_str) != Some("json")
        || !file_name.ends_with(suffix)
    {
        return None;
    }
    Some(path)
}

fn kgw_read_stop_request_v1(
    path: &std::path::Path,
    role: &str,
    network: &str,
) -> Result<KgwStopRequestMessageV1, String> {
    let payload = std::fs::read(path)
        .map_err(|error| format!("read stop request failed {}: {error}", path.display()))?;
    let request: KgwStopRequestMessageV1 = serde_json::from_slice(&payload)
        .map_err(|error| format!("parse stop request failed {}: {error}", path.display()))?;

    if request.version != KGW_STOP_CONTROL_VERSION_V1
        || request.command != "STOP"
        || request.runtime_role != role
        || request.network != network
        || request.worker_pid != std::process::id()
    {
        return Err(format!(
            "stop request identity mismatch;expected_version={};actual_version={};expected_role={role};actual_role={};expected_network={network};actual_network={};expected_pid={};actual_pid={};command={}",
            KGW_STOP_CONTROL_VERSION_V1,
            request.version,
            request.runtime_role,
            request.network,
            std::process::id(),
            request.worker_pid,
            request.command
        ));
    }

    Ok(request)
}

fn kgw_write_stop_outcome_v1(
    path: &std::path::Path,
    role: &str,
    network: &str,
    outcome: &str,
    all_owned_components_terminal: bool,
    evidence: Option<&str>,
    error: Option<&str>,
) -> Result<(), String> {
    if outcome != "STOPPED" && outcome != "FAILED" {
        return Err(format!("invalid stop outcome: {outcome}"));
    }
    let message = KgwStopOutcomeMessageV1 {
        version: KGW_STOP_CONTROL_VERSION_V1,
        outcome,
        runtime_role: role,
        network,
        worker_pid: std::process::id(),
        all_owned_components_terminal,
        evidence,
        error,
    };
    let payload = serde_json::to_vec(&message)
        .map_err(|serialize_error| format!("serialize stop outcome failed: {serialize_error}"))?;
    static STOP_OUTCOME_SEQUENCE: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(1);
    let temporary = path.with_extension(format!(
        "{}-{}-{}.writing",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or_default(),
        STOP_OUTCOME_SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
    ));
    {
        use std::io::Write;
        let mut options = std::fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(&temporary)
            .map_err(|error| format!("create stop outcome failed: {error}"))?;
        file.write_all(&payload)
            .map_err(|error| format!("write stop outcome failed: {error}"))?;
        file.sync_all()
            .map_err(|error| format!("sync stop outcome failed: {error}"))?;
    }
    std::fs::rename(&temporary, path).map_err(|error| {
        let _ = std::fs::remove_file(&temporary);
        format!("publish stop outcome failed: {error}")
    })
}

fn kgw_parent_identity_from_args_v1(
    args: &[String],
) -> Result<crate::integrated_runtime_commands::KgwProcessIdentityV1, String> {
    let parent_pid = kgw_self_worker_arg_value(args, "--desktop-parent-pid")
        .ok_or_else(|| "desktop parent PID is missing".to_string())?
        .parse::<u32>()
        .map_err(|error| format!("desktop parent PID is invalid: {error}"))?;
    let parent_start_time = kgw_self_worker_arg_value(args, "--desktop-parent-start-time")
        .ok_or_else(|| "desktop parent start time is missing".to_string())?
        .parse::<u64>()
        .map_err(|error| format!("desktop parent start time is invalid: {error}"))?;
    let parent_executable = kgw_self_worker_arg_value(args, "--desktop-parent-executable")
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| "desktop parent executable is missing".to_string())?;
    let parent_executable = std::path::PathBuf::from(&parent_executable)
        .canonicalize()
        .map_err(|error| format!("desktop parent executable is invalid: {error}"))?
        .to_string_lossy()
        .to_string();
    Ok(crate::integrated_runtime_commands::KgwProcessIdentityV1 {
        pid: parent_pid,
        start_time: parent_start_time,
        executable: parent_executable,
    })
}

fn kgw_wait_for_stop_or_parent_loss_v1(
    request_path: &std::path::Path,
    role: &str,
    network: &str,
    parent_identity: &crate::integrated_runtime_commands::KgwProcessIdentityV1,
) -> Result<crate::integrated_runtime_commands::KgwParentLifetimeEventV1, String> {
    loop {
        if request_path.is_file() {
            let request = kgw_read_stop_request_v1(request_path, role, network);
            let _ = std::fs::remove_file(request_path);
            if request.is_ok() {
                return Ok(
                    crate::integrated_runtime_commands::KgwParentLifetimeEventV1::StopRequested,
                );
            }
            // An invalid or stale control file must not end parent monitoring.
            // The exact parent will either publish a valid request or retain its
            // exact-Child forced fallback; if it dies, parent-loss shutdown still
            // has to run rather than leaving this worker parked indefinitely.
        }
        match crate::integrated_runtime_commands::kgw_process_identity_for_worker_v1(
            parent_identity.pid,
        ) {
            Ok(actual)
                if actual.start_time == parent_identity.start_time
                    && actual.executable == parent_identity.executable => {}
            _ => {
                return Ok(
                    crate::integrated_runtime_commands::KgwParentLifetimeEventV1::ParentLost,
                );
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}

enum KgwPostReadyLifetimeEventV1 {
    StopRequested,
    ParentLost,
    RuntimeFailed(String),
}

fn kgw_wait_for_post_ready_event_v1<F>(
    request_path: &std::path::Path,
    role: &str,
    network: &str,
    parent_identity: &crate::integrated_runtime_commands::KgwProcessIdentityV1,
    mut runtime_failure: F,
) -> Result<KgwPostReadyLifetimeEventV1, String>
where
    F: FnMut() -> Result<Option<String>, String>,
{
    loop {
        if request_path.is_file() {
            let request = kgw_read_stop_request_v1(request_path, role, network);
            if request.is_ok() {
                return Ok(KgwPostReadyLifetimeEventV1::StopRequested);
            }
            let _ = std::fs::remove_file(request_path);
        }
        match crate::integrated_runtime_commands::kgw_process_identity_for_worker_v1(
            parent_identity.pid,
        ) {
            Ok(actual)
                if actual.start_time == parent_identity.start_time
                    && actual.executable == parent_identity.executable => {}
            _ => return Ok(KgwPostReadyLifetimeEventV1::ParentLost),
        }
        match runtime_failure() {
            Ok(Some(error)) => return Ok(KgwPostReadyLifetimeEventV1::RuntimeFailed(error)),
            Ok(None) => {}
            Err(error) => {
                return Ok(KgwPostReadyLifetimeEventV1::RuntimeFailed(format!(
                    "runtime supervision failed after READY;error={error}"
                )));
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}

fn kgw_parent_identity_is_alive_v1(
    parent_identity: &crate::integrated_runtime_commands::KgwProcessIdentityV1,
) -> bool {
    crate::integrated_runtime_commands::kgw_process_identity_for_worker_v1(parent_identity.pid)
        .is_ok_and(|actual| {
            actual.start_time == parent_identity.start_time
                && actual.executable == parent_identity.executable
        })
}

fn kgw_wait_for_shutdown_result_v1<T>(
    shutdown_rx: &std::sync::mpsc::Receiver<T>,
    parent_identity: &crate::integrated_runtime_commands::KgwProcessIdentityV1,
    mut parent_lost: bool,
    budget: Option<std::time::Duration>,
) -> (Result<T, std::sync::mpsc::RecvTimeoutError>, bool) {
    let deadline = budget.map(|budget| std::time::Instant::now() + budget);
    loop {
        let poll = if let Some(deadline) = deadline {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                return (Err(std::sync::mpsc::RecvTimeoutError::Timeout), parent_lost);
            }
            remaining.min(std::time::Duration::from_millis(25))
        } else {
            std::time::Duration::from_millis(25)
        };
        match shutdown_rx.recv_timeout(poll) {
            Ok(result) => return (Ok(result), parent_lost),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                return (
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected),
                    parent_lost,
                );
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if !parent_lost && !kgw_parent_identity_is_alive_v1(parent_identity) {
                    parent_lost = true;
                }
            }
        }
    }
}

fn kgw_publish_stop_failure_v1(
    stop_outcome_path: &std::path::Path,
    role: &str,
    network: &str,
    mut failure: KgwOfficialShutdownFailureV1,
) -> KgwPostReadyStopOutcomeV1 {
    let all_owned_components_terminal =
        failure.terminality == KgwOwnedRuntimeTerminalityV1::ProvenTerminal;
    if let Err(publish_error) = kgw_write_stop_outcome_v1(
        stop_outcome_path,
        role,
        network,
        "FAILED",
        all_owned_components_terminal,
        None,
        Some(&failure.error),
    ) {
        failure.error = format!(
            "{};stop_outcome_publish_error={publish_error}",
            failure.error
        );
        // Without a published typed outcome the parent cannot validate the
        // child's terminality proof. Keep the child alive so the parent owns
        // the deterministic exact-Child fallback even if shutdown itself had
        // already reached a terminal error.
        failure.terminality = KgwOwnedRuntimeTerminalityV1::NotProven;
    }
    KgwPostReadyStopOutcomeV1::Failed(failure)
}

fn kgw_execute_stop_request_with_budget_v1<F>(
    stop_request_path: &std::path::Path,
    stop_outcome_path: &std::path::Path,
    role: &str,
    network: &str,
    parent_identity: &crate::integrated_runtime_commands::KgwProcessIdentityV1,
    budget: Option<std::time::Duration>,
    shutdown: F,
) -> KgwPostReadyStopOutcomeV1
where
    F: FnOnce() -> Result<String, KgwOfficialShutdownFailureV1> + Send + 'static,
{
    let lifetime_event = match kgw_wait_for_stop_or_parent_loss_v1(
        stop_request_path,
        role,
        network,
        parent_identity,
    ) {
        Ok(event) => event,
        Err(error) => {
            return kgw_publish_stop_failure_v1(
                stop_outcome_path,
                role,
                network,
                KgwOfficialShutdownFailureV1::not_proven(error),
            );
        }
    };
    let parent_lost =
        lifetime_event == crate::integrated_runtime_commands::KgwParentLifetimeEventV1::ParentLost;
    let (shutdown_tx, shutdown_rx) = std::sync::mpsc::sync_channel(1);
    let shutdown_thread = match std::thread::Builder::new()
        .name(format!("kgw-official-shutdown-{role}-{network}"))
        .spawn(move || {
            let _ = shutdown_tx.send(shutdown());
        }) {
        Ok(shutdown_thread) => shutdown_thread,
        Err(error) => {
            return kgw_publish_stop_failure_v1(
                stop_outcome_path,
                role,
                network,
                KgwOfficialShutdownFailureV1::not_proven(format!(
                    "start official shutdown worker failed: {error}"
                )),
            );
        }
    };

    let (shutdown_result, parent_lost) =
        kgw_wait_for_shutdown_result_v1(&shutdown_rx, parent_identity, parent_lost, budget);
    match shutdown_result {
        Ok(Ok(evidence)) => {
            if let Err(panic) = shutdown_thread.join() {
                return kgw_publish_stop_failure_v1(
                    stop_outcome_path,
                    role,
                    network,
                    KgwOfficialShutdownFailureV1::terminal(format!(
                        "official shutdown worker panicked after reporting terminal shutdown: {}",
                        kgw_panic_payload_message_v1(panic.as_ref())
                    )),
                );
            }
            if !parent_lost
                && let Err(error) = kgw_write_stop_outcome_v1(
                    stop_outcome_path,
                    role,
                    network,
                    "STOPPED",
                    true,
                    Some(&evidence),
                    None,
                )
            {
                return kgw_publish_stop_failure_v1(
                    stop_outcome_path,
                    role,
                    network,
                    KgwOfficialShutdownFailureV1::terminal(format!(
                        "publish terminal STOPPED outcome failed: {error}"
                    )),
                );
            }
            KgwPostReadyStopOutcomeV1::Stopped
        }
        Ok(Err(failure)) if parent_lost => {
            let failure = match shutdown_thread.join() {
                Ok(()) => failure,
                Err(panic) => KgwOfficialShutdownFailureV1::not_proven(format!(
                    "{};official shutdown worker panicked before terminality could be proven: {}",
                    failure.error,
                    kgw_panic_payload_message_v1(panic.as_ref())
                )),
            };
            KgwPostReadyStopOutcomeV1::ParentLostFailed(failure)
        }
        Ok(Err(failure)) => {
            let failure = match shutdown_thread.join() {
                Ok(()) => failure,
                Err(panic) => KgwOfficialShutdownFailureV1::not_proven(format!(
                    "{};official shutdown worker panicked before terminality could be proven: {}",
                    failure.error,
                    kgw_panic_payload_message_v1(panic.as_ref())
                )),
            };
            kgw_publish_stop_failure_v1(stop_outcome_path, role, network, failure)
        }
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) if parent_lost => {
            // No parent remains to perform the normal exact-Child forced fallback.
            // Exiting this self-worker is the only bounded way to guarantee it
            // cannot retain its owned runtime, ports, or database indefinitely.
            std::process::exit(1);
        }
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            let Some(budget) = budget else {
                return kgw_publish_stop_failure_v1(
                    stop_outcome_path,
                    role,
                    network,
                    KgwOfficialShutdownFailureV1::not_proven(
                        "unbounded official shutdown unexpectedly reported timeout",
                    ),
                );
            };
            let error = format!(
                "official shutdown exceeded child budget;timeout_ms={}",
                budget.as_millis()
            );
            // The shutdown worker and any official runtime it owns are deliberately
            // retained by this process. The post-READY caller must hold until the
            // parent force-terminates this exact Child handle.
            kgw_publish_stop_failure_v1(
                stop_outcome_path,
                role,
                network,
                KgwOfficialShutdownFailureV1::not_proven(error),
            )
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) if parent_lost => {
            let error = match shutdown_thread.join() {
                Ok(()) => {
                    "official shutdown worker disconnected after parent loss without an outcome"
                        .to_string()
                }
                Err(panic) => format!(
                    "official shutdown worker panicked after parent loss without an outcome: {}",
                    kgw_panic_payload_message_v1(panic.as_ref())
                ),
            };
            KgwPostReadyStopOutcomeV1::ParentLostFailed(KgwOfficialShutdownFailureV1::not_proven(
                error,
            ))
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            let error = match shutdown_thread.join() {
                Ok(()) => "official shutdown worker disconnected without an outcome".to_string(),
                Err(panic) => format!(
                    "official shutdown worker panicked without an outcome: {}",
                    kgw_panic_payload_message_v1(panic.as_ref())
                ),
            };
            kgw_publish_stop_failure_v1(
                stop_outcome_path,
                role,
                network,
                KgwOfficialShutdownFailureV1::not_proven(error),
            )
        }
    }
}

fn kgw_execute_stop_request_v1<F>(
    stop_request_path: &std::path::Path,
    stop_outcome_path: &std::path::Path,
    role: &str,
    network: &str,
    node_mode: &str,
    parent_identity: &crate::integrated_runtime_commands::KgwProcessIdentityV1,
    shutdown: F,
) -> KgwPostReadyStopOutcomeV1
where
    F: FnOnce() -> Result<String, KgwOfficialShutdownFailureV1> + Send + 'static,
{
    kgw_execute_stop_request_with_budget_v1(
        stop_request_path,
        stop_outcome_path,
        role,
        network,
        parent_identity,
        crate::integrated_runtime_commands::kgw_child_official_shutdown_budget_ms_v1(
            role, node_mode,
        )
        .map(std::time::Duration::from_millis),
        shutdown,
    )
}

struct KgwSupervisedStopContextV1<'a> {
    stop_request_path: &'a std::path::Path,
    stop_outcome_path: &'a std::path::Path,
    role: &'a str,
    network: &'a str,
    node_mode: &'a str,
    parent_identity: &'a crate::integrated_runtime_commands::KgwProcessIdentityV1,
}

fn kgw_execute_supervised_stop_request_v1<F, S>(
    context: KgwSupervisedStopContextV1<'_>,
    runtime_failure: F,
    shutdown: S,
) -> KgwPostReadyStopOutcomeV1
where
    F: FnMut() -> Result<Option<String>, String>,
    S: FnOnce() -> Result<String, KgwOfficialShutdownFailureV1> + Send + 'static,
{
    let KgwSupervisedStopContextV1 {
        stop_request_path,
        stop_outcome_path,
        role,
        network,
        node_mode,
        parent_identity,
    } = context;
    let event = match kgw_wait_for_post_ready_event_v1(
        stop_request_path,
        role,
        network,
        parent_identity,
        runtime_failure,
    ) {
        Ok(event) => event,
        Err(error) => {
            let failure = KgwOfficialShutdownFailureV1::not_proven(error);
            return kgw_publish_stop_failure_v1(stop_outcome_path, role, network, failure);
        }
    };

    match event {
        KgwPostReadyLifetimeEventV1::StopRequested => kgw_execute_stop_request_v1(
            stop_request_path,
            stop_outcome_path,
            role,
            network,
            node_mode,
            parent_identity,
            shutdown,
        ),
        KgwPostReadyLifetimeEventV1::ParentLost => kgw_execute_stop_request_v1(
            stop_request_path,
            stop_outcome_path,
            role,
            network,
            node_mode,
            parent_identity,
            shutdown,
        ),
        KgwPostReadyLifetimeEventV1::RuntimeFailed(root_cause) => {
            let (shutdown_tx, shutdown_rx) = std::sync::mpsc::sync_channel(1);
            let shutdown_thread = match std::thread::Builder::new()
                .name(format!("kgw-runtime-failure-cleanup-{role}-{network}"))
                .spawn(move || {
                    let _ = shutdown_tx.send(shutdown());
                }) {
                Ok(thread) => thread,
                Err(error) => {
                    let failure = KgwOfficialShutdownFailureV1::not_proven(format!(
                        "runtime terminated unexpectedly after READY;root_cause={root_cause};cleanup_start_error={error}"
                    ));
                    let _ = kgw_write_stop_outcome_v1(
                        stop_outcome_path,
                        role,
                        network,
                        "FAILED",
                        false,
                        None,
                        Some(&failure.error),
                    );
                    return KgwPostReadyStopOutcomeV1::RuntimeFailed(failure);
                }
            };
            let (shutdown_result, parent_lost) = kgw_wait_for_shutdown_result_v1(
                &shutdown_rx,
                parent_identity,
                false,
                crate::integrated_runtime_commands::kgw_child_official_shutdown_budget_ms_v1(
                    role, node_mode,
                )
                .map(std::time::Duration::from_millis),
            );
            let mut failure = match shutdown_result {
                Ok(Ok(evidence)) => match shutdown_thread.join() {
                    Ok(()) => KgwOfficialShutdownFailureV1::terminal(format!(
                        "runtime terminated unexpectedly after READY;root_cause={root_cause};cleanup={evidence}"
                    )),
                    Err(panic) => KgwOfficialShutdownFailureV1::not_proven(format!(
                        "runtime terminated unexpectedly after READY;root_cause={root_cause};cleanup_panic={}",
                        kgw_panic_payload_message_v1(panic.as_ref())
                    )),
                },
                Ok(Err(cleanup_failure)) => KgwOfficialShutdownFailureV1 {
                    error: format!(
                        "runtime terminated unexpectedly after READY;root_cause={root_cause};cleanup_error={}",
                        cleanup_failure.error
                    ),
                    terminality: cleanup_failure.terminality,
                },
                Err(error) => KgwOfficialShutdownFailureV1::not_proven(format!(
                    "runtime terminated unexpectedly after READY;root_cause={root_cause};cleanup_wait_error={error}"
                )),
            };
            if parent_lost {
                // No exact parent remains to consume a typed outcome or force a
                // nonterminal cleanup fallback. Exit this worker boundedly so
                // it cannot retain any remaining owned component indefinitely.
                return KgwPostReadyStopOutcomeV1::ParentLostFailed(failure);
            }
            if let Err(publish_error) = kgw_write_stop_outcome_v1(
                stop_outcome_path,
                role,
                network,
                "FAILED",
                failure.terminality == KgwOwnedRuntimeTerminalityV1::ProvenTerminal,
                None,
                Some(&failure.error),
            ) {
                failure.error = format!(
                    "{};runtime_failure_outcome_publish_error={publish_error}",
                    failure.error
                );
                // The parent can trust a terminal cleanup result only after it
                // validates the typed outcome. Retain the exact child for the
                // deterministic parent fallback when publication fails.
                failure.terminality = KgwOwnedRuntimeTerminalityV1::NotProven;
            }
            KgwPostReadyStopOutcomeV1::RuntimeFailed(failure)
        }
    }
}

fn kgw_hold_for_parent_force_fallback_v1() -> ! {
    loop {
        std::thread::park_timeout(std::time::Duration::from_secs(60));
    }
}

fn kgw_write_startup_control_v1(
    path: Option<&std::path::Path>,
    role: &str,
    network: &str,
    outcome: &str,
    evidence: Option<&str>,
    error: Option<&str>,
) -> Result<(), String> {
    let Some(path) = path else {
        return Err("startup control path is missing or invalid".to_string());
    };

    if outcome != "READY" && outcome != "FAILED" {
        return Err(format!("invalid startup control outcome: {outcome}"));
    }

    let message = KgwStartupControlMessageV1 {
        version: KGW_STARTUP_CONTROL_VERSION_V1,
        outcome,
        runtime_role: role,
        network,
        evidence,
        error,
    };
    let payload = serde_json::to_vec(&message).map_err(|serialize_error| {
        format!("serialize startup control failed: {serialize_error}")
    })?;
    static STARTUP_CONTROL_SEQUENCE: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(1);
    let temporary = path.with_extension(format!(
        "{}-{}-{}.writing",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or_default(),
        STARTUP_CONTROL_SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
    ));

    {
        use std::io::Write;
        let mut options = std::fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(&temporary)
            .map_err(|write_error| format!("create startup control failed: {write_error}"))?;
        file.write_all(&payload)
            .map_err(|write_error| format!("write startup control failed: {write_error}"))?;
        file.sync_all()
            .map_err(|write_error| format!("sync startup control failed: {write_error}"))?;
    }

    if let Err(rename_error) = std::fs::rename(&temporary, path) {
        let _ = std::fs::remove_file(&temporary);
        return Err(format!("publish startup control failed: {rename_error}"));
    }

    Ok(())
}

/// Headless, normal-build, Mainnet-only owner. This is NOT the E2E smoke parent.
/// A dedicated Windows service owns this process and signals an exact stop file.
/// The actual official core stays in one supervised, same-executable Rust worker.
pub fn try_run_kgw_persistent_mainnet_service_parent_from_args() -> bool {
    let args: Vec<String> = std::env::args().collect();
    if !args
        .iter()
        .any(|arg| arg == "--kgw-persistent-mainnet-parent")
    {
        return false;
    }
    let required = |name: &str| {
        kgw_self_worker_arg_value(&args, name)
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| {
                eprintln!("missing required persistent Mainnet service argument {name}");
                std::process::exit(2);
            })
    };
    if args
        .iter()
        .any(|arg| arg == "--kgw-live-smoke-parent" || arg == "--kgw-self-worker")
    {
        eprintln!("persistent Mainnet mode cannot be combined with test/child modes");
        std::process::exit(2);
    }
    if required("--network") != "mainnet" {
        eprintln!("persistent Mainnet service refuses any other network");
        std::process::exit(2);
    }
    let appdir = required("--appdir");
    let rpc = required("--rpc");
    let p2p = required("--listen");
    if rpc != "127.0.0.1:16110" || p2p != "127.0.0.1:16111" {
        eprintln!("persistent Mainnet service requires exact loopback RPC and P2P listeners");
        std::process::exit(2);
    }
    let stop_file = std::path::PathBuf::from(required("--service-stop-file"));
    if !std::path::Path::new(&appdir).is_absolute()
        || !stop_file.is_absolute()
        || stop_file.exists()
    {
        eprintln!("persistent Mainnet data/control paths invalid or stale stop signal exists");
        std::process::exit(2);
    }

    let started = crate::integrated_runtime_commands::kgw_live_smoke_parent_start_v1(
        "mainnet".to_string(),
        appdir,
        rpc,
        Some(p2p),
    );
    match started {
        Ok(evidence) if evidence.contains("readiness=READY") && evidence.contains("role=node") => {
            println!("KGW_R26_PERSISTENT_MAINNET_NODE_STARTED;{evidence}");
        }
        Ok(evidence) => {
            eprintln!("persistent Mainnet worker did not prove native readiness: {evidence}");
            std::process::exit(1);
        }
        Err(error) => {
            eprintln!("persistent Mainnet worker startup failed: {error}");
            std::process::exit(1);
        }
    }
    use std::io::Write;
    let _ = std::io::stdout().flush();
    // The existing same-exe child stdout/stderr is captured by the KGW owner
    // registry. Surface only bounded sync/error records to the service log.
    // No new logger, child daemon, network access, or mining changes.
    let mut last_native_log_sequence: u64 = 0;
    loop {
        std::thread::sleep(std::time::Duration::from_secs(5));
        if stop_file.exists() {
            let request = std::fs::read_to_string(&stop_file).unwrap_or_default();
            if request != "KGW_R26_MAINNET_GRACEFUL_STOP_V1\n" {
                eprintln!("persistent Mainnet stop request invalid; refusing unauthenticated stop");
                std::process::exit(3);
            }
            let result = crate::integrated_runtime_commands::kgw_kgw_disable_network_v1(
                "mainnet".to_string(),
                Some("node".to_string()),
            );
            match result {
                Ok(outcome)
                    if outcome.contains("graceful=true")
                        && outcome.contains("forced=false")
                        && outcome.contains("running=false") =>
                {
                    let _ = std::fs::remove_file(&stop_file);
                    println!("KGW_R26_PERSISTENT_MAINNET_GRACEFUL_STOP_PASS;{outcome}");
                    let _ = std::io::stdout().flush();
                    return true;
                }
                other => {
                    eprintln!("persistent Mainnet stop was not gracefully proven: {other:?}");
                    std::process::exit(3);
                }
            }
        }
        // Read the existing in-memory raw process log ring, not a new file.
        // Avoid repeating entries or dumping unbounded logs to service stdout.
        if let Ok(report) = crate::integrated_runtime_commands::kgw_kgw_runtime_logs_v1(
            Some("mainnet".to_string()),
            Some("node".to_string()),
            None,
        ) {
            let mut shown = 0usize;
            for entry in report.entries {
                if entry.sequence <= last_native_log_sequence {
                    continue;
                }
                last_native_log_sequence = entry.sequence;
                let raw_lower = entry.raw_text.to_ascii_lowercase();
                let useful = ["ibd", "sync", "pruning", "proof", "header", "error", "warn"]
                    .iter()
                    .any(|token| raw_lower.contains(token));
                if useful && shown < 32 {
                    let one_line = entry
                        .raw_text
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ");
                    let short = one_line.chars().take(900).collect::<String>();
                    println!(
                        "KGW_R26_IBD_CAPTURE;seq={};source={};{}",
                        entry.sequence, entry.stream, short
                    );
                    shown += 1;
                }
            }
            if shown > 0 {
                let _ = std::io::stdout().flush();
            }
        }
        let status = crate::integrated_runtime_commands::kgw_runtime_owner_status_v1(
            Some("mainnet".to_string()),
            Some("node".to_string()),
        );
        match status {
            Ok(value)
                if value.contains("running=true")
                    && value.contains("network=mainnet")
                    && value.contains("role=node") => {}
            other => {
                eprintln!("persistent Mainnet worker lost ownership: {other:?}");
                std::process::exit(4);
            }
        }
    }
}

pub fn try_run_kgw_live_smoke_parent_from_args() -> bool {
    let args: Vec<String> = std::env::args().collect();
    if !args.iter().any(|arg| arg == "--kgw-live-smoke-parent") {
        return false;
    }

    let network =
        kgw_self_worker_arg_value(&args, "--network").unwrap_or_else(|| "mainnet".to_string());
    if !matches!(network.as_str(), "mainnet" | "testnet10") {
        eprintln!("live smoke parent supports only mainnet and testnet10");
        std::process::exit(2);
    }
    let appdir = kgw_self_worker_arg_value(&args, "--appdir")
        .unwrap_or_else(|| kgw_self_worker_default_appdir(&network));
    let rpc = kgw_self_worker_arg_value(&args, "--rpc")
        .unwrap_or_else(|| kgw_self_worker_default_rpc(&network).to_string());
    let p2p_listen = kgw_self_worker_arg_value(&args, "--listen");

    match crate::integrated_runtime_commands::kgw_live_smoke_parent_start_v1(
        network, appdir, rpc, p2p_listen,
    ) {
        Ok(evidence) => println!("{evidence}"),
        Err(error) => {
            eprintln!("live smoke parent start failed: {error}");
            std::process::exit(1);
        }
    }

    loop {
        std::thread::park_timeout(std::time::Duration::from_secs(60));
    }
}

/// Bounded owner-run diagnostic for the *normal* Release binary, not a WDIO build.
/// Only a loopback Stratum bridge attached to the already-running Mainnet RPC.
/// No ASIC config, firewall, public bind, node launch or scheduled background owner.
pub fn try_run_kgw_one_asic_private_path_check_from_args() -> bool {
    use std::io::Write;
    let args = std::env::args().collect::<Vec<_>>();
    if !args
        .iter()
        .any(|arg| arg == "--kgw-r26-one-asic-loopback-check")
    {
        return false;
    }
    let duration_seconds = match args.as_slice() {
        [_, flag] if flag == "--kgw-r26-one-asic-loopback-check" => 55,
        [_, flag, duration_flag, value]
            if flag == "--kgw-r26-one-asic-loopback-check"
                && duration_flag == "--duration-seconds"
                && value == "180" =>
        {
            180
        }
        _ => {
            eprintln!("R26_MANUAL_CANARY_FAIL_CLOSED_UNEXPECTED_ARGUMENTS");
            std::process::exit(2);
        }
    };
    if std::env::var("KGW_E2E_REQUIRE_LOOPBACK_BRIDGE")
        .ok()
        .as_deref()
        != Some("1")
    {
        eprintln!("R26_MANUAL_CANARY_FAIL_CLOSED_LOOPBACK_GUARD_NOT_ARMED");
        std::process::exit(2);
    }
    let appdir = std::env::var_os("KASPA_GATEWAY_DATA_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_default();
    if !appdir.is_absolute()
        || appdir.file_name().and_then(|s| s.to_str())
            != Some("runtime-e2e-one-asic-release-native-20261105")
        || !appdir.is_dir()
    {
        eprintln!("R26_MANUAL_CANARY_FAIL_CLOSED_ISOLATION_PATH");
        std::process::exit(2);
    }
    for address in ["127.0.0.1:5555", "127.0.0.1:22114"] {
        if std::net::TcpListener::bind(address).is_err() {
            eprintln!("R26_MANUAL_CANARY_FAIL_CLOSED_LISTENER_CONFLICT");
            std::process::exit(2);
        }
    }
    let effective: kaspa_gateway_rk_bridge::EffectiveBridgeSettings =
        serde_json::from_value(serde_json::json!({
            "version": 1,
            "global": {
                "kaspaRpcEndpoint": "127.0.0.1:16110",
                "healthCheckListen": null,
                "webDashboardListen": null,
                "logToFile": false
            },
            "instances": [{
                "instanceId": "bridge-1",
                "stratumListen": "127.0.0.1:5555",
                "prometheusListen": "127.0.0.1:22114",
                "minShareDiff": 8192,
                "logToFile": false
            }]
        }))
        .unwrap_or_else(|_| {
            eprintln!("R26_MANUAL_CANARY_FAIL_CLOSED_SETTINGS_SCHEMA");
            std::process::exit(2);
        });
    if effective.instances.len() != 1
        || effective.instances[0].stratum_listen != "127.0.0.1:5555"
        || effective.instances[0].prometheus_listen.as_deref() != Some("127.0.0.1:22114")
        || effective.global.kaspa_rpc_endpoint != "127.0.0.1:16110"
    {
        eprintln!("R26_MANUAL_CANARY_FAIL_CLOSED_SETTINGS_POLICY");
        std::process::exit(2);
    }

    let startup = crate::integrated_runtime_commands::kgw_kgw_apply_node_settings_v1(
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
        Some(effective),
        None,
        None,
    );
    match startup {
        Ok(receipt) if receipt.contains("role=bridge") && receipt.contains("readiness=READY") => {
            println!("R26_EXACT_RELEASE_NATIVE_BRIDGE_READY;{}", receipt);
            let _ = std::io::stdout().flush();
        }
        other => {
            eprintln!("R26_MANUAL_CANARY_START_NOT_PROVEN;{other:?}");
            let _ = crate::integrated_runtime_commands::kgw_kgw_disable_network_v1(
                "mainnet".to_string(),
                Some("bridge".to_string()),
            );
            std::process::exit(1);
        }
    }

    // A caller may run a loopback Stratum protocol probe during this window.
    // Expiration is enforced by the *same* parent, not merely by a grant file.
    std::thread::sleep(std::time::Duration::from_secs(duration_seconds));
    let stopped = crate::integrated_runtime_commands::kgw_kgw_disable_network_v1(
        "mainnet".to_string(),
        Some("bridge".to_string()),
    );
    match stopped {
        Ok(receipt)
            if receipt.contains("graceful=true")
                && receipt.contains("forced=false")
                && receipt.contains("running=false") =>
        {
            println!(
                "R26_EXACT_RELEASE_NATIVE_BRIDGE_GRACEFUL_STOP_PASS;{}",
                receipt
            );
            let _ = std::io::stdout().flush();
            true
        }
        other => {
            eprintln!("R26_MANUAL_CANARY_STOP_NOT_PROVEN;{other:?}");
            std::process::exit(3);
        }
    }
}

pub fn try_run_kgw_self_worker_from_args() -> bool {
    let args: Vec<String> = std::env::args().collect();

    if !args.iter().any(|arg| arg == "--kgw-self-worker") {
        return false;
    }

    let role =
        kgw_self_worker_arg_value(&args, "--kgw-self-worker").unwrap_or_else(|| "node".to_string());
    let role_key = role.trim().to_ascii_lowercase();
    let network =
        kgw_self_worker_arg_value(&args, "--network").unwrap_or_else(|| "mainnet".to_string());
    let appdir = kgw_self_worker_arg_value(&args, "--appdir")
        .unwrap_or_else(|| kgw_self_worker_default_appdir(&network));
    let rpc = kgw_self_worker_arg_value(&args, "--rpc")
        .unwrap_or_else(|| kgw_self_worker_default_rpc(&network).to_string());
    let p2p_listen = kgw_self_worker_arg_value(&args, "--listen");
    let stratum = kgw_self_worker_arg_value(&args, "--stratum")
        .unwrap_or_else(|| kgw_self_worker_default_stratum(&network).to_string());
    let utxoindex = args.iter().any(|arg| arg == "--utxoindex");
    let archival = args.iter().any(|arg| arg == "--archival");
    let effective_node_settings_path =
        kgw_self_worker_arg_value(&args, "--effective-node-settings-path");
    let effective_node_settings = match effective_node_settings_path.as_deref() {
        Some(path) => std::fs::read(path)
            .map_err(|error| format!("read effective Node settings failed {path}: {error}"))
            .and_then(|payload| {
                serde_json::from_slice::<kaspa_gateway_rk_node::EffectiveNodeSettings>(&payload)
                    .map_err(|error| {
                        format!("parse effective Node settings failed {path}: {error}")
                    })
            })
            .and_then(|settings| {
                settings.validate().map_err(|error| error.to_string())?;
                Ok(settings)
            }),
        None => Err("effective Node settings path is missing".to_string()),
    };
    let effective_bridge_settings_path =
        kgw_self_worker_arg_value(&args, "--effective-bridge-settings-path");
    let effective_bridge_settings = match effective_bridge_settings_path.as_deref() {
        Some(path) => std::fs::read(path)
            .map_err(|error| format!("read effective Bridge settings failed {path}: {error}"))
            .and_then(|payload| {
                serde_json::from_slice::<kaspa_gateway_rk_bridge::EffectiveBridgeSettings>(&payload)
                    .map_err(|error| {
                        format!("parse effective Bridge settings failed {path}: {error}")
                    })
            })
            .and_then(|settings| {
                let network = kaspa_gateway_rk_bridge::BridgeRuntimeNetwork::parse(&network)
                    .map_err(|error| error.to_string())?;
                settings
                    .validate_for_network(network)
                    .map_err(|error| error.to_string())?;
                Ok(settings)
            }),
        None => Err("effective Bridge settings path is missing".to_string()),
    };
    let startup_control_path = kgw_startup_control_path_from_args_v1(&args);
    let stop_request_path =
        kgw_stop_control_path_from_args_v1(&args, "--stop-request-path", "-request.json");
    let stop_outcome_path =
        kgw_stop_control_path_from_args_v1(&args, "--stop-outcome-path", "-outcome.json");
    let parent_identity = match kgw_parent_identity_from_args_v1(&args) {
        Ok(identity) => identity,
        Err(error) => {
            let _ = kgw_write_startup_control_v1(
                startup_control_path.as_deref(),
                &role_key,
                &network,
                "FAILED",
                None,
                Some(&error),
            );
            std::process::exit(1);
        }
    };
    let actual_parent_identity =
        crate::integrated_runtime_commands::kgw_process_identity_for_worker_v1(parent_identity.pid);
    if actual_parent_identity.as_ref() != Ok(&parent_identity) {
        let error = format!(
            "desktop parent identity is not exact or is already terminal;expected_pid={}",
            parent_identity.pid
        );
        let _ = kgw_write_startup_control_v1(
            startup_control_path.as_deref(),
            &role_key,
            &network,
            "FAILED",
            None,
            Some(&error),
        );
        std::process::exit(1);
    }

    let bridge_node_mode = if role_key == "bridge" {
        kgw_self_worker_arg_value(&args, "--node-mode")
            .unwrap_or_else(|| "external".to_string())
            .trim()
            .to_ascii_lowercase()
    } else {
        String::new()
    };

    let bridge_owns_inprocess_node = matches!(
        bridge_node_mode.as_str(),
        "inprocess" | "inproc" | "official-inprocess-node" | "inprocess-node"
    );

    let node_mode = if role_key == "node" {
        kgw_self_worker_arg_value(&args, "--node-mode").unwrap_or_default()
    } else {
        String::new()
    };

    let startup_result = match role_key.as_str() {
        "node" => effective_node_settings.and_then(|effective_node_settings| {
            kgw_run_node_self_worker(
                &network,
                &node_mode,
                &appdir,
                &rpc,
                &args,
                p2p_listen.as_deref(),
                utxoindex,
                archival,
                startup_control_path.as_deref(),
                stop_request_path.as_deref(),
                stop_outcome_path.as_deref(),
                &parent_identity,
                effective_node_settings,
            )
        }),
        "bridge" => {
            // KGW_BRIDGE_INPROCESS_SETLOGGERERROR_V14
            // External bridge keeps the bridge tracing subscriber so raw bridge logs remain visible.
            // In-process bridge must not initialize a second process-global tracing/log subscriber
            // before embedded kaspad starts, otherwise rusty-kaspa can panic with SetLoggerError.
            if !bridge_owns_inprocess_node {
                kgw_init_bridge_self_worker_raw_tracing_r23();
            }

            let effective_node_settings = if bridge_owns_inprocess_node {
                effective_node_settings.map(Some)
            } else {
                Ok(None)
            };
            effective_node_settings.and_then(|effective_node_settings| {
                effective_bridge_settings.and_then(|effective_bridge_settings| {
                    kgw_run_bridge_self_worker(
                        &network,
                        &appdir,
                        &rpc,
                        p2p_listen.as_deref(),
                        &stratum,
                        &args,
                        startup_control_path.as_deref(),
                        stop_request_path.as_deref(),
                        stop_outcome_path.as_deref(),
                        &parent_identity,
                        effective_node_settings,
                        effective_bridge_settings,
                    )
                })
            })
        }
        other => Err(format!("unsupported self-worker role: {other}")),
    };

    match startup_result {
        Ok(stop_outcome) => match kgw_post_ready_stop_action_v1(&stop_outcome) {
            KgwPostReadyStopActionV1::Return => true,
            KgwPostReadyStopActionV1::ExitFailure => std::process::exit(1),
            KgwPostReadyStopActionV1::HoldForParentForce => kgw_hold_for_parent_force_fallback_v1(),
        },
        Err(error) => {
            // Only errors produced before READY are allowed to use startup FAILED.
            // Post-READY Stop failures are typed separately above and can never
            // overwrite the startup-control outcome.
            let _ = kgw_write_startup_control_v1(
                startup_control_path.as_deref(),
                &role_key,
                &network,
                "FAILED",
                None,
                Some(&error),
            );
            std::process::exit(1);
        }
    }
}

fn kgw_self_worker_arg_value(args: &[String], key: &str) -> Option<String> {
    args.windows(2)
        .find(|window| window[0] == key)
        .map(|window| window[1].clone())
}

fn kgw_self_worker_default_appdir(network: &str) -> String {
    let network = match network.trim().to_ascii_lowercase().as_str() {
        "testnet" | "testnet10" => "testnet10",
        "testnet13" | "tn13" => "testnet13",
        "testnet14" | "tn14" => "testnet14",
        _ => "mainnet",
    };

    if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
        std::path::PathBuf::from(local_app_data)
            .join("KaspaGateway")
            .join("nodes")
            .join(network)
            .to_string_lossy()
            .to_string()
    } else {
        std::env::temp_dir()
            .join("KaspaGateway")
            .join("nodes")
            .join(network)
            .to_string_lossy()
            .to_string()
    }
}

fn kgw_self_worker_default_rpc(network: &str) -> &'static str {
    match network.trim().to_ascii_lowercase().as_str() {
        "testnet10" | "testnet" => "127.0.0.1:16210",
        "testnet13" | "tn13" => "127.0.0.1:16210",
        "testnet14" | "tn14" => "127.0.0.1:16810",
        _ => "127.0.0.1:16110",
    }
}

fn kgw_self_worker_default_stratum(network: &str) -> &'static str {
    match network.trim().to_ascii_lowercase().as_str() {
        "testnet10" | "testnet" => "127.0.0.1:15555",
        "testnet13" | "tn13" => "127.0.0.1:25555",
        _ => "127.0.0.1:5555",
    }
}

#[allow(clippy::too_many_arguments)]
fn kgw_run_node_self_worker(
    network: &str,
    node_mode: &str,
    appdir: &str,
    rpc: &str,
    args: &[String],
    p2p_listen: Option<&str>,
    utxoindex: bool,
    archival: bool,
    startup_control_path: Option<&std::path::Path>,
    stop_request_path: Option<&std::path::Path>,
    stop_outcome_path: Option<&std::path::Path>,
    parent_identity: &crate::integrated_runtime_commands::KgwProcessIdentityV1,
    effective_node_settings: kaspa_gateway_rk_node::EffectiveNodeSettings,
) -> Result<KgwPostReadyStopOutcomeV1, String> {
    // Do not silently reclassify PassiveSync or Daemon as InProc in the
    // actual official-core process. The parent mode must arrive explicitly.
    let normalized = node_mode.trim().to_ascii_lowercase();
    if !matches!(
        normalized.as_str(),
        "integrated-inproc" | "integrated-as-daemon" | "integrated-as-passive-sync"
    ) {
        return Err("node worker requires an explicit supported integrated node mode".into());
    }
    let mut settings = kaspa_gateway_rk_node::NodeSettings::from_strings(
        network.to_string(),
        normalized,
        "disable".to_string(),
    )
    .map_err(|error| error.to_string())?;

    let child_supplied_effective = effective_node_settings.clone();
    settings
        .apply_effective_node_settings(effective_node_settings)
        .map_err(|error| error.to_string())?;
    if settings.node_kind == kaspa_gateway_rk_node::KaspadNodeKind::IntegratedAsPassiveSync {
        // An altered child payload cannot bypass the parent outbound-only
        // policy or be normalized silently after the attested settings path.
        settings
            .apply_passive_sync_policy_v1()
            .map_err(|error| error.to_string())?;
        if settings.effective_node != child_supplied_effective {
            return Err(
                "PassiveSync worker effective settings violate outbound-only policy".to_string(),
            );
        }
    }
    settings.app_dir_name = appdir.to_string();
    if settings.rpc_endpoint != rpc
        || settings.p2p_listen.as_deref() != p2p_listen
        || settings.enable_utxo_index != utxoindex
        || settings.archival != archival
    {
        return Err(
            "effective Node settings do not match worker-owned compatibility arguments".to_string(),
        );
    }

    #[cfg(windows)]
    integrated_runtime_commands::kgw_verify_existing_child_v49(&settings,false)?;
    #[cfg(all(windows, feature = "tn13-native"))]
    if settings.network == kaspa_gateway_rk_node::KgwNetwork::Testnet13 {
        #[cfg(feature = "official-kaspa-runtime-mainline")]
        if scoped_node_worker_v64::load_for_worker(args, &settings)?.is_some() {
            return Err("TN13 does not support scoped Mainline providers".into());
        }
        return tn13_worker::run(KgwSupervisedStopContextV1 {
            stop_request_path: stop_request_path.ok_or("missing stop request path")?,
            stop_outcome_path: stop_outcome_path.ok_or("missing stop outcome path")?,
            role: "node", network, node_mode: settings.node_kind.as_str(), parent_identity,
        }, startup_control_path, serde_json::to_vec(&(Some(&settings), None::<()>)).map_err(|e| e.to_string())?);
    }
    let runtime = kaspa_gateway_rk_node::KgwRealOwnerRuntime::new();
    #[cfg(all(windows, feature = "official-kaspa-runtime-mainline"))]
    let (status, provider_monitor) = {
        match scoped_node_worker_v64::load_for_worker(args, &settings)? {
            Some(loaded) => {
                let monitor = std::sync::Arc::new(scoped_node_worker_v64::ProviderMonitor::new(
                    loaded.config.observation(),
                ));
                let status = runtime
                    .start_node_owner_session_scoped_supervised(&settings, loaded.config)
                    .map_err(|error| error.to_string())?;
                (status, Some(monitor))
            }
            None => (
                runtime.start_node_owner_session(&settings).map_err(|error| error.to_string())?,
                None,
            ),
        }
    };
    #[cfg(not(all(windows, feature = "official-kaspa-runtime-mainline")))]
    let status = {
        let _ = args;
        runtime.start_node_owner_session(&settings).map_err(|error| error.to_string())?
    };

    if !status.official_core_running {
        return Err(format!(
            "official core did not start;network={};policy={};message={}",
            settings.network.as_str(),
            status.start_policy.as_str(),
            status.last_message
        ));
    }

    let readiness = status.last_message;
    #[cfg(all(windows, feature = "official-kaspa-runtime-mainline"))]
    if let Some(monitor) = &provider_monitor { monitor.report_if_changed(); }
    kgw_write_startup_control_v1(
        startup_control_path,
        "node",
        settings.network.as_str(),
        "READY",
        Some(&readiness),
        None,
    )?;

    let stop_request_path =
        stop_request_path.ok_or_else(|| "stop request path is missing or invalid".to_string())?;
    let stop_outcome_path =
        stop_outcome_path.ok_or_else(|| "stop outcome path is missing or invalid".to_string())?;
    let observation = kaspa_gateway_rk_bridge::observation::start_runtime_observer(
        kaspa_gateway_rk_bridge::BridgeRuntimeNetwork::parse(network)
            .map_err(|error| error.to_string())?,
        "node",
        rpc,
    )?;
    let monitor_runtime = runtime.clone();
    let monitor_network = settings.network;
    #[cfg(all(windows, feature = "official-kaspa-runtime-mainline"))]
    let monitor_provider = provider_monitor.clone();
    Ok(kgw_execute_supervised_stop_request_v1(
        KgwSupervisedStopContextV1 {
            stop_request_path,
            stop_outcome_path,
            role: "node",
            network: settings.network.as_str(),
            node_mode: settings.node_kind.as_str(),
            parent_identity,
        },
        move || {
            #[cfg(all(windows, feature = "official-kaspa-runtime-mainline"))]
            if let Some(monitor) = &monitor_provider { monitor.report_if_changed(); }
            monitor_runtime
                .terminal_failure(monitor_network)
                .map_err(|error| error.to_string())
        },
        move || {
            // Join the local RPC observer before closing the owned node.
            let observer_outcome = observation.stop_and_join();
            let stopped = runtime.stop_network(settings.network);
            #[cfg(all(windows, feature = "official-kaspa-runtime-mainline"))]
            if let Some(monitor) = &provider_monitor { monitor.report_if_changed(); }
            let owner_outcome = match stopped {
                Ok(status) => Ok(status.last_message),
                Err(error @ kaspa_gateway_rk_node::KgwRealOwnerError::ShutdownFailed(_)) => {
                    Err(KgwOfficialShutdownFailureV1::terminal(error.to_string()))
                }
                Err(error) => Err(KgwOfficialShutdownFailureV1::not_proven(error.to_string())),
            };
            kgw_merge_observer_shutdown_v1(observer_outcome, owner_outcome)
        },
    ))
}

#[allow(clippy::too_many_arguments)]
fn kgw_run_bridge_self_worker(
    network: &str,
    appdir: &str,
    rpc: &str,
    p2p_listen: Option<&str>,
    stratum: &str,
    args: &[String],
    startup_control_path: Option<&std::path::Path>,
    stop_request_path: Option<&std::path::Path>,
    stop_outcome_path: Option<&std::path::Path>,
    parent_identity: &crate::integrated_runtime_commands::KgwProcessIdentityV1,
    effective_node_settings: Option<kaspa_gateway_rk_node::EffectiveNodeSettings>,
    effective_bridge_settings: kaspa_gateway_rk_bridge::EffectiveBridgeSettings,
) -> Result<KgwPostReadyStopOutcomeV1, String> {
    let bridge_node_mode = kgw_self_worker_arg_value(args, "--node-mode")
        .unwrap_or_else(|| "external".to_string())
        .trim()
        .to_ascii_lowercase();

    // Revalidate the deserialized settings at the worker boundary, before any
    // in-process node or bridge listener starts. CLI --stratum alone is not authoritative.
    // The child worker must independently enforce isolation for every
    // E2E-feature executable; the parent is not a security boundary.
    if cfg!(feature = "e2e-test")
        || std::env::var("KGW_E2E_REQUIRE_LOOPBACK_BRIDGE")
            .ok()
            .as_deref()
            == Some("1")
    {
        let cpu_only = matches!(network, "testnet10" | "testnet13" | "testnet14");
        if cpu_only {
            // CPU-only bridge networks have no Stratum worker. The compatibility
            // --stratum argument is not an active listener for these networks;
            // do not apply the ASIC-only validation at the child boundary.
            if !effective_bridge_settings.instances.is_empty() {
                return Err("bridge worker loopback policy rejected: CPU-only network must not contain Stratum instances".to_string());
            }
        } else {
            kaspa_gateway_rk_bridge::validate_isolated_bridge_worker_listeners_v1(
                &effective_bridge_settings,
                stratum,
            )
            .map_err(|error| format!("bridge worker loopback policy rejected: {error}"))?;
        }
    } else if network == "mainnet" {
        // Worker independently refuses unexpected public/LAN bindings even if
        // parent preflight was bypassed; no generic wildcard listener in release.
        kaspa_gateway_rk_bridge::validate_bridge_live_exposure_v1(
            &effective_bridge_settings,
            stratum,
            crate::kgw_single_asic_canary::approved_mainnet_single_asic_bind_v1(stratum),
        )
        .map_err(|e| format!("bridge worker production exposure rejected: {e}"))?;
    }

    let bridge_cpu_miner_enabled = args.iter().any(|arg| arg == "--internal-cpu-miner");
    let bridge_miner_backend = kgw_self_worker_arg_value(args, "--internal-miner-backend");
    let bridge_cpu_miner_address = kgw_self_worker_arg_value(args, "--internal-cpu-miner-address");
    let bridge_cpu_miner_threads = kgw_self_worker_arg_value(args, "--internal-cpu-miner-threads")
        .and_then(|value| value.trim().parse::<u16>().ok())
        .filter(|value| *value > 0);
    let bridge_cpu_miner_throttle_ms =
        kgw_self_worker_arg_value(args, "--internal-cpu-miner-throttle-ms")
            .and_then(|value| value.trim().parse::<u64>().ok())
            .filter(|value| *value > 0);
    let bridge_cpu_miner_template_poll_ms =
        kgw_self_worker_arg_value(args, "--internal-cpu-miner-template-poll-ms")
            .and_then(|value| value.trim().parse::<u64>().ok())
            .filter(|value| *value > 0);

    let is_inprocess = matches!(
        bridge_node_mode.as_str(),
        "inprocess" | "inproc" | "official-inprocess-node" | "inprocess-node"
    );

    let independent_epoch=kgw_self_worker_arg_value(args,"--independent-miner-epoch")
        .map(|s| s.parse::<u64>().ok().filter(|v|*v>0).ok_or("invalid independent bridge epoch"))
        .transpose()?;
    if independent_epoch.is_some() && (network!="testnet10" || is_inprocess || bridge_cpu_miner_enabled || !cfg!(all(windows,feature="official-kaspa-runtime-mainline",feature="rkstratum_cpu_miner"))) {
        return Err("Independent control is restricted to explicit external Testnet10 bridge; no legacy miner".into());
    }
    #[cfg(all(windows, feature = "tn13-native"))]
    let run_tn13 = |node: Option<&kaspa_gateway_rk_node::NodeSettings>| {
        if node.is_none() && effective_bridge_settings.global.kaspa_rpc_endpoint != rpc {
            return Err("TN13 effective bridge RPC mismatch".to_string());
        }
        let miner = kaspa_gateway_rk_bridge::BridgeInternalCpuMinerSettings {
            enabled: bridge_cpu_miner_enabled, backend: bridge_miner_backend.clone(),
            address: bridge_cpu_miner_address.clone(), threads: bridge_cpu_miner_threads,
            throttle_ms: bridge_cpu_miner_throttle_ms, template_poll_ms: bridge_cpu_miner_template_poll_ms,
        };
        return tn13_worker::run(KgwSupervisedStopContextV1 {
            stop_request_path: stop_request_path.ok_or("missing stop request path")?,
            stop_outcome_path: stop_outcome_path.ok_or("missing stop outcome path")?,
            role: "bridge", network, node_mode: bridge_node_mode.as_str(), parent_identity,
        }, startup_control_path, serde_json::to_vec(&(node, Some((&effective_bridge_settings, miner)))).map_err(|e| e.to_string())?);
    };
    #[cfg(all(windows, feature = "tn13-native"))]
    if network == "testnet13" && !is_inprocess { return run_tn13(None); }
    let mut inprocess_node_runtime: Option<kaspa_gateway_rk_node::KgwRealOwnerRuntime> = None;
    let mut bridge_rpc = rpc.to_string();

    if is_inprocess {
        let mut settings = kaspa_gateway_rk_node::NodeSettings::from_strings(
            network.to_string(),
            "integrated-inproc".to_string(),
            "disable".to_string(),
        )
        .map_err(|error| error.to_string())?;

        settings
            .apply_effective_node_settings(effective_node_settings.ok_or_else(|| {
                "effective Node settings are missing for Bridge in-process mode".to_string()
            })?)
            .map_err(|error| error.to_string())?;
        settings.app_dir_name = appdir.to_string();
        if settings.rpc_endpoint != rpc
            || settings.p2p_listen.as_deref() != p2p_listen
            || settings.enable_utxo_index != args.iter().any(|arg| arg == "--utxoindex")
            || settings.archival != args.iter().any(|arg| arg == "--archival")
        {
            return Err(
                "Bridge effective Node settings do not match worker-owned compatibility arguments"
                    .to_string(),
            );
        }

        #[cfg(windows)]
        integrated_runtime_commands::kgw_verify_existing_child_v49(&settings,true)?;
        #[cfg(all(windows, feature = "tn13-native"))]
        if network == "testnet13" { return run_tn13(Some(&settings)); }
        let runtime = kaspa_gateway_rk_node::KgwRealOwnerRuntime::new();
        let status = runtime
            .start_node_owner_session(&settings)
            .map_err(|error| error.to_string())?;

        if !status.official_core_running {
            return Err(format!(
                "official core did not start for bridge;network={};policy={};message={}",
                settings.network.as_str(),
                status.start_policy.as_str(),
                status.last_message
            ));
        }

        bridge_rpc = settings.rpc_endpoint.clone();
        inprocess_node_runtime = Some(runtime);
    }

    let _ = (stratum, args);
    let bridge_network = kaspa_gateway_rk_bridge::BridgeRuntimeNetwork::parse(network)
        .map_err(|error| error.to_string())?;
    let bridge_mode = if is_inprocess {
        kaspa_gateway_rk_bridge::BridgeRuntimeMode::OfficialInProcessNode
    } else {
        kaspa_gateway_rk_bridge::BridgeRuntimeMode::OfficialExternalNode
    };
    let configured_rpc = effective_bridge_settings.global.kaspa_rpc_endpoint.clone();
    if !is_inprocess && configured_rpc != rpc {
        return Err(format!(
            "effective Bridge RPC does not match worker-owned compatibility argument;effective={configured_rpc};worker={rpc}"
        ));
    }
    let events = effective_bridge_settings
        .into_service_events(
            bridge_network,
            bridge_mode,
            kaspa_gateway_rk_bridge::BridgeInternalCpuMinerSettings {
                enabled: bridge_cpu_miner_enabled,
                backend: bridge_miner_backend,
                address: bridge_cpu_miner_address,
                threads: bridge_cpu_miner_threads,
                throttle_ms: bridge_cpu_miner_throttle_ms,
                template_poll_ms: bridge_cpu_miner_template_poll_ms,
            },
            is_inprocess.then_some(bridge_rpc.as_str()),
        )
        .map_err(|error| error.to_string())?;

    let (handles, readiness) = if let Some(epoch)=independent_epoch {
        #[cfg(all(windows,feature="official-kaspa-runtime-mainline",feature="rkstratum_cpu_miner"))]
        {
            use kaspa_gateway_rk_bridge::independent_miner_session::{OwnerScope,Network};
            if events.len()!=1 {return Err("Independent bridge requires exactly one owner event".into());}
            let mut file=kaspa_gateway_rk_bridge::independent_miner_winpipe::connect_child(parent_identity.pid,epoch,std::time::Duration::from_secs(5)).map_err(|e|format!("authenticated parent control pipe: {e}"))?;
            let mut reader=std::io::BufReader::new(file.try_clone().map_err(|e|e.to_string())?);
            let scope=OwnerScope{network:Network::Testnet10,worker_pid:std::process::id(),bridge_epoch:epoch};
            let hardware=crate::integrated_runtime_commands::kgw_worker_observed_hardware_v3();
            let (handle,ready,operator,observation)=kaspa_gateway_rk_bridge::start_controlled_testnet10_bridge_owner_v1(events.into_iter().next().ok_or("missing owner event")?,scope,&hardware).map_err(|e|e.to_string())?;
            if let Err(e)=std::thread::Builder::new().name("kgw-independent-control".into()).spawn(move||{
                // The protocol owns/disarms the real native mailbox on every exit.
                let _=kaspa_gateway_rk_bridge::independent_miner_pipe::serve_with_status(operator,&mut reader,&mut file,|seq|kaspa_gateway_rk_bridge::read_native_observation_v1(&observation,seq));
            }) {let _=handle.join();return Err(format!("control reader start failed: {e}"));}
            (vec![handle],vec![ready])
        }
        #[cfg(not(all(windows,feature="official-kaspa-runtime-mainline",feature="rkstratum_cpu_miner")))]
        {let _=epoch;return Err("independent bridge not compiled".into());}
    } else {
        kaspa_gateway_rk_bridge::start_official_bridge_owners_ready_v1(events).map_err(|error| error.to_string())?
    };
    let listener_count: usize = readiness
        .iter()
        .map(kaspa_gateway_rk_bridge::BridgeStartupReadiness::listener_count)
        .sum();
    let readiness_evidence = readiness
        .iter()
        .map(kaspa_gateway_rk_bridge::BridgeStartupReadiness::to_attestation)
        .collect::<Vec<_>>();

    let readiness = format!(
        "node_attachment=ready;listener_count={};listeners_ready={};{}",
        listener_count,
        listener_count,
        readiness_evidence.join("|")
    );
    kgw_write_startup_control_v1(
        startup_control_path,
        "bridge",
        network,
        "READY",
        Some(&readiness),
        None,
    )?;

    let stop_request_path =
        stop_request_path.ok_or_else(|| "stop request path is missing or invalid".to_string())?;
    let stop_outcome_path =
        stop_outcome_path.ok_or_else(|| "stop outcome path is missing or invalid".to_string())?;
    let observation = kaspa_gateway_rk_bridge::observation::start_runtime_observer(
        bridge_network,
        "bridge",
        &bridge_rpc,
    )?;
    let shutdown_network = network.to_string();
    let monitor_network = shutdown_network.clone();
    let monitor_node_runtime = inprocess_node_runtime.clone();
    let shared_handles = std::sync::Arc::new(std::sync::Mutex::new(Some(handles)));
    let monitor_handles = std::sync::Arc::clone(&shared_handles);
    let shutdown_handles = std::sync::Arc::clone(&shared_handles);
    let stop_node_mode = bridge_node_mode.clone();
    Ok(kgw_execute_supervised_stop_request_v1(
        KgwSupervisedStopContextV1 {
            stop_request_path,
            stop_outcome_path,
            role: "bridge",
            network,
            node_mode: stop_node_mode.as_str(),
            parent_identity,
        },
        move || {
            if let Some(runtime) = monitor_node_runtime.as_ref() {
                let parsed = kaspa_gateway_rk_node::KgwNetwork::parse(&monitor_network)
                    .map_err(|error| error.to_string())?;
                if let Some(error) = runtime
                    .terminal_failure(parsed)
                    .map_err(|error| error.to_string())?
                {
                    return Ok(Some(format!("component=owned-node;{error}")));
                }
            }
            let handles = monitor_handles
                .lock()
                .map_err(|_| "bridge supervision handle lock failed".to_string())?;
            for (index, handle) in handles.iter().flatten().enumerate() {
                if handle.is_finished() {
                    return Ok(Some(format!(
                        "component=bridge-listener-{index};owner thread terminated"
                    )));
                }
            }
            Ok(None)
        },
        move || {
            let observer_outcome = observation.stop_and_join();
            let owner_outcome = (|| {
                let listener_count = readiness_evidence.len();
                let handles = shutdown_handles
                    .lock()
                    .map_err(|_| {
                        KgwOfficialShutdownFailureV1::not_proven("bridge shutdown handle lock failed")
                    })?
                    .take()
                    .ok_or_else(|| {
                        KgwOfficialShutdownFailureV1::not_proven(
                            "bridge shutdown handles were already consumed",
                        )
                    })?;
                let mut components = handles
                    .into_iter()
                    .enumerate()
                    .map(|(index, handle)| {
                        let listener_network = shutdown_network.clone();
                        KgwOwnedShutdownComponentV1 {
                            name: format!("bridge-listener-{index}"),
                            shutdown: Box::new(move || match handle.join() {
                                Ok(()) => Ok(format!("bridge_listener_joined={index}")),
                                Err(panic) => Err(KgwOfficialShutdownFailureV1::terminal(format!(
                                    "bridge owner join panicked;network={listener_network};panic={}",
                                    kgw_panic_payload_message_v1(panic.as_ref())
                                ))),
                            }),
                        }
                    })
                    .collect::<Vec<_>>();

                if let Some(runtime) = inprocess_node_runtime {
                    let parsed_network = kaspa_gateway_rk_node::KgwNetwork::parse(&shutdown_network);
                    components.push(KgwOwnedShutdownComponentV1 {
                        name: "owned-node".to_string(),
                        shutdown: Box::new(move || match parsed_network {
                            Ok(parsed_network) => match runtime.stop_network(parsed_network) {
                                Ok(status) => Ok(format!(
                                    "owned_node_stopped_after_bridge=true;{}",
                                    status.last_message
                                )),
                                Err(
                                    error @ kaspa_gateway_rk_node::KgwRealOwnerError::ShutdownFailed(_),
                                ) => Err(KgwOfficialShutdownFailureV1::terminal(error.to_string())),
                                Err(error) => {
                                    Err(KgwOfficialShutdownFailureV1::not_proven(error.to_string()))
                                }
                            },
                            Err(error) => {
                                Err(KgwOfficialShutdownFailureV1::not_proven(error.to_string()))
                            }
                        }),
                    });
                }

                let evidence = kgw_shutdown_all_owned_components_v1(components)?;
                let mut summary = format!(
                    "bridge_listeners_joined={listener_count};listener_count={listener_count};node_mode={bridge_node_mode}"
                );
                if is_inprocess {
                    summary.push_str(";owned_node_stopped_after_bridge=true");
                } else {
                    summary.push_str(";independent_node_untouched=true");
                }
                if !evidence.is_empty() {
                    summary.push(';');
                    summary.push_str(&evidence.join(" | "));
                }
                Ok(summary)
            })();
            kgw_merge_observer_shutdown_v1(observer_outcome, owner_outcome)
        },
    ))
}

fn kgw_panic_payload_message_v1(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_string()
    } else {
        "non-string panic payload".to_string()
    }
}

#[cfg(test)]
mod kgw_graceful_stop_failure_path_tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    #[test]
    fn observer_failure_preserves_owner_shutdown_terminality() {
        let normal = kgw_merge_observer_shutdown_v1(Ok(()), Ok("joined".into())).unwrap();
        assert_eq!(normal, "joined");
        let joined = kgw_merge_observer_shutdown_v1(Err("observer panicked".into()), Ok("joined".into())).unwrap_err();
        assert_eq!(joined.terminality, KgwOwnedRuntimeTerminalityV1::ProvenTerminal);
        assert!(joined.error.contains("component=runtime-observer;observer panicked"));
        let not_proven = kgw_merge_observer_shutdown_v1(
            Err("observer panicked".into()),
            Err(KgwOfficialShutdownFailureV1::not_proven("owner shutdown uncertain")),
        ).unwrap_err();
        assert_eq!(not_proven.terminality, KgwOwnedRuntimeTerminalityV1::NotProven);
        assert!(not_proven.error.contains("observer panicked"));
        assert!(not_proven.error.contains("owner shutdown uncertain"));
        let terminal = kgw_merge_observer_shutdown_v1(
            Ok(()), Err(KgwOfficialShutdownFailureV1::terminal("owner failed"))
        ).unwrap_err();
        assert_eq!(terminal.error, "owner failed");
    }

    fn stop_control_path(suffix: &str) -> std::path::PathBuf {
        static SEQUENCE: AtomicUsize = AtomicUsize::new(1);
        std::env::temp_dir()
            .join("KaspaGateway")
            .join("stop-control")
            .join(format!(
                "failure-path-unit-{}-{}-{suffix}.json",
                std::process::id(),
                SEQUENCE.fetch_add(1, Ordering::SeqCst)
            ))
    }

    fn write_matching_stop_request(path: &std::path::Path, role: &str, network: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(
            path,
            serde_json::json!({
                "version": 1,
                "command": "STOP",
                "runtimeRole": role,
                "network": network,
                "workerPid": std::process::id(),
            })
            .to_string(),
        )
        .unwrap();
    }

    #[test]
    fn child_shutdown_budget_timeout_publishes_nonterminal_failed_and_requires_parent_force() {
        let request_path = stop_control_path("request");
        let outcome_path = stop_control_path("outcome");
        write_matching_stop_request(&request_path, "node", "mainnet");
        let parent_identity =
            crate::integrated_runtime_commands::kgw_process_identity_for_worker_v1(
                std::process::id(),
            )
            .unwrap();

        let outcome = kgw_execute_stop_request_with_budget_v1(
            &request_path,
            &outcome_path,
            "node",
            "mainnet",
            &parent_identity,
            Some(std::time::Duration::from_millis(5)),
            || {
                std::thread::sleep(std::time::Duration::from_millis(100));
                Ok("late terminal result".to_string())
            },
        );

        assert_eq!(
            kgw_post_ready_stop_action_v1(&outcome),
            KgwPostReadyStopActionV1::HoldForParentForce
        );
        let message: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&outcome_path).unwrap()).unwrap();
        assert_eq!(message["outcome"], "FAILED");
        assert_eq!(message["allOwnedComponentsTerminal"], false);
        assert!(
            message["error"]
                .as_str()
                .unwrap()
                .contains("official shutdown exceeded child budget")
        );

        let _ = std::fs::remove_file(request_path);
        let _ = std::fs::remove_file(outcome_path);
    }

    #[test]
    fn terminal_failed_after_ready_can_exit_without_parent_force() {
        let failure = KgwPostReadyStopOutcomeV1::Failed(KgwOfficialShutdownFailureV1::terminal(
            "joined owner reported failure",
        ));
        assert_eq!(
            kgw_post_ready_stop_action_v1(&failure),
            KgwPostReadyStopActionV1::ExitFailure
        );
    }

    #[test]
    fn unpublished_terminal_failure_cannot_bypass_parent_force() {
        let outcome_path = stop_control_path("missing-parent/outcome");
        let outcome = kgw_publish_stop_failure_v1(
            &outcome_path,
            "node",
            "mainnet",
            KgwOfficialShutdownFailureV1::terminal("joined owner reported failure"),
        );
        assert_eq!(
            kgw_post_ready_stop_action_v1(&outcome),
            KgwPostReadyStopActionV1::HoldForParentForce
        );
    }

    #[test]
    fn nonterminal_runtime_failure_exits_outer_worker_to_end_false_running() {
        let outcome =
            KgwPostReadyStopOutcomeV1::RuntimeFailed(KgwOfficialShutdownFailureV1::not_proven(
                "runtime owner failed and cleanup terminality is unknown",
            ));
        assert_eq!(
            kgw_post_ready_stop_action_v1(&outcome),
            KgwPostReadyStopActionV1::ExitFailure
        );
    }

    #[test]
    fn supervised_runtime_failure_publishes_typed_terminal_outcome() {
        let request_path = stop_control_path("runtime-failure-request");
        let outcome_path = stop_control_path("runtime-failure-outcome");
        std::fs::create_dir_all(outcome_path.parent().unwrap()).unwrap();
        let parent_identity =
            crate::integrated_runtime_commands::kgw_process_identity_for_worker_v1(
                std::process::id(),
            )
            .unwrap();

        let outcome = kgw_execute_supervised_stop_request_v1(
            KgwSupervisedStopContextV1 {
                stop_request_path: &request_path,
                stop_outcome_path: &outcome_path,
                role: "node",
                network: "mainnet",
                node_mode: "integrated-inproc",
                parent_identity: &parent_identity,
            },
            || Ok(Some("official core fixture exited".to_string())),
            || Ok("remaining owned components joined".to_string()),
        );

        assert_eq!(
            kgw_post_ready_stop_action_v1(&outcome),
            KgwPostReadyStopActionV1::ExitFailure
        );
        let message: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&outcome_path).unwrap()).unwrap();
        assert_eq!(message["outcome"], "FAILED");
        assert_eq!(message["allOwnedComponentsTerminal"], true);
        let error = message["error"].as_str().unwrap();
        assert!(error.contains("official core fixture exited"));
        assert!(error.contains("remaining owned components joined"));

        let _ = std::fs::remove_file(request_path);
        let _ = std::fs::remove_file(outcome_path);
    }

    #[test]
    fn supervised_normal_stop_keeps_graceful_attestation_contract() {
        let request_path = stop_control_path("supervised-stop-request");
        let outcome_path = stop_control_path("supervised-stop-outcome");
        write_matching_stop_request(&request_path, "node", "mainnet");
        let parent_identity =
            crate::integrated_runtime_commands::kgw_process_identity_for_worker_v1(
                std::process::id(),
            )
            .unwrap();

        let outcome = kgw_execute_supervised_stop_request_v1(
            KgwSupervisedStopContextV1 {
                stop_request_path: &request_path,
                stop_outcome_path: &outcome_path,
                role: "node",
                network: "mainnet",
                node_mode: "integrated-inproc",
                parent_identity: &parent_identity,
            },
            || Ok(None),
            || Ok("official node shutdown joined".to_string()),
        );

        assert_eq!(
            kgw_post_ready_stop_action_v1(&outcome),
            KgwPostReadyStopActionV1::Return
        );
        let message: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&outcome_path).unwrap()).unwrap();
        assert_eq!(message["outcome"], "STOPPED");
        assert_eq!(message["allOwnedComponentsTerminal"], true);
        assert_eq!(message["evidence"], "official node shutdown joined");

        let _ = std::fs::remove_file(request_path);
        let _ = std::fs::remove_file(outcome_path);
    }

    #[test]
    fn bridge_cleanup_attempts_owned_node_after_listener_failure() {
        let listener_attempted = Arc::new(AtomicBool::new(false));
        let node_attempted = Arc::new(AtomicBool::new(false));
        let listener_for_shutdown = Arc::clone(&listener_attempted);
        let node_for_shutdown = Arc::clone(&node_attempted);

        let result = kgw_shutdown_all_owned_components_v1(vec![
            KgwOwnedShutdownComponentV1 {
                name: "bridge-listener-0".to_string(),
                shutdown: Box::new(move || {
                    listener_for_shutdown.store(true, Ordering::SeqCst);
                    Err(KgwOfficialShutdownFailureV1::terminal(
                        "listener join panicked",
                    ))
                }),
            },
            KgwOwnedShutdownComponentV1 {
                name: "owned-node".to_string(),
                shutdown: Box::new(move || {
                    node_for_shutdown.store(true, Ordering::SeqCst);
                    Ok("owned node joined".to_string())
                }),
            },
        ])
        .unwrap_err();

        assert!(listener_attempted.load(Ordering::SeqCst));
        assert!(node_attempted.load(Ordering::SeqCst));
        assert_eq!(
            result.terminality,
            KgwOwnedRuntimeTerminalityV1::ProvenTerminal
        );
        assert!(result.error.contains("listener join panicked"));
    }

    #[test]
    fn bridge_cleanup_nonterminal_component_requires_parent_force_after_attempting_node() {
        let node_attempted = Arc::new(AtomicBool::new(false));
        let node_for_shutdown = Arc::clone(&node_attempted);
        let result = kgw_shutdown_all_owned_components_v1(vec![
            KgwOwnedShutdownComponentV1 {
                name: "bridge-listener-0".to_string(),
                shutdown: Box::new(|| {
                    Err(KgwOfficialShutdownFailureV1::not_proven(
                        "listener terminality unknown",
                    ))
                }),
            },
            KgwOwnedShutdownComponentV1 {
                name: "owned-node".to_string(),
                shutdown: Box::new(move || {
                    node_for_shutdown.store(true, Ordering::SeqCst);
                    Ok("owned node joined".to_string())
                }),
            },
        ])
        .unwrap_err();

        assert!(node_attempted.load(Ordering::SeqCst));
        let outcome = KgwPostReadyStopOutcomeV1::Failed(result);
        assert_eq!(
            kgw_post_ready_stop_action_v1(&outcome),
            KgwPostReadyStopActionV1::HoldForParentForce
        );
    }
}
