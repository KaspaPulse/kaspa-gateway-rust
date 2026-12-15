//! Native binding between an enrolled provider and the supervised TN10 worker.
//! Only public identifiers and a ciphertext digest cross the process boundary.
#![cfg(all(windows, feature = "official-kaspa-runtime-mainline"))]

use crate::native_enrollment::{self, LoadedProvider, ProviderBinding};
use kaspa_gateway_rk_node::{
    KaspadNodeKind, KgwNetwork, NodeSettings, ScopedRpcListenerStatus, ScopedRpcObservation,
    validate_scoped_supervised_node_settings,
};
use std::{process::Command, sync::Mutex};

const ID: &str = "--kgw-scoped-provider-id";
const DIGEST: &str = "--kgw-scoped-provider-sha256";
const REFUSED: &str = "--kgw-scoped-provider-refused";

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
fn valid_digest(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}
fn one_flag(args: &[String], flag: &str) -> Result<Option<String>, String> {
    let indexes: Vec<_> = args
        .iter()
        .enumerate()
        .filter_map(|(i, item)| (item == flag).then_some(i))
        .collect();
    match indexes.as_slice() {
        [] => Ok(None),
        [index] => args
            .get(index + 1)
            .filter(|s| !s.starts_with("--"))
            .cloned()
            .map(Some)
            .ok_or_else(|| "scoped provider argument value missing".into()),
        _ => Err("duplicate scoped provider argument".into()),
    }
}
#[derive(Debug, PartialEq, Eq)]
enum Selection {
    Disabled,
    Refused(String),
    Bound { id: String, digest: String },
}
fn selection(args: &[String]) -> Result<Selection, String> {
    let id = one_flag(args, ID)?;
    let digest = one_flag(args, DIGEST)?;
    let refused = one_flag(args, REFUSED)?;
    if let Some(code) = refused {
        if id.is_some()
            || digest.is_some()
            || !matches!(code.as_str(), "enrollment_unavailable" | "binding_mismatch")
        {
            return Err("invalid scoped provider refusal binding".into());
        }
        return Ok(Selection::Refused(code));
    }
    match (id, digest) {
        (None, None) => Ok(Selection::Disabled),
        (Some(id), Some(digest)) if valid_id(&id) && valid_digest(&digest) => {
            Ok(Selection::Bound {
                id,
                digest: digest.to_ascii_lowercase(),
            })
        }
        _ => Err("incomplete or invalid scoped provider binding".into()),
    }
}
fn binding_arguments(
    binding: &ProviderBinding,
    settings: &NodeSettings,
    host: &str,
) -> Result<Vec<String>, String> {
    if settings.network != KgwNetwork::Testnet10
        || settings.node_kind != KaspadNodeKind::IntegratedAsDaemon
        || binding.network != "testnet10"
        || !binding.host.eq_ignore_ascii_case(host)
        || binding.primary != settings.rpc_endpoint
        || !valid_id(&binding.id)
        || !valid_digest(&binding.bundle_sha256)
    {
        return Err("scoped provider does not match supervised TN10 owner".into());
    }
    Ok(vec![
        ID.into(),
        binding.id.clone(),
        DIGEST.into(),
        binding.bundle_sha256.to_ascii_lowercase(),
    ])
}

/// Called by the trusted native parent. Provider trouble disables only the
/// optional endpoint; it never widens the ordinary RPC or destroys node state.
pub(crate) fn apply_parent_args(
    command: &mut Command,
    role: &str,
    settings: &NodeSettings,
) -> Result<(), String> {
    if role != "node"
        || settings.network != KgwNetwork::Testnet10
        || settings.node_kind != KaspadNodeKind::IntegratedAsDaemon
    {
        return Ok(());
    }
    match native_enrollment::provider_binding_current_user() {
        Ok(None) => (),
        Ok(Some(binding)) => match std::env::var("COMPUTERNAME")
            .map_err(|_| "native host identity unavailable".to_string())
            .and_then(|host| binding_arguments(&binding, settings, &host))
        {
            Ok(args) => {
                command.args(args);
            }
            Err(_) => {
                command.args([REFUSED, "binding_mismatch"]);
            }
        },
        Err(_) => {
            command.args([REFUSED, "enrollment_unavailable"]);
        }
    }
    Ok(())
}

/// Revalidates the exact encrypted bundle in the actual child, after parent
/// identity and existing-database validation. No private path/PEM is an argument.
pub(crate) fn load_for_worker(
    args: &[String],
    settings: &NodeSettings,
) -> Result<Option<LoadedProvider>, String> {
    let selected = selection(args)?;
    if selected == Selection::Disabled {
        return Ok(None);
    }
    if settings.network != KgwNetwork::Testnet10
        || settings.node_kind != KaspadNodeKind::IntegratedAsDaemon
    {
        return Err("scoped provider binding requires a supervised Testnet10 node".into());
    }
    match selected {
        Selection::Disabled => Ok(None),
        Selection::Refused(code) => {
            eprintln!("Scoped TN10 RPC: refused; code={code}; local node remains independent");
            Ok(None)
        }
        Selection::Bound { id, digest } => {
            match native_enrollment::load_provider_current_user(&id, &digest) {
                Ok(loaded) => {
                    let binding_check = std::env::var("COMPUTERNAME")
                        .map_err(|_| "native host identity unavailable".to_string())
                        .and_then(|host| {
                            binding_arguments(&loaded.descriptor.binding, settings, &host)
                        });
                    if binding_check.is_err() {
                        eprintln!(
                            "Scoped TN10 RPC: refused; code=binding_mismatch; local node remains independent"
                        );
                        return Ok(None);
                    }
                    if validate_scoped_supervised_node_settings(settings, &loaded.config).is_err() {
                        eprintln!(
                            "Scoped TN10 RPC: refused; code=settings_ineligible; local node remains independent"
                        );
                        return Ok(None);
                    }
                    Ok(Some(loaded))
                }
                Err(_) => {
                    eprintln!(
                        "Scoped TN10 RPC: refused; code=enrollment_unavailable; local node remains independent"
                    );
                    Ok(None)
                }
            }
        }
    }
}

