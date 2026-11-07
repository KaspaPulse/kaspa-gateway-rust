use crate::e2e_native_webdriver::{NativeWebDriverHarness, WebDriverSession};
use serde::Serialize;
use serde_json::{Value, json};
use std::fs;
use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const NODE_RECOVERY_RUNS: usize = 4;
const BRIDGE_RUNS: usize = 10;
const APP_RELAUNCH_RUNS: usize = 10;
const TAB_SWITCHES: usize = 100;

const NODE_START_STOP_MIN: usize = 20;
const NODE_RESTART_MIN: usize = 10;
const BRIDGE_START_STOP_MIN: usize = 20;
const BRIDGE_RECONNECT_MIN: usize = 10;
const APP_RELAUNCH_MIN: usize = 10;

#[derive(Debug)]
struct Args {
    app_binary: PathBuf,
    output_directory: PathBuf,
    webdriver_port_base: u16,
    startup_timeout_seconds: u64,
    resume_evidence: Vec<PathBuf>,
}

#[derive(Debug, Serialize)]
struct StressReport {
    schema_version: u32,
    passed: bool,
    app_binary: PathBuf,
    node_start_stop_cycles: usize,
    node_restart_cycles: usize,
    bridge_start_stop_cycles: usize,
    bridge_reconnect_cycles: usize,
    app_relaunch_cycles: usize,
    tab_switches: usize,
    node_runs: Vec<Value>,
    bridge_runs: Vec<Value>,
    app_relaunch_runs: Vec<Value>,
    tab_switch_report: Value,
    reused_evidence: Vec<Value>,
}

