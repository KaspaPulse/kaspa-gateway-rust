//! RC21 TESTONLY. Preferences are drafts; no launch, registry, service or miner action.
use kaspa_gateway_runtime::startup_profile::{self, StartupProfile};
use serde::Serialize;
use std::{fs, path::{Path, PathBuf}, sync::Mutex};
use tauri::{AppHandle, Manager};

static PROFILE_LOCK: Mutex<()> = Mutex::new(());
#[derive(Serialize)]
pub struct StartupPreview {
    profile: StartupProfile,
    activation_available: bool,
    status: &'static str,
}
fn host() -> Result<String, String> {
    let h = std::env::var("COMPUTERNAME").map_err(|_| "Windows host identity unavailable")?;
    if h.trim().is_empty() { return Err("Windows host identity unavailable".into()); }
    Ok(h)
}
fn plain_directory(path: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_dir() || meta.file_type().is_symlink() { return Err("Unsafe preview directory".into()); }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 { return Err("Preview directory is a reparse point".into()); }
    }
    Ok(())
}
fn profile_path(app: &AppHandle, write: bool) -> Result<PathBuf, String> {
    let base = app.path().app_local_data_dir().map_err(|e| e.to_string())?;
    #[cfg(windows)]
    let base = crate::startup_login_activation::installed_qa_root().unwrap_or(base);
    let dir = base.join("rc21-startup-preview");
    // The preview never uses the user-selected node database directory.
    if write {
        fs::create_dir_all(&base).map_err(|e| e.to_string())?;
        plain_directory(&base)?;
        match fs::create_dir(&dir) {
            Ok(()) => (),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e.to_string()),
        }
        plain_directory(&dir)?;
    } else {
        for p in [&base, &dir] {
            match fs::symlink_metadata(p) {
                Ok(_) => plain_directory(p)?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(e) => return Err(e.to_string()),
            }
        }
    }
    Ok(dir.join("startup-draft-v1.json"))
}
fn report(profile: StartupProfile) -> StartupPreview {
    StartupPreview { profile, activation_available: false, status: "TESTONLY_HOLD" }
}
#[tauri::command]
pub fn kgw_startup_preview_load_v1(app: AppHandle) -> Result<StartupPreview, String> {
    let _lock = PROFILE_LOCK.lock().map_err(|_| "Preview profile lock unavailable")?;
    let host = host()?;
    let path = profile_path(&app, false)?;
    startup_profile::load(&path, &host).map(report).map_err(|e| e.to_string())
}
// Each bridge worker is network-scoped. Never introduce competing integrated owners.
fn conflict_count(profile: &StartupProfile, net: kaspa_gateway_runtime::startup_policy::Network) -> usize {
    use kaspa_gateway_runtime::startup_policy::{Network, BridgeMode};
    let integrated = profile.bridges.iter().filter(|b| b.network == net && b.mode == BridgeMode::InProcess && b.desired.enabled).count();
    let node = match net { Network::Mainnet => profile.mainnet.enabled, Network::Testnet10 => profile.testnet10.enabled };
    integrated.saturating_sub(1) + usize::from(integrated > 0 && node)
}
fn validate_choice_change(current: &StartupProfile, next: &StartupProfile) -> Result<(), String> {
    use kaspa_gateway_runtime::startup_policy::Network;
    for net in [Network::Mainnet, Network::Testnet10] {
        if conflict_count(next, net) > conflict_count(current, net) {
            return Err("Conflicting automatic startup owners; existing preferences preserved".into());
        }
    }
    Ok(())
}

#[tauri::command]
pub fn kgw_startup_preview_save_v1(app: AppHandle, expected: StartupProfile, profile: StartupProfile) -> Result<StartupPreview, String> {
    let _lock = PROFILE_LOCK.lock().map_err(|_| "Preview profile lock unavailable")?;
    let host = host()?;
    profile.validate(&host).map_err(|e| e.to_string())?;
    let path = profile_path(&app, false)?;
    let current = startup_profile::load(&path, &host).map_err(|e| e.to_string())?;
    if current != expected { return Err("Preview changed; reload before saving".into()); }
    validate_choice_change(&current, &profile)?;
    let path = profile_path(&app, true)?;
    startup_profile::save(&path, &host, &profile).map_err(|e| e.to_string())?;
    let verified = startup_profile::load(&path, &host).map_err(|e| e.to_string())?;
    if verified != profile { return Err("Preview readback differs".into()); }
    Ok(report(verified))
}
