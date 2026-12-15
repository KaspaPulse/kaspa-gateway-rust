//! One bounded read-only proof of an enrolled peer's Testnet10 template grant.
//! This CLI path creates no bridge, controlled owner, worker, or miner. It never
//! submits a block, changes enrollment, or releases the separate GUI gate.
#![cfg(all(windows, feature = "official-kaspa-runtime-mainline"))]

use kaspa_grpc_client_mainline::GrpcClient;
use kaspa_rpc_core_mainline::{GetBlockTemplateRequest, RpcAddress, api::rpc::RpcApi};
use serde::Serialize;
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub(crate) const CLI_FLAG: &str = "--kgw-scoped-preflight-v64";
const EXTRA_DATA: &[u8] = b"kgw-scoped-read-only-preflight-v64";
static IN_FLIGHT: AtomicBool = AtomicBool::new(false);

struct FlightGuard;
impl FlightGuard {
    fn acquire() -> Result<Self, &'static str> {
        IN_FLIGHT
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| Self)
            .map_err(|_| "native scoped preflight already running")
    }
}
impl Drop for FlightGuard {
    fn drop(&mut self) {
        IN_FLIGHT.store(false, Ordering::Release);
    }
}

struct Request {
    profile_id: String,
    reward_address: String,
    parsed_reward: RpcAddress,
}
fn parse(args: &[String]) -> Result<Request, &'static str> {
    if args.len() != 4 {
        return Err("preflight requires exactly one profile ID and reward address");
    }
    let mut profile = None;
    let mut reward = None;
    for pair in args.chunks_exact(2) {
        match pair[0].as_str() {
            "--profile-id" if profile.is_none() => profile = Some(pair[1].as_str()),
            "--reward-address" if reward.is_none() => reward = Some(pair[1].as_str()),
            _ => return Err("unknown or duplicate scoped preflight argument"),
        }
    }
    let id = profile.ok_or("approved profile ID required")?;
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err("approved profile ID invalid");
    }
    let reward = reward.ok_or("explicit Testnet reward required")?;
    if reward.len() > 160 || reward.trim() != reward || !reward.starts_with("kaspatest:") {
        return Err("explicit canonical Testnet reward required");
    }
    let parsed_reward =
        RpcAddress::try_from(reward).map_err(|_| "Testnet reward checksum invalid")?;
    if parsed_reward.to_string() != reward {
        return Err("explicit canonical Testnet reward required");
    }
    Ok(Request {
        profile_id: id.into(),
        reward_address: reward.into(),
        parsed_reward,
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum FailureCode {
    ConnectTimeout,
    ConnectionRefused,
    ServerInfoTimeout,
    ServerInfoRefused,
    WrongNetwork,
    NodeUnsynced,
    TemplateTimeout,
    TemplateRefused,
    TemplateUnsynced,
    DisconnectTimeout,
    DisconnectFailed,
}

/// Historical observations from this one connection, not a reusable permission
/// or evidence of an attached controlled owner. No template or TLS bytes escape.
#[derive(Debug, Serialize)]
pub(crate) struct PreflightEvidence {
    operation: &'static str,
    profile_id: String,
    endpoint: String,
    network: &'static str,
    reward_address: String,
    started_at_unix_ms: u64,
    elapsed_ms: u64,
    authenticated_rpc_reply: bool,
    network_verified: bool,
    node_synced: bool,
    template_authorized: bool,
    template_synced: bool,
    disconnect_verified: bool,
    failure_code: Option<FailureCode>,
}
impl PreflightEvidence {
    fn new(profile_id: String, reward_address: String, endpoint: String) -> Self {
        Self {
            operation: "testnet10_read_only_template_preflight",
            profile_id,
            endpoint,
            network: "testnet10",
            reward_address,
            started_at_unix_ms: milliseconds(
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default(),
            ),
            elapsed_ms: 0,
            authenticated_rpc_reply: false,
            network_verified: false,
            node_synced: false,
            template_authorized: false,
            template_synced: false,
            disconnect_verified: false,
            failure_code: None,
        }
    }
    pub(crate) fn passed(&self) -> bool {
        self.failure_code.is_none()
            && self.authenticated_rpc_reply
            && self.network_verified
            && self.node_synced
            && self.template_authorized
            && self.template_synced
            && self.disconnect_verified
    }
}
fn milliseconds(duration: Duration) -> u64 {
    duration.as_millis().min(u64::MAX as u128) as u64
}

#[derive(Clone, Copy)]
struct Bounds {
    info: Duration,
    template: Duration,
    disconnect: Duration,
}
const BOUNDS: Bounds = Bounds {
    info: Duration::from_secs(3),
    template: Duration::from_secs(5),
    disconnect: Duration::from_secs(3),
};

#[derive(Clone)]
struct ServerObservation {
    network: String,
    synced: bool,
}
// This narrow interface makes refusal and cleanup tests possible without any
// credential, socket, node, database, notification subscription, or engine.
trait ProbeClient {
    async fn info(&self) -> Result<ServerObservation, FailureCode>;
    async fn template_synced(&self, address: RpcAddress) -> Result<bool, FailureCode>;
    async fn disconnect(&self) -> Result<(), FailureCode>;
}
impl ProbeClient for GrpcClient {
    async fn info(&self) -> Result<ServerObservation, FailureCode> {
        let info = self
            .get_server_info()
            .await
            .map_err(|_| FailureCode::ServerInfoRefused)?;
        Ok(ServerObservation {
            network: info.network_id.to_string(),
            synced: info.is_synced,
        })
    }
    async fn template_synced(&self, address: RpcAddress) -> Result<bool, FailureCode> {
        let template = self
            .get_block_template_call(
                None,
                GetBlockTemplateRequest::new(address, EXTRA_DATA.to_vec()),
            )
            .await
            .map_err(|_| FailureCode::TemplateRefused)?;
        // No hashing, submission, template retention, or conversion to a miner API.
        Ok(template.is_synced)
    }
    async fn disconnect(&self) -> Result<(), FailureCode> {
        GrpcClient::disconnect(self)
            .await
            .map_err(|_| FailureCode::DisconnectFailed)
    }
}

async fn attest_connected<C: ProbeClient>(
    client: &C,
    address: RpcAddress,
    evidence: &mut PreflightEvidence,
    bounds: Bounds,
) {
    let checked = async {
        let info = tokio::time::timeout(bounds.info, client.info())
            .await
            .map_err(|_| FailureCode::ServerInfoTimeout)??;
        evidence.authenticated_rpc_reply = true;
        if info.network != "testnet-10" {
            return Err(FailureCode::WrongNetwork);
        }
        evidence.network_verified = true;
        if !info.synced {
            return Err(FailureCode::NodeUnsynced);
        }
        evidence.node_synced = true;
        let template_synced =
            tokio::time::timeout(bounds.template, client.template_synced(address))
                .await
                .map_err(|_| FailureCode::TemplateTimeout)??;
        evidence.template_authorized = true;
        if !template_synced {
            return Err(FailureCode::TemplateUnsynced);
        }
        evidence.template_synced = true;
        Ok(())
    }
    .await;
    if let Err(code) = checked {
        evidence.failure_code = Some(code);
    }
    // Always attempt this exactly once after a successful connection, including
    // rejected network/sync/grant and timed-out calls. Never retry a probe.
    let disconnected = tokio::time::timeout(bounds.disconnect, client.disconnect())
        .await
        .map_err(|_| FailureCode::DisconnectTimeout)
        .and_then(|result| result);
    evidence.disconnect_verified = disconnected.is_ok();
    if let Err(code) = disconnected {
        evidence.failure_code.get_or_insert(code);
    }
}

/// Call only from the explicit native CLI entry, before Tauri/runtime startup.
/// A fresh process reads one exact fixed-path DPAPI profile. No credentials or
/// arbitrary endpoint can be supplied as a CLI argument or in the receipt.
pub(crate) fn run_native_cli(args: &[String]) -> Result<PreflightEvidence, &'static str> {
    let request = parse(args)?;
    let _flight = FlightGuard::acquire()?;
    let config = crate::scoped_profile_enrollment::load_current_user_profile(&request.profile_id)
        .map_err(|_| "approved protected scoped profile unavailable")?;
    let mut evidence =
        PreflightEvidence::new(request.profile_id, request.reward_address, config.url());
    let started = Instant::now();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| "native scoped preflight runtime unavailable")?;
    runtime.block_on(async {
        // connect_scoped uses reconnect=false. Its approved TLS transport has no
        // plaintext alternative. Direct mode needs no notification collector.
        match tokio::time::timeout(Duration::from_secs(5), GrpcClient::connect_scoped(config)).await
        {
            Ok(Ok(client)) => {
                attest_connected(&client, request.parsed_reward, &mut evidence, BOUNDS).await;
            }
            Ok(Err(_)) => evidence.failure_code = Some(FailureCode::ConnectionRefused),
            Err(_) => evidence.failure_code = Some(FailureCode::ConnectTimeout),
        }
    });
    // The dedicated runtime cannot retain an orphaned RPC task if a bounded
    // disconnect failed. Such a failure is still reported, never as a pass.
    runtime.shutdown_timeout(Duration::from_secs(1));
    evidence.elapsed_ms = milliseconds(started.elapsed());
    Ok(evidence)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    // Public testnet reward previously supplied by the operator; no key material.
    const REWARD: &str = "kaspatest:qpptkvl0wrjcqse9g2myxxsq7qdhxdxfv6l5rulauwwxxgaz3lqw7xh5gr3rk";
    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|s| (*s).into()).collect()
    }
    #[test]
    fn exact_public_arguments_and_checksum_are_required_before_loading() {
        let valid = parse(&args(&[
            "--profile-id",
            "ai-tn10",
            "--reward-address",
            REWARD,
        ]))
        .unwrap();
        assert_eq!(valid.profile_id, "ai-tn10");
        assert_eq!(valid.parsed_reward.to_string(), REWARD);
        assert!(
            parse(&args(&[
                "--reward-address",
                REWARD,
                "--profile-id",
                "ai-tn10"
            ]))
            .is_ok()
        );
        let corrupt = format!("{}q", &REWARD[..REWARD.len() - 1]);
        for bad in [
            args(&[]),
            args(&["--profile-id", "ai", "--profile-id", "other"]),
            args(&["--profile-id", "../untrusted", "--reward-address", REWARD]),
            args(&["--endpoint", "100.64.1.1:26210", "--reward-address", REWARD]),
            args(&["--profile-id", "ai", "--reward-address", &corrupt]),
            args(&["--profile-id", "ai", "--reward-address", "kaspa:invalid"]),
            args(&["--profile-id", "ai", "--reward-address", REWARD, "--start"]),
        ] {
            assert!(parse(&bad).is_err());
        }
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Call {
        Info,
        Template,
        Disconnect,
    }
    struct Fake {
        info: Result<ServerObservation, FailureCode>,
        template: Result<bool, FailureCode>,
        disconnect: Result<(), FailureCode>,
        pending: Option<Call>,
        calls: Mutex<Vec<Call>>,
        reward: Mutex<Option<String>>,
    }
    impl Default for Fake {
        fn default() -> Self {
            Self {
                info: Ok(ServerObservation {
                    network: "testnet-10".into(),
                    synced: true,
                }),
                template: Ok(true),
                disconnect: Ok(()),
                pending: None,
                calls: Mutex::new(Vec::new()),
                reward: Mutex::new(None),
            }
        }
    }
    impl Fake {
        async fn called(&self, call: Call) {
            self.calls.lock().unwrap().push(call);
            if self.pending == Some(call) {
                std::future::pending::<()>().await;
            }
        }
    }
    impl ProbeClient for Fake {
        async fn info(&self) -> Result<ServerObservation, FailureCode> {
            self.called(Call::Info).await;
            self.info.clone()
        }
        async fn template_synced(&self, address: RpcAddress) -> Result<bool, FailureCode> {
            *self.reward.lock().unwrap() = Some(address.to_string());
            self.called(Call::Template).await;
            self.template
        }
        async fn disconnect(&self) -> Result<(), FailureCode> {
            self.called(Call::Disconnect).await;
            self.disconnect
        }
    }
    fn exercise(fake: &Fake) -> PreflightEvidence {
        let mut evidence = PreflightEvidence::new(
            "ai-tn10".into(),
            REWARD.into(),
            "https://100.64.1.1:26210".into(),
        );
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let bounds = Bounds {
            info: Duration::from_millis(2),
            template: Duration::from_millis(2),
            disconnect: Duration::from_millis(2),
        };
        runtime.block_on(attest_connected(
            fake,
            RpcAddress::try_from(REWARD).unwrap(),
            &mut evidence,
            bounds,
        ));
        evidence
    }
    #[test]
    fn success_is_one_same_client_read_sequence_then_verified_disconnect() {
        let fake = Fake::default();
        let evidence = exercise(&fake);
        assert!(evidence.passed());
        assert_eq!(
            *fake.calls.lock().unwrap(),
            [Call::Info, Call::Template, Call::Disconnect]
        );
        assert_eq!(fake.reward.lock().unwrap().as_deref(), Some(REWARD));
        let public = serde_json::to_value(&evidence).unwrap();
        assert_eq!(
            public["operation"],
            "testnet10_read_only_template_preflight"
        );
        assert!(public.get("block").is_none() && public.get("client_key_pem").is_none());
    }
    #[test]
    fn wrong_network_or_unsynced_node_never_requests_a_template() {
        for (network, synced, code) in [
            ("mainnet", true, FailureCode::WrongNetwork),
            ("testnet-11", true, FailureCode::WrongNetwork),
            ("testnet-10", false, FailureCode::NodeUnsynced),
        ] {
            let fake = Fake {
                info: Ok(ServerObservation {
                    network: network.into(),
                    synced,
                }),
                ..Default::default()
            };
            let evidence = exercise(&fake);
            assert!(!evidence.passed());
            assert_eq!(evidence.failure_code, Some(code));
            assert!(evidence.disconnect_verified && !evidence.template_authorized);
            assert_eq!(*fake.calls.lock().unwrap(), [Call::Info, Call::Disconnect]);
        }
    }
    #[test]
    fn rejected_or_timed_out_info_still_disconnects_without_retry() {
        for pending in [false, true] {
            let fake = Fake {
                info: Err(FailureCode::ServerInfoRefused),
                pending: pending.then_some(Call::Info),
                ..Default::default()
            };
            let evidence = exercise(&fake);
            assert!(!evidence.passed() && evidence.disconnect_verified);
            assert_eq!(
                evidence.failure_code,
                Some(if pending {
                    FailureCode::ServerInfoTimeout
                } else {
                    FailureCode::ServerInfoRefused
                })
            );
            assert_eq!(*fake.calls.lock().unwrap(), [Call::Info, Call::Disconnect]);
        }
    }
    #[test]
    fn rejected_unsynced_or_timed_out_template_is_not_a_pass() {
        for (reply, pending, code) in [
            (
                Err(FailureCode::TemplateRefused),
                None,
                FailureCode::TemplateRefused,
            ),
            (Ok(false), None, FailureCode::TemplateUnsynced),
            (Ok(true), Some(Call::Template), FailureCode::TemplateTimeout),
        ] {
            let fake = Fake {
                template: reply,
                pending,
                ..Default::default()
            };
            let evidence = exercise(&fake);
            assert!(!evidence.passed() && evidence.disconnect_verified);
            assert_eq!(evidence.failure_code, Some(code));
            assert_eq!(
                *fake.calls.lock().unwrap(),
                [Call::Info, Call::Template, Call::Disconnect]
            );
        }
    }
    #[test]
    fn successful_reads_with_unverified_cleanup_cannot_pass() {
        for pending in [false, true] {
            let fake = Fake {
                disconnect: Err(FailureCode::DisconnectFailed),
                pending: pending.then_some(Call::Disconnect),
                ..Default::default()
            };
            let evidence = exercise(&fake);
            assert!(evidence.template_authorized && evidence.template_synced);
            assert!(!evidence.disconnect_verified && !evidence.passed());
            assert_eq!(
                evidence.failure_code,
                Some(if pending {
                    FailureCode::DisconnectTimeout
                } else {
                    FailureCode::DisconnectFailed
                })
            );
        }
    }
    #[test]
    fn only_one_probe_can_run_and_the_guard_releases_on_return() {
        let first = FlightGuard::acquire().unwrap();
        assert!(FlightGuard::acquire().is_err());
        drop(first);
        assert!(FlightGuard::acquire().is_ok());
    }
}