pub(crate) fn run_cli(
    args: &mut impl Iterator<Item = String>,
    root: &Path,
) -> Result<String, String> {
    let args = parse_args(args)?;
    fs::create_dir_all(&args.output_directory).map_err(|error| {
        format!(
            "lifecycle-stress: create {}: {error}",
            args.output_directory.display()
        )
    })?;

    let mut reused_evidence = Vec::new();
    let mut node_runs = Vec::with_capacity(NODE_RECOVERY_RUNS);
    for index in 0..NODE_RECOVERY_RUNS {
        let output = args
            .output_directory
            .join(format!("node-recovery-{index:02}"));
        if let Some((value, source)) = resume_verified_result(
            &args,
            "node recovery",
            index,
            "node-recovery",
            "lifecycle-recovery-result.json",
        )? {
            node_runs.push(value);
            reused_evidence.push(source);
            continue;
        }
        let port = checked_available_port(args.webdriver_port_base, index, 1)?;
        let mut inner = common_args(&args, &output, port);
        inner.extend(["--network".to_owned(), "all".to_owned()]);
        let rendered = crate::e2e_lifecycle_recovery::run_cli(&mut inner.into_iter(), root)
            .map_err(|error| format!("lifecycle-stress: node recovery run {index}: {error}"))?;
        node_runs.push(parse_passed_json(&rendered, "node recovery", index)?);
    }

    let bridge_base = checked_port(args.webdriver_port_base, 20)?;
    let mut bridge_runs = Vec::with_capacity(BRIDGE_RUNS);
    for index in 0..BRIDGE_RUNS {
        let output = args.output_directory.join(format!("bridge-{index:02}"));
        if let Some((value, source)) = resume_verified_result(
            &args,
            "bridge",
            index,
            "bridge",
            "bridge-inprocess-result.json",
        )? {
            bridge_runs.push(value);
            reused_evidence.push(source);
            continue;
        }
        let port = checked_available_port(bridge_base, index, 1)?;
        let mut inner = common_args(&args, &output, port);
        inner.extend(["--network".to_owned(), "all".to_owned()]);
        let rendered = crate::e2e_bridge_inprocess::run_cli(&mut inner.into_iter(), root)
            .map_err(|error| format!("lifecycle-stress: bridge run {index}: {error}"))?;
        bridge_runs.push(parse_passed_json(&rendered, "bridge", index)?);
    }

    let relaunch_base = checked_port(args.webdriver_port_base, 40)?;
    let mut app_relaunch_runs = Vec::with_capacity(APP_RELAUNCH_RUNS);
    for index in 0..APP_RELAUNCH_RUNS {
        let output = args
            .output_directory
            .join(format!("app-relaunch-{index:02}"));
        if let Some((value, source)) = resume_verified_relaunch_result(&args, index)? {
            app_relaunch_runs.push(value);
            reused_evidence.push(source);
            continue;
        }
        let port = checked_available_port(relaunch_base, index * 2, 2)?;
        let inner = common_args(&args, &output, port);
        let rendered = crate::e2e_app_close_relaunch::run_cli(&mut inner.into_iter(), root)
            .map_err(|error| format!("lifecycle-stress: app relaunch run {index}: {error}"))?;
        app_relaunch_runs.push(parse_passed_json(&rendered, "app relaunch", index)?);
    }

    let tab_port = checked_available_port(args.webdriver_port_base, 70, 1)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("lifecycle-stress: create tab runtime: {error}"))?;
    let tab_switch_report = runtime.block_on(tab_switch_stress(
        root,
        &args.app_binary,
        tab_port,
        args.startup_timeout_seconds,
    ))?;

    // Each node recovery run exercises three exact node starts per network:
    // initial start, normal restart, and crash recovery. With both networks this
    // is six complete lifecycle terminations per run and four restart/recovery
    // transitions per run.
    let node_start_stop_cycles = NODE_RECOVERY_RUNS * 6;
    let node_restart_cycles = NODE_RECOVERY_RUNS * 4;

    // Each bridge run covers one complete in-process bridge start/stop per
    // Mainnet and Testnet10. All runs after the first are reconnect cycles.
    let bridge_start_stop_cycles = BRIDGE_RUNS * 2;
    let bridge_reconnect_cycles = BRIDGE_RUNS.saturating_sub(1) * 2;
    let app_relaunch_cycles = APP_RELAUNCH_RUNS;

    let passed = node_start_stop_cycles >= NODE_START_STOP_MIN
        && node_restart_cycles >= NODE_RESTART_MIN
        && bridge_start_stop_cycles >= BRIDGE_START_STOP_MIN
        && bridge_reconnect_cycles >= BRIDGE_RECONNECT_MIN
        && app_relaunch_cycles >= APP_RELAUNCH_MIN
        && tab_switch_report
            .get("switches")
            .and_then(Value::as_u64)
            .is_some_and(|value| value >= TAB_SWITCHES as u64);

    let report = StressReport {
        schema_version: 1,
        passed,
        app_binary: args.app_binary,
        node_start_stop_cycles,
        node_restart_cycles,
        bridge_start_stop_cycles,
        bridge_reconnect_cycles,
        app_relaunch_cycles,
        tab_switches: TAB_SWITCHES,
        node_runs,
        bridge_runs,
        app_relaunch_runs,
        tab_switch_report,
        reused_evidence,
    };
    write_json(
        &args.output_directory.join("lifecycle-stress-result.json"),
        &report,
    )?;
    let rendered = serde_json::to_string_pretty(&report)
        .map_err(|error| format!("lifecycle-stress: serialize result: {error}"))?;
    if passed {
        Ok(rendered)
    } else {
        Err(format!("LIFECYCLE_STRESS=FAIL\n{rendered}"))
    }
}