/// This view cannot mutate transport state and never reports peer authorization
/// or mining readiness from a successfully bound socket.
pub(crate) struct ProviderMonitor {
    observation: ScopedRpcObservation,
    last: Mutex<Option<ScopedRpcListenerStatus>>,
}
impl ProviderMonitor {
    pub(crate) fn new(observation: ScopedRpcObservation) -> Self {
        Self {
            observation,
            last: Mutex::new(None),
        }
    }
    pub(crate) fn report_if_changed(&self) {
        let snapshot = self.observation.snapshot();
        let Ok(mut last) = self.last.lock() else {
            return;
        };
        if last.as_ref() == Some(&snapshot) {
            return;
        }
        *last = Some(snapshot);
        eprintln!(
            "Scoped TN10 RPC: phase={}; primary={}; listener={}; failure={}; peer_authorization=separate",
            snapshot.phase.as_str(),
            snapshot.primary,
            snapshot.private_listener,
            snapshot
                .failure
                .map(|cause| cause.as_str())
                .unwrap_or("none")
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|s| (*s).into()).collect()
    }
    fn settings() -> NodeSettings {
        NodeSettings::from_strings(
            "testnet10".into(),
            "integrated-as-daemon".into(),
            "disable".into(),
        )
        .unwrap()
    }
    fn binding() -> ProviderBinding {
        ProviderBinding {
            id: "ai-testnet10".into(),
            network: "testnet10".into(),
            host: "AI".into(),
            primary: "127.0.0.1:16210".into(),
            private_listener: "100.64.0.31:26210".into(),
            bundle_sha256: "a".repeat(64),
        }
    }
    #[test]
    fn requires_one_complete_public_binding() {
        assert_eq!(selection(&args(&["worker"])).unwrap(), Selection::Disabled);
        let hash = "A".repeat(64);
        assert_eq!(
            selection(&args(&[ID, "ai-testnet10", DIGEST, &hash])).unwrap(),
            Selection::Bound {
                id: "ai-testnet10".into(),
                digest: "a".repeat(64)
            }
        );
        for bad in [
            args(&[ID, "ai-testnet10"]),
            args(&[DIGEST, &hash]),
            args(&[ID, "../escape", DIGEST, &hash]),
            args(&[ID, "ai", ID, "ai", DIGEST, &hash]),
            args(&[ID, "ai", DIGEST, "not-a-digest"]),
            args(&[ID]),
        ] {
            assert!(selection(&bad).is_err());
        }
    }
    #[test]
    fn refusal_is_bounded_and_cannot_carry_a_second_configuration() {
        assert_eq!(
            selection(&args(&[REFUSED, "binding_mismatch"])).unwrap(),
            Selection::Refused("binding_mismatch".into())
        );
        assert!(selection(&args(&[REFUSED, "arbitrary-error"])).is_err());
        assert!(
            selection(&args(&[
                REFUSED,
                "enrollment_unavailable",
                ID,
                "ai",
                DIGEST,
                &"a".repeat(64)
            ]))
            .is_err()
        );
    }
    #[test]
    fn binding_preserves_host_network_mode_and_loopback_primary() {
        let base = settings();
        let approved = binding();
        assert_eq!(binding_arguments(&approved, &base, "AI").unwrap().len(), 4);
        assert_eq!(binding_arguments(&approved, &base, "ai").unwrap().len(), 4);
        assert!(binding_arguments(&approved, &base, "").is_err());
        assert!(binding_arguments(&approved, &base, "ASUS").is_err());
        let mut changed = approved.clone();
        changed.primary = "127.0.0.1:16110".into();
        assert!(binding_arguments(&changed, &base, "AI").is_err());
        changed = approved.clone();
        changed.network = "mainnet".into();
        assert!(binding_arguments(&changed, &base, "AI").is_err());
        let mainnet = NodeSettings::from_strings(
            "mainnet".into(),
            "integrated-as-daemon".into(),
            "disable".into(),
        )
        .unwrap();
        assert!(binding_arguments(&approved, &mainnet, "AI").is_err());
        let inproc = NodeSettings::from_strings(
            "testnet10".into(),
            "integrated-inproc".into(),
            "disable".into(),
        )
        .unwrap();
        assert!(binding_arguments(&approved, &inproc, "AI").is_err());
    }
}
