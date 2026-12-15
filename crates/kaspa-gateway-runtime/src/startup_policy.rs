//! RC21 staged policy only. No OS registration, process spawning, or mining.
//! The RC20 native owner/lease layer remains authoritative at dispatch.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Network { Mainnet, Testnet10 }
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum BridgeMode { External, InProcess }
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Owner { AbsentVerified, MatchingVerified, UnknownOrConflict }
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action { Disabled, Observe, StartNode, StartExternalBridge, Pending, Blocked }
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Desired {
    pub enabled: bool,
    pub manually_stopped: bool,
    pub restart_failed: bool,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NodeEvidence {
    pub network: Network,
    pub owner: Owner,
    pub existing_canonical_db_verified: bool,
    pub db_network_verified: bool,
    pub db_version_verified: bool,
    pub exclusive_db_access_verified: bool,
    pub port_available: bool,
    pub disk_and_temperature_ok: bool,
    pub loopback_only: bool,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BridgeEvidence {
    pub network: Network,
    pub mode: BridgeMode,
    pub owner: Owner,
    pub node_network_verified: bool,
    pub rpc_ready: bool,
    pub node_synced: bool,
    pub port_available: bool,
    pub loopback_only: bool,
    pub mining_disabled_verified: bool,
    pub distinct_owner_slot_verified: bool,
}
pub fn host_matches(saved: &str, actual: &str) -> bool {
    !saved.trim().is_empty() && !actual.trim().is_empty()
        && saved.eq_ignore_ascii_case(actual)
}
pub fn decide_node(host_ok: bool, network: Network, d: Desired, e: NodeEvidence) -> Action {
    if !d.enabled || d.manually_stopped { return Action::Disabled; }
    if !host_ok || network != e.network || !e.existing_canonical_db_verified
        || !e.db_network_verified || !e.db_version_verified || !e.disk_and_temperature_ok
        || !e.loopback_only { return Action::Blocked; }
    match e.owner {
        Owner::MatchingVerified => Action::Observe,
        Owner::AbsentVerified if e.exclusive_db_access_verified && e.port_available => Action::StartNode,
        _ => Action::Blocked,
    }
}
pub fn decide_bridge(host_ok: bool, network: Network, d: Desired, e: BridgeEvidence) -> Action {
    if !d.enabled || d.manually_stopped { return Action::Disabled; }
    if !host_ok || network != e.network || !e.loopback_only
        || !e.mining_disabled_verified || !e.distinct_owner_slot_verified
        || e.owner == Owner::UnknownOrConflict { return Action::Blocked; }
    // RC20 keys workers by role/network and an in-process bridge can own
    // that network's DB. Never start it beside a standalone node.
    // A separate integrated-owner adapter and acceptance are required.
    if e.mode == BridgeMode::InProcess { return Action::Blocked; }
    if !e.node_network_verified || !e.rpc_ready || !e.node_synced { return Action::Pending; }
    match e.owner {
        Owner::MatchingVerified => Action::Observe,
        Owner::AbsentVerified if e.port_available => Action::StartExternalBridge,
        _ => Action::Blocked,
    }
}
pub fn restart_delay_seconds(d: Desired, failures: usize) -> Option<u64> {
    if !d.enabled || d.manually_stopped || !d.restart_failed { return None; }
    [5, 15, 30, 60, 300].get(failures.checked_sub(1)?).copied()
}
#[cfg(test)]
mod tests {
    use super::*;
    const D: Desired = Desired { enabled: true, manually_stopped: false, restart_failed: true };
    fn node(network: Network) -> NodeEvidence {
        NodeEvidence { network, owner: Owner::AbsentVerified,
            existing_canonical_db_verified: true, db_network_verified: true,
            db_version_verified: true, exclusive_db_access_verified: true,
            port_available: true, disk_and_temperature_ok: true, loopback_only: true }
    }
    fn bridge(network: Network) -> BridgeEvidence {
        BridgeEvidence { network, mode: BridgeMode::External, owner: Owner::AbsentVerified,
            node_network_verified: true, rpc_ready: true, node_synced: true,
            port_available: true, loopback_only: true, mining_disabled_verified: true,
            distinct_owner_slot_verified: true }
    }
    #[test] fn opt_in_defaults_disabled() {
        assert_eq!(decide_node(true, Network::Mainnet, Desired::default(), node(Network::Mainnet)), Action::Disabled);
        assert_eq!(decide_bridge(true, Network::Mainnet, Desired::default(), bridge(Network::Mainnet)), Action::Disabled);
    }
    #[test] fn two_networks_independent() {
        for n in [Network::Mainnet, Network::Testnet10] {
            assert_eq!(decide_node(true, n, D, node(n)), Action::StartNode);
        }
        assert_eq!(decide_node(true, Network::Testnet10, D, node(Network::Mainnet)), Action::Blocked);
    }
    #[test] fn host_boundary() {
        assert!(host_matches("ASUS", "asus"));
        assert!(!host_matches("", ""));
        assert!(!host_matches("ASUS", "MINI"));
        assert_eq!(decide_node(false, Network::Mainnet, D, node(Network::Mainnet)), Action::Blocked);
    }
    #[test] fn matching_worker_observed_not_spawned() {
        let mut e = node(Network::Mainnet);
        e.owner = Owner::MatchingVerified; e.port_available = false; e.exclusive_db_access_verified = false;
        assert_eq!(decide_node(true, e.network, D, e), Action::Observe);
        e.owner = Owner::UnknownOrConflict;
        assert_eq!(decide_node(true, e.network, D, e), Action::Blocked);
    }
    #[test] fn missing_db_lock_port_version_or_thermal_blocks() {
        let base = node(Network::Mainnet);
        for e in [
            NodeEvidence { existing_canonical_db_verified: false, ..base },
            NodeEvidence { db_network_verified: false, ..base },
            NodeEvidence { db_version_verified: false, ..base },
            NodeEvidence { exclusive_db_access_verified: false, ..base },
            NodeEvidence { port_available: false, ..base },
            NodeEvidence { disk_and_temperature_ok: false, ..base },
            NodeEvidence { loopback_only: false, ..base },
        ] { assert_eq!(decide_node(true, e.network, D, e), Action::Blocked); }
    }
    #[test] fn bridge_waits_for_synced_correct_rpc() {
        let b = bridge(Network::Testnet10);
        assert_eq!(decide_bridge(true, b.network, D, b), Action::StartExternalBridge);
        for e in [
            BridgeEvidence { node_network_verified: false, ..b },
            BridgeEvidence { rpc_ready: false, ..b },
            BridgeEvidence { node_synced: false, ..b },
        ] { assert_eq!(decide_bridge(true, e.network, D, e), Action::Pending); }
        assert_eq!(decide_bridge(true, Network::Mainnet, D, b), Action::Blocked);
    }
    #[test] fn no_implicit_mining_or_public_listener_or_duplicate_slot() {
        let b = bridge(Network::Mainnet);
        for e in [
            BridgeEvidence { mining_disabled_verified: false, ..b },
            BridgeEvidence { loopback_only: false, ..b },
            BridgeEvidence { distinct_owner_slot_verified: false, ..b },
            BridgeEvidence { mode: BridgeMode::InProcess, ..b },
            BridgeEvidence { port_available: false, ..b },
            BridgeEvidence { owner: Owner::UnknownOrConflict, ..b },
        ] { assert_eq!(decide_bridge(true, e.network, D, e), Action::Blocked); }
        let e = BridgeEvidence { owner: Owner::MatchingVerified, port_available: false, ..b };
        assert_eq!(decide_bridge(true, e.network, D, e), Action::Observe);
    }
    #[test] fn manual_stop_and_retry_limit() {
        let stopped = Desired { manually_stopped: true, ..D };
        assert_eq!(decide_node(true, Network::Mainnet, stopped, node(Network::Mainnet)), Action::Disabled);
        assert_eq!(decide_bridge(true, Network::Mainnet, stopped, bridge(Network::Mainnet)), Action::Disabled);
        assert_eq!(restart_delay_seconds(stopped, 1), None);
        assert_eq!(restart_delay_seconds(D, 0), None);
        assert_eq!((1..=5).map(|n| restart_delay_seconds(D,n).unwrap()).collect::<Vec<_>>(), vec![5,15,30,60,300]);
        assert_eq!(restart_delay_seconds(D, 6), None);
        assert_eq!(restart_delay_seconds(Desired::default(), 1), None);
    }
}