fn parse_args(args: &mut impl Iterator<Item = String>) -> Result<Args, String> {
    let mut app_binary = None;
    let mut output_directory = None;
    let mut webdriver_port_base = 4600_u16;
    let mut startup_timeout_seconds = 120_u64;
    let mut resume_evidence = Vec::new();
    while let Some(flag) = args.next() {
        let value = args
            .next()
            .ok_or_else(|| format!("lifecycle-stress: {flag} requires a value"))?;
        match flag.as_str() {
            "--app-binary" => app_binary = Some(PathBuf::from(value)),
            "--output-directory" => output_directory = Some(PathBuf::from(value)),
            "--resume-evidence" => resume_evidence.push(PathBuf::from(value)),
            "--port-base" => {
                webdriver_port_base = value
                    .parse::<u16>()
                    .ok()
                    .filter(|value| (1024..=65000).contains(value))
                    .ok_or_else(|| format!("lifecycle-stress: invalid port base {value}"))?;
            }
            "--startup-timeout-seconds" => {
                startup_timeout_seconds = value
                    .parse::<u64>()
                    .ok()
                    .filter(|value| *value > 0 && *value <= 300)
                    .ok_or_else(|| format!("lifecycle-stress: invalid startup timeout {value}"))?;
            }
            _ => return Err(format!("lifecycle-stress: unknown argument {flag}")),
        }
    }
    Ok(Args {
        app_binary: app_binary
            .ok_or_else(|| "lifecycle-stress: --app-binary is required".to_owned())?,
        output_directory: output_directory
            .ok_or_else(|| "lifecycle-stress: --output-directory is required".to_owned())?,
        webdriver_port_base,
        startup_timeout_seconds,
        resume_evidence,
    })
}

fn resume_verified_result(
    args: &Args,
    label: &str,
    index: usize,
    directory_prefix: &str,
    result_name: &str,
) -> Result<Option<(Value, Value)>, String> {
    for root in &args.resume_evidence {
        let source_dir = root.join(format!("{directory_prefix}-{index:02}"));
        let receipt_path = source_dir.join(result_name);
        if !receipt_path.exists() {
            continue;
        }
        if !receipt_path.is_file() {
            return Err(format!(
                "lifecycle-stress: resume receipt is not a file: {}",
                receipt_path.display()
            ));
        }
        let raw = fs::read_to_string(&receipt_path).map_err(|error| {
            format!(
                "lifecycle-stress: cannot read resume receipt {}: {error}",
                receipt_path.display()
            )
        })?;
        let value = parse_passed_json(&raw, label, index)?;
        let exact_app = args.app_binary.to_string_lossy();
        if value.get("appBinary").and_then(Value::as_str) != Some(exact_app.as_ref()) {
            return Err(format!(
                "lifecycle-stress: resume {label} run {index} application identity mismatch: {}",
                receipt_path.display()
            ));
        }
        let cases = value
            .get("cases")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                format!("lifecycle-stress: resume {label} run {index} has no network cases")
            })?;
        if cases.len() != 2 {
            return Err(format!(
                "lifecycle-stress: resume {label} run {index} expected 2 network cases, got {}",
                cases.len()
            ));
        }
        for (case, network) in cases.iter().zip(["mainnet", "testnet10"]) {
            if case.get("passed").and_then(Value::as_bool) != Some(true)
                || case.get("network").and_then(Value::as_str) != Some(network)
            {
                return Err(format!(
                    "lifecycle-stress: resume {label} run {index} missing passed {network} case"
                ));
            }
            let shutdown = source_dir.join(format!("{network}-shutdown-all.json"));
            if !shutdown.is_file() {
                return Err(format!(
                    "lifecycle-stress: resume {label} run {index} missing shutdown proof {}",
                    shutdown.display()
                ));
            }
            if label == "node recovery" {
                for key in ["firstPid", "secondPid", "thirdPid"] {
                    if case
                        .get(key)
                        .and_then(Value::as_u64)
                        .filter(|v| *v > 0)
                        .is_none()
                    {
                        return Err(format!(
                            "lifecycle-stress: resume node run {index} {network} missing {key}"
                        ));
                    }
                }
            } else if case.get("start").is_none() || case.get("stop").is_none() {
                return Err(format!(
                    "lifecycle-stress: resume bridge run {index} {network} missing start/stop"
                ));
            }
        }
        let reused = json!({
            "label": label,
            "index": index,
            "result": receipt_path,
            "evidenceSource": root,
            "sameAppBinary": true,
            "networksPassed": ["mainnet", "testnet10"],
            "shutdownProofs": true,
        });
        return Ok(Some((value, reused)));
    }
    Ok(None)
}

