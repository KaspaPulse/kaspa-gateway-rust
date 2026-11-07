//! R26 one-miner opt-in: never enables an external listener by itself.
//! Both parent and independent bridge worker call this validator. A bounded,
//! owner-created grant *and* exact Windows firewall state are required.
use serde::Deserialize;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::{SystemTime, UNIX_EPOCH};

const GRANT: &str = r"C:\ProgramData\KGW-R26-Mainnet\owner-grants\single-asic-r26.json";
const RULE: &str = "KGW_R26_MAINNET_STRATUM_EXACT_ASIC_PENDING_20261105";
const BIND: Ipv4Addr = Ipv4Addr::new(192, 168, 8, 3);
const ASIC: Ipv4Addr = Ipv4Addr::new(192, 168, 8, 4);
const PORT: u16 = 5555;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SingleAsicGrant {
    schema: u8,
    purpose: String,
    enabled: bool,
    network: String,
    bind_ip: String,
    port: u16,
    asic_source_ip: String,
    expires_unix_s: u64,
}

impl SingleAsicGrant {
    fn permits(&self, listen: SocketAddr, now: u64) -> bool {
        self.schema == 1
            && self.purpose == "R26_ONE_ASIC_REVERSIBLE_CANARY"
            && self.enabled
            && self.network == "mainnet"
            && self.bind_ip == BIND.to_string()
            && self.asic_source_ip == ASIC.to_string()
            && self.port == PORT
            && listen.ip() == IpAddr::V4(BIND)
            && listen.port() == PORT
            && self.expires_unix_s > now
            && self.expires_unix_s <= now.saturating_add(1800)
    }
}

#[cfg(windows)]
fn exact_windows_firewall_and_grant_acl_v1() -> bool {
    // A loose ProgramData ACL is insufficient; the separate owner-grants
    // directory and the grant itself must disallow unprivileged writes.
    let exe = match std::env::current_exe() {
        Ok(p) => p.to_string_lossy().replace("'", "''"),
        Err(_) => return false,
    };
    let grant = GRANT.replace("'", "''");
    let ps = format!(
        r#"$ErrorActionPreference='Stop';
        $grant='{grant}'; $dir=Split-Path -Parent $grant;
        foreach($path in @($dir,$grant)){{
          $acl=Get-Acl -LiteralPath $path -ErrorAction Stop;
          foreach($ace in $acl.Access){{
            $identity=$ace.IdentityReference.ToString();
            if($ace.AccessControlType -eq 'Allow' -and
               $identity -match '(?i)(\\Users$|Authenticated Users$|Everyone$)' -and
               (($ace.FileSystemRights -band [System.Security.AccessControl.FileSystemRights]::Write) -ne 0)){{
              exit 21
            }}
          }}
        }}
        $r=Get-NetFirewallRule -Name '{RULE}' -ErrorAction Stop;
        $a=$r|Get-NetFirewallAddressFilter;
        $p=$r|Get-NetFirewallPortFilter;
        $app=$r|Get-NetFirewallApplicationFilter;
        if($r.Enabled.ToString() -ne 'True' -or
           $r.Direction.ToString() -ne 'Inbound' -or
           $r.Action.ToString() -ne 'Allow' -or
           $r.Profile.ToString() -ne 'Private' -or
           ($a.LocalAddress -join ',') -ne '192.168.8.3' -or
           ($a.RemoteAddress -join ',') -ne '192.168.8.4' -or
           $p.Protocol.ToString() -ne 'TCP' -or
           ($p.LocalPort -join ',') -ne '5555' -or
           $app.Program -ne '{exe}') {{ exit 22 }}
        Write-Output 'KGW_R26_EXACT_ASIC_APPROVED'"#
    );
    let output = std::process::Command::new("powershell.exe")
        // Force Windows PowerShell's own modules, not PS7 modules inherited
        // from an interactive user profile (which can break Get-Acl).
        .env(
            "PSModulePath",
            r"C:\Windows\System32\WindowsPowerShell\v1.0\Modules;C:\Program Files\WindowsPowerShell\Modules",
        )
        .args(["-NoProfile", "-NonInteractive", "-Command", &ps])
        .output();
    matches!(output, Ok(o) if o.status.success() &&
        String::from_utf8_lossy(&o.stdout).trim() == "KGW_R26_EXACT_ASIC_APPROVED")
}

#[cfg(not(windows))]
fn exact_windows_firewall_and_grant_acl_v1() -> bool {
    false
}

/// Returns None by default. This is NOT an authorization to configure a miner.
pub(crate) fn approved_mainnet_single_asic_bind_v1(stratum: &str) -> Option<IpAddr> {
    let addr: SocketAddr = stratum.parse().ok()?;
    if addr.ip().is_loopback() {
        return None;
    }
    if cfg!(feature = "e2e-test")
        || std::env::var("KGW_E2E_REQUIRE_LOOPBACK_BRIDGE")
            .ok()
            .as_deref()
            == Some("1")
        || addr.ip() != IpAddr::V4(BIND)
        || addr.port() != PORT
    {
        return None;
    }
    let metadata = std::fs::symlink_metadata(GRANT).ok()?;
    if !metadata.file_type().is_file() || metadata.len() > 1024 {
        return None;
    }
    let data = std::fs::read(GRANT).ok()?;
    let approval: SingleAsicGrant = serde_json::from_slice(&data).ok()?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    if !approval.permits(addr, now) || !exact_windows_firewall_and_grant_acl_v1() {
        return None;
    }
    Some(IpAddr::V4(BIND))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn grant(now: u64) -> SingleAsicGrant {
        SingleAsicGrant {
            schema: 1,
            purpose: "R26_ONE_ASIC_REVERSIBLE_CANARY".into(),
            enabled: true,
            network: "mainnet".into(),
            bind_ip: BIND.to_string(),
            port: PORT,
            asic_source_ip: ASIC.to_string(),
            expires_unix_s: now + 300,
        }
    }
    #[test]
    fn exact_one_asic_ephemeral_grant_only() {
        let now = 1_000_000;
        let bind: SocketAddr = "192.168.8.3:5555".parse().unwrap();
        assert!(grant(now).permits(bind, now));
        assert!(!grant(now).permits("192.168.8.3:5556".parse().unwrap(), now));
        assert!(!grant(now).permits("0.0.0.0:5555".parse().unwrap(), now));
        let mut g = grant(now);
        g.asic_source_ip = "192.168.8.5".into();
        assert!(!g.permits(bind, now));
        let mut g = grant(now);
        g.enabled = false;
        assert!(!g.permits(bind, now));
        let mut g = grant(now);
        g.expires_unix_s = now;
        assert!(!g.permits(bind, now));
        let mut g = grant(now);
        g.expires_unix_s = now + 1801;
        assert!(!g.permits(bind, now));
        let mut g = grant(now);
        g.purpose = "other".into();
        assert!(!g.permits(bind, now));
        let mut g = grant(now);
        g.network = "testnet10".into();
        assert!(!g.permits(bind, now));
    }
    #[test]
    fn malformed_approval_is_denied() {
        let bad = r#"{"schema":1,"purpose":"R26_ONE_ASIC_REVERSIBLE_CANARY","enabled":true,"network":"mainnet","bind_ip":"192.168.8.3","port":5555,"asic_source_ip":"192.168.8.4","expires_unix_s":1000000,"unknown":true}"#;
        assert!(serde_json::from_str::<SingleAsicGrant>(bad).is_err());
    }
}
