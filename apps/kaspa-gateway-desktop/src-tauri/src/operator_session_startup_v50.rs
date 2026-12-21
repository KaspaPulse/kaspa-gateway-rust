//! Visible current-user login session restoration. Never installs or starts SCM
//! services, elevates, initializes new databases or restores any mining option.
#![cfg(windows)]
use crate::{
    integrated_runtime_commands as runtime, rc21_service_contract::Slot, startup_login_activation as login,
    windows_service_inventory as inventory,
};
use runtime::{OperatorRestoreSpecV50, operator_session_policy_v50 as policy};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    path::PathBuf,
    sync::Mutex,
    time::{Duration, Instant},
};
mod lifecycle;
mod record;
static LOCK: Mutex<()> = Mutex::new(());
static STATE: lifecycle::Coordinator = lifecycle::Coordinator::new();
#[derive(Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Consent {
    version: u8,
    host: String,
    sha256: String,
    key: String,
    spec: OperatorRestoreSpecV50,
}
pub(crate) struct Choice {
    pub enabled: bool,
    pub available: bool,
    pub detail: Option<String>,
}
fn fail(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn path(ctx: &login::OperatorContext, key: &str) -> Result<PathBuf, String> {
    let (role, net) = policy::parts(key).ok_or("Unsupported automatic component")?;
    Ok(if login::is_desktop(){ctx.root.clone()}else{ctx.root.join("data")}
        .join(format!("session-restore-v50-{role}-{net}.json")))
}
fn read_held(ctx: &login::OperatorContext, key: &str, removing: bool) -> Result<Option<(File, Consent)>, String> {
    let Some((file, raw)) = record::open(&path(ctx, key)?, removing).map_err(fail)? else {
        return Ok(None);
    };
    let c: Consent = serde_json::from_slice(&raw).map_err(fail)?;
    if c.version != 1
        || !policy::admit_binding(key, &ctx.host, &ctx.sha256, &c.key, &c.host, &c.sha256)
        || format!("{}:{}", c.spec.role, c.spec.network) != key
    {
        return Err("Saved automatic component consent identity changed".into());
    }
    Ok(Some((file, c)))
}
fn load(ctx: &login::OperatorContext, key: &str) -> Result<Option<Consent>, String> {
    Ok(read_held(ctx, key, false)?.map(|(_, c)| c))
}
fn matching_file(ctx: &login::OperatorContext, c: &Consent) -> Result<File, String> {
    let Some((file, current)) = read_held(ctx, &c.key, false)? else {
        return Err("Automatic component consent removed".into());
    };
    if &current != c {
        return Err("Automatic component consent changed".into());
    }
    Ok(file)
}
fn current_context(original: &login::OperatorContext) -> Result<login::OperatorContext, String> {
    let ctx = login::operator_context()?.ok_or("Verified operator installation changed")?;
    if !ctx.login_active || ctx.root != original.root || ctx.host != original.host || ctx.sha256 != original.sha256 {
        return Err("Login consent changed".into());
    }
    Ok(ctx)
}
fn ensure_no_scm(net: &str) -> Result<(), String> {
    let slots = match net {
        "mainnet" => [Slot::Mainnet, Slot::MainnetBridge],
        "testnet10" => [Slot::Testnet10, Slot::Testnet10Bridge],
        _ => return Err("Unqualified network".into()),
    };
    for s in slots {
        if inventory::inspect(s.name()).map_err(fail)?.state != inventory::State::NotInstalled {
            return Err("A separate Windows service configuration exists; its qualification remains required".into());
        }
    }
    Ok(())
}
fn prerequisites(ctx: &login::OperatorContext, key: &str) -> Result<(), String> {
    let (role, net) = policy::parts(key).ok_or("Unsupported automatic component")?;
    if !ctx.login_active {
        return Err("Enable application startup at Windows sign-in first".into());
    }
    ensure_no_scm(net)?;
    if role == "bridge" && load(ctx, &format!("node:{net}"))?.is_none() {
        return Err("Enable the matching local node startup first".into());
    }
    Ok(())
}
pub(crate) fn status(ctx: &login::OperatorContext, key: &str) -> Result<Choice, String> {
    let _g = LOCK.lock().map_err(|_| "Session startup state busy")?;
    if STATE.active() {
        return Ok(Choice {
            enabled: load(ctx, key)?.is_some(),
            available: false,
            detail: Some("Restoring selected components after sign-in".into()),
        });
    }
    if let Some(c) = load(ctx, key)? {
        let detail = prerequisites(ctx, key)
            .and_then(|_| runtime::kgw_validate_operator_restore_spec_v50(&c.spec))
            .err();
        // Even if the source became unavailable, the exact saved consent can be removed.
        return Ok(Choice {
            enabled: true,
            available: true,
            detail,
        });
    }
    let detail = prerequisites(ctx, key)
        .and_then(|_| runtime::kgw_capture_operator_restore_v50(key).map(|_| ()))
        .err();
    Ok(Choice {
        enabled: false,
        available: detail.is_none(),
        detail,
    })
}
pub(crate) fn set(ctx: &login::OperatorContext, key: &str, expected: bool, enable: bool) -> Result<(), String> {
    let _g = LOCK.lock().map_err(|_| "Session startup state busy")?;
    if STATE.active() {
        return Err("Session restoration in progress".into());
    }
    let current = read_held(ctx, key, expected && !enable)?;
    if current.is_some() != expected {
        return Err("Automatic component consent changed; refresh".into());
    }
    if expected == enable {
        return Ok(());
    }
    let (role, net) = policy::parts(key).ok_or("Unsupported automatic component")?;
    if enable {
        prerequisites(ctx, key)?;
        let spec = runtime::kgw_capture_operator_restore_v50(key)?;
        let c = Consent {
            version: 1,
            host: ctx.host.clone(),
            sha256: ctx.sha256.clone(),
            key: key.into(),
            spec,
        };
        let now = current_context(ctx)?;
        prerequisites(&now, key)?;
        // Keep a concurrent node removal from racing bridge publication.
        let _parent = if role == "bridge" {
            Some(read_held(&now, &format!("node:{net}"), false)?.ok_or("Matching node consent removed")?)
        } else {
            None
        };
        record::publish(&path(&now, key)?, &serde_json::to_vec_pretty(&c).map_err(fail)?).map_err(fail)?;
        if load(&now, key)?.as_ref() != Some(&c) {
            return Err("Automatic component consent readback failed".into());
        }
    } else {
        if role == "node" && load(ctx, &format!("bridge:{net}"))?.is_some() {
            return Err("Disable the matching bridge startup first".into());
        }
        record::remove_verified(current.ok_or("Automatic component consent removed")?.0).map_err(fail)?;
        if load(ctx, key)?.is_some() {
            return Err("Automatic component consent removal readback failed".into());
        }
    }
    Ok(())
}
pub(crate) fn is_restoring() -> bool {
    STATE.active()
}
pub(crate) fn cancel_on_close() -> bool {
    STATE.cancel()
}
fn wait_for_sync(net: &str, deadline: Instant) -> Result<(), String> {
    loop {
        STATE.check()?;
        if Instant::now() >= deadline {
            return Err("Node synchronization timed out".into());
        }
        let synced = runtime::kgw_operator_restore_synced_v50(net).is_ok();
        STATE.check()?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("Node synchronization timed out".into());
        }
        if synced {
            return Ok(());
        }
        STATE.wait(Duration::from_secs(3).min(remaining))?;
    }
}
fn restore(
    ctx: &login::OperatorContext,
    key: &str,
    role: &str,
    net: &str,
    node: Option<&Consent>,
) -> Result<Option<Consent>, String> {
    let Some(c) = load(ctx, key)? else {
        return Ok(None);
    };
    let current = current_context(ctx)?;
    prerequisites(&current, key)?;
    runtime::kgw_validate_operator_restore_spec_v50(&c.spec)?;
    let dependency = if role == "bridge" {
        let parent = node.ok_or("Matching node restoration not confirmed")?;
        let deadline = Instant::now() + Duration::from_secs(120);
        wait_for_sync(net, deadline)?;
        Some((parent, deadline))
    } else {
        None
    };
    STATE.check()?;
    let reply = runtime::kgw_start_operator_restore_v50(&c.spec, || {
        // Recheck after runtime preflight. Keep both exact records open through dispatch.
        STATE.check()?;
        let now = current_context(ctx)?;
        prerequisites(&now, key)?;
        let selected = matching_file(&now, &c)?;
        let parent = if let Some((parent, deadline)) = dependency {
            let handle = matching_file(&now, parent)?;
            if Instant::now() >= deadline {
                return Err("Node synchronization timed out".into());
            }
            Some(handle)
        } else {
            None
        };
        STATE.check()?;
        Ok((selected, parent))
    })?;
    if !lifecycle::valid_receipt(&reply, role, net) {
        return Err("Native ownership start receipt mismatch".into());
    }
    Ok(Some(c))
}
pub(crate) fn schedule_registered_login() {
    // Normal manual app launches do not restore anything. Only the previously
    // verified native registered GUI entry is eligible, and every item is bound
    // to a separate explicit setting and a previously verified owner.
    let args: Vec<_> = std::env::args_os().collect();
    if args.len() != 2 || args[1] != crate::windows_login_registration::LOGIN_ARG {
        return;
    }
    let Ok(Some(ctx)) = login::operator_context() else {
        return;
    };
    if !ctx.login_active {
        return;
    }
    let Ok(lock) = LOCK.try_lock() else {
        return;
    };
    let Some(lease) = STATE.begin() else {
        return;
    };
    drop(lock);
    let spawned = std::thread::Builder::new()
        .name("kgw-visible-session-restore".into())
        .spawn(move || {
            // Dropping the closure also releases the reservation if thread creation fails.
            let _done = lease;
            let mut nodes = std::collections::HashMap::new();
            for key in policy::KEYS {
                if STATE.check().is_err() {
                    break;
                }
                let Some((role, net)) = policy::parts(key) else {
                    continue;
                };
                match restore(&ctx, key, role, net, nodes.get(net)) {
                    Ok(Some(c)) => {
                        if role == "node" {
                            nodes.insert(net, c);
                        }
                        crate::app_logger::log_info("session_startup_v50", &format!("{key}: native owner started"));
                    }
                    Ok(None) => (),
                    Err(_) => crate::app_logger::log_error("session_startup_v50", &format!("{key}: restoration held")),
                }
            }
        });
    if spawned.is_err() {
        crate::app_logger::log_error("session_startup_v50", "Restore thread unavailable");
    }
}
