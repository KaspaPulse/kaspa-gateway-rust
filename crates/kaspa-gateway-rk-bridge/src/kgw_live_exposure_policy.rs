//! Owner-gated bridge bind-address policy; does not open Windows Firewall.
//! Mainnet Stratum may expose one exact, preapproved private/Tailscale *local*
//! interface only; never wildcard, internet/public, or privileged ports.
//! Prometheus/health/dashboard are always loopback-only. Actual ASIC-source
//! CIDR enforcement is a separate Windows Firewall release gate.
use crate::{BridgeRuntimeError, EffectiveBridgeSettings};
use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

// SECURITY HOLD (OP612R80): upstream Stratum read timeouts are retried without
// disconnecting idle peers, and malformed JSON emits full raw+hex log lines.
// Even owner-approved LAN/Tailscale bind must remain disabled until native
// connection/idle/log budgets are fixed and independently stress-qualified.
// This hardcoded false cannot be bypassed by an environment variable or an
// unsafe runtime UI setting.
const NONLOOPBACK_STRATUM_RESOURCE_HARDENING_VERIFIED: bool = false;

fn invalid(reason: &str) -> BridgeRuntimeError {
    BridgeRuntimeError::InvalidEffectiveBridgeSettings(reason.to_string())
}

fn allowed_private_or_tailnet(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let [a, b, _, _] = v.octets();
            a == 10
                || (a == 172 && (16..=31).contains(&b))
                || (a == 192 && b == 168)
                || (a == 100 && (64..=127).contains(&b))
        }
        IpAddr::V6(v) => (v.octets()[0] & 0xfe) == 0xfc, // IPv6 ULA only
    }
}

pub fn validate_bridge_live_exposure_v1(
    settings: &EffectiveBridgeSettings,
    worker_stratum: &str,
    approved_stratum_bind_ip: Option<IpAddr>,
) -> Result<(), BridgeRuntimeError> {
    let mut known = HashSet::new();
    let primary = settings
        .instances
        .first()
        .ok_or_else(|| invalid("live Bridge requires instance"))?;
    if worker_stratum.trim() != primary.stratum_listen.trim() {
        return Err(invalid(
            "Bridge CLI Stratum and effective primary address differ",
        ));
    }
    let mut check = |name: &str, listen: &str, metrics: bool| -> Result<(), BridgeRuntimeError> {
        let address: SocketAddr = listen.trim().parse().map_err(|_| {
            invalid(&format!(
                "{name} requires explicit numeric bind IP and port"
            ))
        })?;
        if address.port() < 1024 || address.port() == 0 {
            return Err(invalid(&format!("{name} requires a nonprivileged port")));
        }
        if address.ip().is_unspecified()
            || address.ip().is_multicast()
            || address.ip() == IpAddr::V4(Ipv4Addr::BROADCAST)
        {
            return Err(invalid(&format!(
                "{name} must not bind wildcard/broadcast/multicast"
            )));
        }
        if metrics && !address.ip().is_loopback() {
            return Err(invalid(&format!("{name} must bind loopback only")));
        }
        if !metrics && !address.ip().is_loopback() {
            if !NONLOOPBACK_STRATUM_RESOURCE_HARDENING_VERIFIED {
                return Err(invalid(
                    "STRATUM_NONLOOPBACK_DISABLED_UPSTREAM_RESOURCE_SECURITY_HOLD",
                ));
            }
            if !allowed_private_or_tailnet(address.ip())
                || approved_stratum_bind_ip != Some(address.ip())
            {
                return Err(invalid(
                    "Stratum non-loopback requires exact owner-approved LAN/Tailscale IP; public bind denied",
                ));
            }
        }
        if !known.insert(address) {
            return Err(invalid("Bridge contains duplicate bind socket"));
        }
        Ok(())
    };
    for instance in &settings.instances {
        check("Stratum", &instance.stratum_listen, false)?;
        if let Some(metrics) = &instance.prometheus_listen {
            check("Prometheus", metrics, true)?;
        }
    }
    if let Some(health) = &settings.global.health_check_listen {
        check("health", health, true)?;
    }
    if let Some(dashboard) = &settings.global.web_dashboard_listen {
        check("dashboard", dashboard, true)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn settings(s: &str, p: &str) -> EffectiveBridgeSettings {
        let mut x = EffectiveBridgeSettings::default();
        x.instances[0].stratum_listen = s.into();
        x.instances[0].prometheus_listen = Some(p.into());
        x
    }
    #[test]
    fn loopback_default_is_explicit_and_safe() {
        let x = settings("127.0.0.1:19766", "127.0.0.1:2213");
        assert!(validate_bridge_live_exposure_v1(&x, "127.0.0.1:19766", None).is_ok());
    }
    #[test]
    fn wildcard_and_public_ips_never_open_stratum() {
        for addr in [
            "0.0.0.0:19766",
            "[::]:19766",
            ":19766",
            "8.8.8.8:19766",
            "127.0.0.1:80",
        ] {
            let x = settings(addr, "127.0.0.1:2213");
            assert!(
                validate_bridge_live_exposure_v1(
                    &x,
                    addr,
                    Some(IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8)))
                )
                .is_err(),
                "{addr}"
            );
        }
    }
    #[test]
    fn even_exact_owner_approved_lan_bind_fails_during_security_hold() {
        let x = settings("192.168.8.3:19766", "127.0.0.1:2213");
        assert!(validate_bridge_live_exposure_v1(&x, "192.168.8.3:19766", None).is_err());
        assert!(
            validate_bridge_live_exposure_v1(
                &x,
                "192.168.8.3:19766",
                Some(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)))
            )
            .is_err()
        );
        assert!(
            validate_bridge_live_exposure_v1(
                &x,
                "192.168.8.3:19766",
                Some(IpAddr::V4(Ipv4Addr::new(192, 168, 8, 3)))
            )
            .is_err()
        );
    }
    #[test]
    fn tailnet_stratum_exact_approval_is_still_blocked() {
        let x = settings("100.64.0.33:19766", "127.0.0.1:2213");
        let granted = Some(IpAddr::V4(Ipv4Addr::new(100, 75, 231, 72)));
        let reason = validate_bridge_live_exposure_v1(&x, "100.64.0.33:19766", granted)
            .unwrap_err()
            .to_string();
        assert!(reason.contains("STRATUM_NONLOOPBACK_DISABLED_UPSTREAM_RESOURCE_SECURITY_HOLD"));
    }

    #[test]
    fn metrics_remains_loopback_with_lan_or_tailnet_approval() {
        let x = settings("100.64.0.33:19766", "100.64.0.33:2213");
        let approved = Some(IpAddr::V4(Ipv4Addr::new(100, 75, 231, 72)));
        assert!(validate_bridge_live_exposure_v1(&x, "100.64.0.33:19766", approved).is_err());
    }
    #[test]
    fn duplicate_and_cli_mismatch_denied() {
        let x = settings("127.0.0.1:19766", "127.0.0.1:19766");
        assert!(validate_bridge_live_exposure_v1(&x, "127.0.0.1:19766", None).is_err());
        let y = settings("127.0.0.1:19766", "127.0.0.1:2213");
        assert!(validate_bridge_live_exposure_v1(&y, "127.0.0.1:19767", None).is_err());
    }
}