// App relaunch has a distinct proof shape from node/bridge cases.
// Reuse only an identical candidate with both exact parent-exit proofs.
fn resume_verified_relaunch_result(
    args: &Args,
    index: usize,
) -> Result<Option<(Value, Value)>, String> {
    for root in &args.resume_evidence {
        let source_dir = root.join(format!("app-relaunch-{index:02}"));
        let receipt_path = source_dir.join("close-relaunch-result.json");
        if !receipt_path.exists() {
            continue;
        }
        let raw = fs::read_to_string(&receipt_path).map_err(|e| {
            format!(
                "lifecycle-stress: relaunch receipt {}: {e}",
                receipt_path.display()
            )
        })?;
        let value = parse_passed_json(&raw, "app relaunch", index)?;
        let exact_app = args.app_binary.to_string_lossy();
        if value.get("appBinary").and_then(Value::as_str) != Some(exact_app.as_ref()) {
            return Err(format!(
                "lifecycle-stress: relaunch {index} app identity mismatch"
            ));
        }
        let networks = value.get("networks").and_then(Value::as_array);
        if !networks.is_some_and(|xs| xs.len() == 2 && xs[0] == "mainnet" && xs[1] == "testnet10") {
            return Err(format!(
                "lifecycle-stress: relaunch {index} network proof mismatch"
            ));
        }
        let mut prior_identity: Option<(u64, i64)> = None;
        for (phase, key) in [
            ("before-close", "firstParent"),
            ("after-relaunch", "secondParent"),
        ] {
            let identity = value
                .get(key)
                .ok_or_else(|| format!("lifecycle-stress: relaunch {index} missing {key}"))?;
            let pid = identity
                .get("pid")
                .and_then(Value::as_u64)
                .filter(|v| *v > 0)
                .ok_or_else(|| format!("lifecycle-stress: relaunch {index} invalid {key}.pid"))?;
            let started = identity
                .get("start_time")
                .and_then(Value::as_i64)
                .filter(|v| *v > 0)
                .ok_or_else(|| {
                    format!("lifecycle-stress: relaunch {index} invalid {key}.start_time")
                })?;
            let exe = identity
                .get("executable")
                .and_then(Value::as_str)
                .filter(|v| !v.trim().is_empty())
                .ok_or_else(|| {
                    format!("lifecycle-stress: relaunch {index} missing {key}.executable")
                })?;
            let expected = exe.trim_start_matches(r"\\?\");
            if !expected.eq_ignore_ascii_case(exact_app.as_ref()) {
                return Err(format!(
                    "lifecycle-stress: relaunch {index} {key} executable mismatch"
                ));
            }
            if prior_identity == Some((pid, started)) {
                return Err(format!(
                    "lifecycle-stress: relaunch {index} reused same parent identity"
                ));
            }
            prior_identity = Some((pid, started));
            let exit_path = source_dir.join(phase).join("desktop-parent-exit.json");
            let exit: Value = serde_json::from_slice(&fs::read(&exit_path).map_err(|e| {
                format!("lifecycle-stress: relaunch {index} missing {phase} exit proof: {e}")
            })?)
            .map_err(|e| format!("lifecycle-stress: relaunch {index} bad exit JSON: {e}"))?;
            if exit.get("exact_identity_exited").and_then(Value::as_bool) != Some(true)
                || exit.get("process_id").and_then(Value::as_u64) != Some(pid)
                || exit.get("expected_start_time").and_then(Value::as_i64) != Some(started)
                || exit.get("expected_executable").and_then(Value::as_str) != Some(exe)
                || exit.get("pid_reused").and_then(Value::as_bool) != Some(false)
            {
                return Err(format!(
                    "lifecycle-stress: relaunch {index} {phase} exact-exit proof mismatch"
                ));
            }
            let close_path = source_dir.join(phase).join("close-window.json");
            let close: Value = serde_json::from_slice(&fs::read(&close_path).map_err(|e| {
                format!("lifecycle-stress: relaunch {index} missing {phase} close proof: {e}")
            })?)
            .map_err(|e| format!("lifecycle-stress: relaunch {index} bad close JSON: {e}"))?;
            if close.get("requested").and_then(Value::as_bool) != Some(true)
                || close.get("error") != Some(&Value::Null)
            {
                return Err(format!(
                    "lifecycle-stress: relaunch {index} {phase} window-close proof mismatch"
                ));
            }
        }
        return Ok(Some((
            value,
            json!({
                "label": "app relaunch",
                "index": index,
                "result": receipt_path,
                "evidenceSource": root,
                "sameAppBinary": true,
                "networksPassed": ["mainnet", "testnet10"],
                "bothExactParentExits": true,
            }),
        )));
    }
    Ok(None)
}

fn common_args(args: &Args, output: &Path, port: u16) -> Vec<String> {
    vec![
        "--app-binary".to_owned(),
        args.app_binary.to_string_lossy().into_owned(),
        "--output-directory".to_owned(),
        output.to_string_lossy().into_owned(),
        "--port".to_owned(),
        port.to_string(),
        "--window-label".to_owned(),
        "main".to_owned(),
        "--startup-timeout-seconds".to_owned(),
        args.startup_timeout_seconds.to_string(),
    ]
}

fn checked_port(base: u16, offset: usize) -> Result<u16, String> {
    let offset: u16 = offset
        .try_into()
        .map_err(|_| "lifecycle-stress: port offset overflow".to_owned())?;
    base.checked_add(offset)
        .filter(|port| *port <= 65534)
        .ok_or_else(|| "lifecycle-stress: WebDriver port range overflow".to_owned())
}

fn span_is_available(start: u16, width: u16) -> bool {
    if width == 0 {
        return false;
    }
    let Some(last) = start.checked_add(width.saturating_sub(1)) else {
        return false;
    };
    if last > 65534 {
        return false;
    }

    let mut listeners = Vec::with_capacity(width as usize);
    for offset in 0..width {
        let Some(port) = start.checked_add(offset) else {
            return false;
        };
        match TcpListener::bind((Ipv4Addr::LOCALHOST, port)) {
            Ok(listener) => listeners.push(listener),
            Err(_) => return false,
        }
    }
    true
}

fn checked_available_port(base: u16, offset: usize, width: u16) -> Result<u16, String> {
    let nominal = checked_port(base, offset)?;
    for delta in 0..=128_u16 {
        let Some(candidate) = nominal.checked_add(delta) else {
            break;
        };
        if span_is_available(candidate, width) {
            return Ok(candidate);
        }
    }
    Err(format!(
        "lifecycle-stress: no free WebDriver port span width={width} at/after {nominal}"
    ))
}

fn parse_passed_json(rendered: &str, label: &str, index: usize) -> Result<Value, String> {
    let value: Value = serde_json::from_str(rendered)
        .map_err(|error| format!("lifecycle-stress: {label} run {index} invalid JSON: {error}"))?;
    if value.get("passed").and_then(Value::as_bool) != Some(true) {
        return Err(format!(
            "lifecycle-stress: {label} run {index} did not report passed=true"
        ));
    }
    Ok(value)
}

async fn activate_top_tab(
    session: &WebDriverSession,
    test_id: &str,
    tab: &str,
) -> Result<(), String> {
    // The boot binding budget must not consume the post-click tab-switch budget.
    let bind_deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let state = session
            .execute_sync(
                r#"
const wanted = arguments[0];
const node = document.querySelector('[data-testid="' + wanted + '"]');
return {
  present: Boolean(node),
  bound: node?.getAttribute("data-kgw-bound") === "true",
  disabled: Boolean(node?.disabled || node?.getAttribute("aria-disabled") === "true"),
};
"#,
                vec![json!(test_id)],
            )
            .await?;
        let ready = state.get("present").and_then(Value::as_bool) == Some(true)
            && state.get("bound").and_then(Value::as_bool) == Some(true)
            && state.get("disabled").and_then(Value::as_bool) == Some(false);
        if ready {
            break;
        }
        if Instant::now() >= bind_deadline {
            return Err(format!(
                "lifecycle-stress: tab {test_id} did not become bound/enabled: {state}"
            ));
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    let opened = session
        .execute_async(
            r#"
const wanted = arguments[0];
const done = arguments[arguments.length - 1];
try {
  // Stress the actual bound UI click path, including explicit-navigation
  // generation, so a deferred saved Explorer tab cannot override this switch.
  const button = document.querySelector(`[data-testid="kgw-tab-${wanted}"]`);
  if (!button || button.getAttribute("data-kgw-bound") !== "true") {
    done({ ok: false, reason: "top-tab button missing or unbound" });
  } else if (button.disabled || button.getAttribute("aria-disabled") === "true") {
    done({ ok: false, reason: "top-tab button disabled" });
  } else {
    const displayOwner = window.kgwShellDisplayAndActiveTabOwnerR59C;
    if (typeof displayOwner?.resolveTabId !== "function") {
      throw new Error("Rust display owner unavailable");
    }
    const beforeResolve = displayOwner.resolveTabId(wanted, "e2e-check-visible");
    if (beforeResolve !== wanted) {
      const prefsApi = window.kgwShellDisplayPreferencesR71;
      const applyDirect = window.kgwShellApplyDisplayPreferencesDirectR73;
      if (typeof prefsApi?.read !== "function" || typeof applyDirect !== "function") {
        throw new Error("non-persisting Rust display API unavailable");
      }
      const prefs = prefsApi.read();
      const tabs = Array.isArray(prefs?.tabs) ? prefs.tabs : [];
      applyDirect({
        ...prefs,
        tabs: [...new Set([...tabs, "explorer", "kaspa-node", "kaspa-bridge", "settings"])],
      }, "e2e-test-only-visible-tabs-no-persist");
    }
    const afterResolve = displayOwner.resolveTabId(wanted, "e2e-confirm-visible");
    if (afterResolve !== wanted) {
      throw new Error("requested tab redirected by display owner: " + JSON.stringify({
        requested: wanted, beforeResolve, afterResolve,
        buttonHidden: Boolean(button.hidden),
        ariaHidden: button.getAttribute("aria-hidden"),
        displayVisible: button.dataset.kgwDisplayVisible || "",
      }));
    }
    button.click();
    done({ ok: true, action: "bound-top-tab-click", displayTarget: afterResolve });
  }
} catch (error) {
  done({ ok: false, reason: String(error?.message || error) });
}
"#,
            vec![json!(tab)],
        )
        .await?;
    if opened.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(format!(
            "lifecycle-stress: tab {test_id} open failed for {tab}: {}",
            opened
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
        ));
    }

    let render_deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let state = session
            .execute_sync(
                r#"
const expected = arguments[0];
const active = document.querySelector("[data-tab].active")?.getAttribute("data-tab") || "";
const panel = document.getElementById(expected);
const button = document.querySelector('[data-testid="kgw-tab-' + expected + '"]');
const displayOwner = window.kgwShellDisplayAndActiveTabOwnerR59C;
return {
  active,
  panelExists: Boolean(panel),
  panelRendered: Boolean(panel && String(panel.innerHTML || "").trim().length > 0),
  panelHidden: Boolean(panel?.hidden),
  panelAriaHidden: panel?.getAttribute("aria-hidden") || "",
  panelShellActive: panel?.dataset.kgwShellActive || "",
  hash: window.location.hash,
  documentReady: document.readyState,
  buttonBound: button?.getAttribute("data-kgw-bound") || "",
  buttonSelected: button?.getAttribute("aria-selected") || "",
  buttonHidden: Boolean(button?.hidden),
  buttonDisplayVisible: button?.dataset.kgwDisplayVisible || "",
  resolved: typeof displayOwner?.resolveTabId === "function"
    ? displayOwner.resolveTabId(expected, "e2e-readonly-diag") : "owner-missing",
  topButtons: Array.from(document.querySelectorAll("nav.kgw-tabs > [data-tab]"))
    .filter((b) => b.classList.contains("active") || b.getAttribute("aria-selected") === "true")
    .map((b) => ({tab: b.dataset.tab, active: b.classList.contains("active"), selected: b.getAttribute("aria-selected")})),
  recentLogs: typeof window.kgwGetBufferedLogs === "function"
    ? window.kgwGetBufferedLogs().slice(-12) : [],
};
"#,
                vec![json!(tab)],
            )
            .await?;
        let active = state.get("active").and_then(Value::as_str) == Some(tab);
        let rendered = state.get("panelRendered").and_then(Value::as_bool) == Some(true);
        if active && rendered {
            return Ok(());
        }
        if Instant::now() >= render_deadline {
            return Err(format!(
                "lifecycle-stress: tab {test_id} did not become active/rendered for {tab}: {state}"
            ));
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

async fn tab_switch_stress(
    root: &Path,
    app_binary: &Path,
    port: u16,
    startup_timeout_seconds: u64,
) -> Result<Value, String> {
    let mut harness = NativeWebDriverHarness::launch(
        root,
        app_binary,
        port,
        "main",
        Duration::from_secs(startup_timeout_seconds),
    )
    .await?;
    let result = async {
        let session = harness.session();
        for index in 0..TAB_SWITCHES {
            let (test_id, tab) = if index % 2 == 0 {
                ("kgw-tab-kaspa-node", "kaspa-node")
            } else {
                ("kgw-tab-kaspa-bridge", "kaspa-bridge")
            };
            activate_top_tab(session, test_id, tab)
                .await
                .map_err(|error| format!("lifecycle-stress: tab switch {index}: {error}"))?;
        }
        Ok(json!({"passed":true,"switches":TAB_SWITCHES}))
    }
    .await;
    let shutdown = harness.shutdown().await;
    match (result, shutdown) {
        (Ok(value), Ok(())) => Ok(value),
        (Err(error), Ok(())) => Err(error),
        (Ok(_), Err(error)) => Err(format!("lifecycle-stress: tab harness shutdown: {error}")),
        (Err(error), Err(shutdown_error)) => Err(format!(
            "{error}; lifecycle-stress tab harness shutdown also failed: {shutdown_error}"
        )),
    }
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("lifecycle-stress: create {}: {error}", parent.display()))?;
    }
    let bytes = serde_json::to_vec_pretty(value)
        .map_err(|error| format!("lifecycle-stress: serialize {}: {error}", path.display()))?;
    fs::write(path, bytes)
        .map_err(|error| format!("lifecycle-stress: write {}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frozen_counts_meet_release_contract() {
        let node_runs = std::hint::black_box(NODE_RECOVERY_RUNS);
        let bridge_runs = std::hint::black_box(BRIDGE_RUNS);
        let relaunch_runs = std::hint::black_box(APP_RELAUNCH_RUNS);
        let tab_switches = std::hint::black_box(TAB_SWITCHES);
        assert!(node_runs * 6 >= NODE_START_STOP_MIN);
        assert!(node_runs * 4 >= NODE_RESTART_MIN);
        assert!(bridge_runs * 2 >= BRIDGE_START_STOP_MIN);
        assert!(bridge_runs.saturating_sub(1) * 2 >= BRIDGE_RECONNECT_MIN);
        assert!(relaunch_runs >= APP_RELAUNCH_MIN);
        assert!(tab_switches >= 100);
    }

    #[test]
    fn parser_is_fail_closed() {
        let mut missing = Vec::<String>::new().into_iter();
        assert!(parse_args(&mut missing).is_err());

        let mut valid = vec![
            "--app-binary".to_owned(),
            "app.exe".to_owned(),
            "--output-directory".to_owned(),
            "out".to_owned(),
            "--port-base".to_owned(),
            "4600".to_owned(),
        ]
        .into_iter();
        let args = parse_args(&mut valid).expect("valid args");
        assert_eq!(args.webdriver_port_base, 4600);
    }

    #[test]
    fn port_allocator_skips_occupied_listener() {
        let (occupied, _listener) = (43000_u16..44000)
            .find_map(|port| {
                TcpListener::bind((Ipv4Addr::LOCALHOST, port))
                    .ok()
                    .map(|listener| (port, listener))
            })
            .expect("test requires one free loopback port");
        assert!(!span_is_available(occupied, 1));
        let selected = checked_available_port(occupied, 0, 1).expect("find replacement port");
        assert_ne!(selected, occupied);
        assert!(span_is_available(selected, 1));
    }

    #[test]
    fn port_allocator_reserves_relaunch_pair() {
        let (occupied, _listener) = (44000_u16..45000)
            .find_map(|port| {
                TcpListener::bind((Ipv4Addr::LOCALHOST, port))
                    .ok()
                    .map(|listener| (port, listener))
            })
            .expect("test requires one free loopback port");
        let selected = checked_available_port(occupied, 0, 2).expect("find replacement pair");
        assert_ne!(selected, occupied);
        assert!(span_is_available(selected, 2));
    }

    #[test]
    fn relaunch_resume_requires_exact_exits_and_same_candidate() {
        let dir = tempfile::tempdir().expect("temp directory");
        let source = dir.path().join("app-relaunch-00");
        fs::create_dir_all(&source).expect("create evidence directory");
        let app = PathBuf::from(r"C:\kgw-test\candidate.exe");
        let path = app.to_string_lossy().into_owned();
        let exact = format!(r"\\?\{path}");
        let args = Args {
            app_binary: app.clone(),
            output_directory: dir.path().join("output"),
            webdriver_port_base: 4600,
            startup_timeout_seconds: 120,
            resume_evidence: vec![dir.path().to_path_buf()],
        };
        let first = json!({"pid": 101, "start_time": 1001, "executable": exact});
        let second = json!({"pid": 102, "start_time": 1002, "executable": exact});
        let receipt = json!({
            "passed": true,
            "appBinary": path,
            "networks": ["mainnet", "testnet10"],
            "firstParent": first,
            "secondParent": second,
        });
        write_json(&source.join("close-relaunch-result.json"), &receipt).unwrap();
        assert!(resume_verified_relaunch_result(&args, 0).is_err());
        for (phase, pid, started) in [
            ("before-close", 101_u64, 1001_i64),
            ("after-relaunch", 102, 1002),
        ] {
            write_json(
                &source.join(phase).join("desktop-parent-exit.json"),
                &json!({
                    "exact_identity_exited": true,
                    "expected_executable": exact,
                    "expected_start_time": started,
                    "process_id": pid,
                    "pid_reused": false,
                }),
            )
            .unwrap();
            write_json(
                &source.join(phase).join("close-window.json"),
                &json!({
                    "requested": true,
                    "error": null,
                }),
            )
            .unwrap();
        }
        let (_result, reused) = resume_verified_relaunch_result(&args, 0)
            .expect("valid receipt")
            .expect("must reuse");
        assert_eq!(reused["sameAppBinary"], true);
        assert_eq!(reused["bothExactParentExits"], true);
        let bad = json!({"exact_identity_exited": false, "process_id": 102});
        write_json(
            &source
                .join("after-relaunch")
                .join("desktop-parent-exit.json"),
            &bad,
        )
        .unwrap();
        assert!(resume_verified_relaunch_result(&args, 0).is_err());
        let wrong_args = Args {
            app_binary: PathBuf::from(r"C:\kgw-test\other.exe"),
            ..args
        };
        assert!(resume_verified_relaunch_result(&wrong_args, 0).is_err());
    }
    #[test]
    fn port_ranges_are_bounded() {
        assert_eq!(checked_port(4600, 70).unwrap(), 4670);
        assert!(checked_port(65500, 70).is_err());
    }
}
