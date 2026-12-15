//! Host-scoped desired-state persistence; never registers or launches a runtime.
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, fs, io::{self, Write}, path::Path, sync::atomic::{AtomicU64, Ordering}};
use super::startup_policy::{Network, BridgeMode, Desired, host_matches};
const SCHEMA: u32 = 1;
const MAX_BYTES: u64 = 64 * 1024;
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BridgePreference {
    pub id: String,
    pub network: Network,
    pub mode: BridgeMode,
    pub desired: Desired,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct StartupProfile {
    pub schema: u32,
    pub host: String,
    pub gui_at_sign_in: bool,
    pub mainnet: Desired,
    pub testnet10: Desired,
    pub bridges: Vec<BridgePreference>,
}
fn invalid(message: &str) -> io::Error { io::Error::new(io::ErrorKind::InvalidData, message) }
impl StartupProfile {
    pub fn disabled(host: &str) -> Self {
        Self { schema: SCHEMA, host: host.to_owned(), gui_at_sign_in: false,
            mainnet: Desired::default(), testnet10: Desired::default(), bridges: Vec::new() }
    }
    pub fn validate(&self, actual_host: &str) -> io::Result<()> {
        if self.schema != SCHEMA || !host_matches(&self.host, actual_host) {
            return Err(invalid("startup schema or host mismatch"));
        }
        if self.bridges.len() > 64 { return Err(invalid("too many bridge preferences")); }
        let mut ids = BTreeSet::new();
        for b in &self.bridges {
            if b.id.is_empty() || b.id.len() > 64 ||
                !b.id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_') ||
                !ids.insert(b.id.to_ascii_lowercase()) {
                return Err(invalid("invalid or duplicate bridge identity"));
            }
        }
        Ok(())
    }
    pub fn disable_all(&mut self) {
        self.gui_at_sign_in = false;
        self.mainnet = Desired::default();
        self.testnet10 = Desired::default();
        for b in &mut self.bridges { b.desired = Desired::default(); }
    }
}
pub fn load(path: &Path, host: &str) -> io::Result<StartupProfile> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() && !m.file_type().is_symlink() && m.len() <= MAX_BYTES => (),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let p = StartupProfile::disabled(host);
            p.validate(host)?;
            return Ok(p);
        },
        Ok(_) => return Err(invalid("invalid startup profile file")),
        Err(e) => return Err(e),
    }
    let raw = fs::read(path)?;
    if raw.len() as u64 > MAX_BYTES { return Err(invalid("startup profile too large")); }
    let profile: StartupProfile = serde_json::from_slice(&raw).map_err(|_| invalid("invalid startup profile JSON"))?;
    profile.validate(host)?;
    Ok(profile)
}
// Caller must choose an app-owned, host-local config directory, not a node DB.
// All writes create a unique temporary sibling then atomically replace the profile.
pub fn save(path: &Path, host: &str, profile: &StartupProfile) -> io::Result<()> {
    profile.validate(host)?;
    if let Ok(m) = fs::symlink_metadata(path) {
        if !m.is_file() || m.file_type().is_symlink() { return Err(invalid("invalid target")); }
    }
    let data = serde_json::to_vec_pretty(profile).map_err(|_| invalid("serialize startup profile"))?;
    if data.len() as u64 > MAX_BYTES { return Err(invalid("startup profile too large")); }
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).ok_or_else(|| invalid("missing parent"))?;
    if !parent.is_dir() { return Err(invalid("startup profile parent must exist")); }
    let file_name = path.file_name().ok_or_else(|| invalid("missing file name"))?;
    static NONCE: AtomicU64 = AtomicU64::new(0);
    let mut temp_name = file_name.to_os_string();
    temp_name.push(format!(".{}.{}.tmp", std::process::id(), NONCE.fetch_add(1, Ordering::Relaxed)));
    let temp = parent.join(temp_name);
    let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&temp)?;
    let result = (|| { file.write_all(&data)?; file.sync_all()?; drop(file); fs::rename(&temp, path) })();
    if result.is_err() { let _ = fs::remove_file(&temp); }
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn profile_is_disabled_and_host_bound() {
        let p = StartupProfile::disabled("ASUS");
        assert!(p.validate("asus").is_ok());
        assert!(p.validate("MINI").is_err());
        assert!(!p.gui_at_sign_in && !p.mainnet.enabled && !p.testnet10.enabled);
    }
    #[test] fn rejects_duplicate_bridge_ids_and_mining_field() {
        let mut p = StartupProfile::disabled("ASUS");
        let b = BridgePreference { id: "bridge1".into(), network: Network::Mainnet,
            mode: BridgeMode::External, desired: Desired::default() };
        p.bridges.push(b.clone());
        p.bridges.push(BridgePreference { id: "BRIDGE1".into(), ..b });
        assert!(p.validate("ASUS").is_err());
        let mut json = serde_json::to_value(StartupProfile::disabled("ASUS")).unwrap();
        json["auto_mining"] = serde_json::Value::Bool(true);
        assert!(serde_json::from_value::<StartupProfile>(json).is_err());
    }
    #[test] fn atomic_round_trip_and_disable() {
        let dir = std::env::temp_dir().join(format!("kgw-rc21-profile-test-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("startup.json");
        assert_eq!(load(&path, "ASUS").unwrap(), StartupProfile::disabled("ASUS"));
        let mut p = StartupProfile::disabled("ASUS");
        p.gui_at_sign_in = true;
        p.testnet10.enabled = true;
        save(&path, "ASUS", &p).unwrap();
        assert_eq!(load(&path, "ASUS").unwrap(), p);
        assert!(load(&path, "MINI").is_err());
        p.disable_all();
        save(&path, "ASUS", &p).unwrap();
        assert_eq!(load(&path, "ASUS").unwrap(), p);
        fs::write(&path, b"not json").unwrap();
        assert!(load(&path, "ASUS").is_err());
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
