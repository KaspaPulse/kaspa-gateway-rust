use crate::log_colors::LogColors;
use crate::share_handler::KaspaApiTrait;
use anyhow::{Context, Result};
use kaspa_addresses::Address;
use kaspa_consensus_core::block::Block;
use kaspa_grpc_client::{GrpcClient, ScopedRpcClientTls};
use kaspa_notify::{listener::ListenerId, scope::NewBlockTemplateScope};
use kaspa_rpc_core::notify::mode::NotificationMode;
use kaspa_rpc_core::{
    GetBlockDagInfoRequest, GetBlockTemplateRequest, GetConnectedPeerInfoRequest, GetCurrentBlockColorRequest, GetInfoRequest,
    GetServerInfoRequest, Notification, RpcHash, RpcRawBlock, SubmitBlockRequest, SubmitBlockResponse, api::rpc::RpcApi,
};
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::sync::watch;
use tokio::time::sleep;
use tracing::{debug, error, info, warn};

const STRATUM_COINBASE_TAG_BYTES: &[u8] = b"RK-Stratum";
const MAX_COINBASE_TAG_SUFFIX_LEN: usize = 64;

fn sanitize_coinbase_tag_suffix(suffix: &str) -> Option<String> {
    let suffix = suffix.trim().trim_start_matches('/');
    if suffix.is_empty() {
        return None;
    }

    let mut out = String::with_capacity(suffix.len().min(MAX_COINBASE_TAG_SUFFIX_LEN));
    for ch in suffix.chars() {
        if out.len() >= MAX_COINBASE_TAG_SUFFIX_LEN {
            break;
        }
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
            out.push(ch);
        } else if ch.is_ascii_whitespace() {
            out.push('_');
        }
    }

    let out = out.trim_matches('_').to_string();
    if out.is_empty() { None } else { Some(out) }
}

fn build_coinbase_tag_bytes(suffix: Option<&str>) -> Vec<u8> {
    let mut tag = STRATUM_COINBASE_TAG_BYTES.to_vec();
    if let Some(suffix) = suffix.and_then(sanitize_coinbase_tag_suffix) {
        tag.push(b'/');
        tag.extend_from_slice(suffix.as_bytes());
    }
    tag
}

#[derive(Clone, Debug, Default)]
pub struct NodeStatusSnapshot {
    pub last_updated: Option<std::time::Instant>,
    pub is_connected: bool,
    pub is_synced: Option<bool>,
    pub network_id: Option<String>,
    pub server_version: Option<String>,
    pub virtual_daa_score: Option<u64>,
    pub block_count: Option<u64>,
    pub header_count: Option<u64>,
    pub difficulty: Option<f64>,
    pub tip_hash: Option<String>,
    pub peers: Option<usize>,
    pub mempool_size: Option<u64>,
}

pub static NODE_STATUS: Lazy<Mutex<NodeStatusSnapshot>> = Lazy::new(|| Mutex::new(NodeStatusSnapshot::default()));

/// Kaspa API client wrapper using RPC client
/// Both use gRPC under the hood, but through an RPC client wrapper abstraction
pub struct KaspaApi {
    client: Arc<GrpcClient>,
    notification_rx: Arc<Mutex<Option<mpsc::UnboundedReceiver<Notification>>>>,
    connected: Arc<Mutex<bool>>,
    coinbase_tag: Vec<u8>,
    scoped_read_only: bool,
    scoped_mining_reward: Option<String>,
}

impl KaspaApi {
    /// Create a new Kaspa API client
    pub async fn new(
        address: String,
        coinbase_tag_suffix: Option<String>,
        mut shutdown_rx: watch::Receiver<bool>,
    ) -> Result<Arc<Self>> {
        info!("Connecting to Kaspa node at {}", address);

        // GrpcClient requires explicit "grpc://" prefix for connection
        // Always add it if not present (avoids unnecessary connection failure)
        let grpc_address = if address.starts_with("grpc://") { address.clone() } else { format!("grpc://{}", address) };

        // Log connection attempt (detailed logs moved to debug)
        debug!("{} {}", LogColors::api("[API]"), LogColors::label("Establishing RPC connection to Kaspa node:"));
        debug!("{} {} {}", LogColors::api("[API]"), LogColors::label("  - Address:"), &grpc_address);
        debug!("{} {} {}", LogColors::api("[API]"), LogColors::label("  - Protocol:"), "gRPC (via RPC client wrapper)");

        let mut attempt: u64 = 0;
        let mut backoff_ms: u64 = 250;

        let client = loop {
            #[allow(clippy::arithmetic_side_effects, reason = "ARITH-SAFETY(COUNTER)")]
            {
                attempt += 1;
            }
            let connect_fut = GrpcClient::connect_with_args(
                NotificationMode::Direct,
                grpc_address.clone(),
                None,
                true,
                None,
                false,
                Some(500_000),
                Default::default(),
            );

            let res = tokio::select! {
                _ = shutdown_rx.wait_for(|v| *v) => {
                    return Err(anyhow::anyhow!("shutdown requested"));
                }
                res = connect_fut => res,
            };

            match res {
                Ok(client) => break Arc::new(client),
                Err(e) => {
                    let backoff = Duration::from_millis(backoff_ms);
                    warn!(
                        "failed to connect to kaspa node at {} (attempt {}): {}, retrying in {:.2}s",
                        grpc_address,
                        attempt,
                        e,
                        backoff.as_secs_f64()
                    );

                    tokio::select! {
                        _ = shutdown_rx.wait_for(|v| *v) => {
                            return Err(anyhow::anyhow!("shutdown requested"));
                        }
                        _ = sleep(backoff) => {}
                    }

                    backoff_ms = (backoff_ms.saturating_mul(2)).min(5_000);
                }
            }
        };

        // Log successful connection (detailed logs moved to debug)
        debug!("{} {}", LogColors::api("[API]"), LogColors::block("RPC Connection Established Successfully"));
        debug!("{} {} {}", LogColors::api("[API]"), LogColors::label("  - Connected to:"), &grpc_address);
        debug!("{} {} {}", LogColors::api("[API]"), LogColors::label("  - Connection Type:"), "gRPC (via RPC client wrapper)");

        // Start the client (no notify needed for Direct mode)
        client.start(None).await;

        // Subscribe to block template notifications
        // Some nodes may take time to accept notification subscriptions; retry until it succeeds.
        // This retry logic with exponential backoff handles transient failures where nodes are not
        // immediately ready to accept subscriptions after connection, preventing tight-looping and log spam.
        let mut attempt: u64 = 0;
        let mut backoff_ms: u64 = 250;
        loop {
            #[allow(clippy::arithmetic_side_effects, reason = "ARITH-SAFETY(COUNTER)")]
            {
                attempt += 1;
            }
            let notify_fut = client.start_notify(ListenerId::default(), NewBlockTemplateScope {}.into());

            let res = tokio::select! {
                _ = shutdown_rx.wait_for(|v| *v) => {
                    return Err(anyhow::anyhow!("shutdown requested"));
                }
                res = notify_fut => res,
            };

            match res {
                Ok(_) => break,
                Err(e) => {
                    let backoff = Duration::from_millis(backoff_ms);
                    warn!(
                        "failed to subscribe to block template notifications (attempt {}): {}, retrying in {:.2}s",
                        attempt,
                        e,
                        backoff.as_secs_f64()
                    );

                    tokio::select! {
                        _ = shutdown_rx.wait_for(|v| *v) => {
                            return Err(anyhow::anyhow!("shutdown requested"));
                        }
                        _ = sleep(backoff) => {}
                    }
                    backoff_ms = (backoff_ms.saturating_mul(2)).min(5_000);
                }
            }
        }

        // Start receiving notifications
        let notification_rx = {
            let receiver = client.notification_channel_receiver();
            // Convert async_channel::Receiver to tokio::sync::mpsc::UnboundedReceiver
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let receiver_clone = receiver.clone();
            tokio::spawn(async move {
                while let Ok(notification) = receiver_clone.recv().await {
                    let _ = tx.send(notification);
                }
            });
            Arc::new(Mutex::new(Some(rx)))
        };

        let coinbase_tag = build_coinbase_tag_bytes(coinbase_tag_suffix.as_deref());
        let api = Arc::new(Self { client, notification_rx, connected: Arc::new(Mutex::new(true)), coinbase_tag, scoped_read_only: false, scoped_mining_reward: None });

        // Start network stats thread
        let api_clone = Arc::clone(&api);
        tokio::spawn(async move {
            api_clone.start_stats_thread().await;
        });

        // Start node status polling thread (for console status display)
        let api_clone = Arc::clone(&api);
        tokio::spawn(async move {
            api_clone.start_node_status_thread().await;
        });

        Ok(api)
    }


    /// Explicit native remote bridge-only attachment. One authenticated client;
    /// the owner checks its identity for every heartbeat. No automatic mining,
    /// wallet access, template retrieval or block submission is authorized here.
    pub async fn new_scoped_bridge_only(
        config: ScopedRpcClientTls,
        expected_network: &str,
        shutdown_rx: watch::Receiver<bool>,
    ) -> Result<Arc<Self>> {
        Self::new_scoped_attachment(config,expected_network,None,shutdown_rx).await
    }

    /// Separate, explicit native controlled mining attachment. No miner starts
    /// here. Admission requires an actual synchronized Testnet10 template for
    /// the approved reward address from the same authenticated RPC client.
    /// This does not change or upgrade any existing observer attachment.
    #[cfg(feature="rkstratum_cpu_miner")]
    pub async fn new_scoped_controlled_mining(
        config:ScopedRpcClientTls,
        approved_reward:String,
        shutdown_rx:watch::Receiver<bool>,
    )->Result<Arc<Self>>{
        Self::scoped_reward_address(&approved_reward)?;
        Self::new_scoped_attachment(config,"testnet-10",Some(approved_reward),shutdown_rx).await
    }

    fn scoped_reward_address(reward:&str)->Result<Address>{
        let address=Address::try_from(reward)
            .map_err(|_|anyhow::anyhow!("scoped mining reward address invalid"))?;
        if !reward.starts_with("kaspatest:")||!address.to_string().starts_with("kaspatest:"){
            return Err(anyhow::anyhow!("scoped mining requires a Testnet reward address"));
        }
        Ok(address)
    }

    async fn new_scoped_attachment(
        config: ScopedRpcClientTls,
        expected_network: &str,
        scoped_mining_reward: Option<String>,
        mut shutdown_rx: watch::Receiver<bool>,
    ) -> Result<Arc<Self>> {
        if expected_network != "testnet-10" {
            return Err(anyhow::anyhow!("scoped bridge-only supports qualified Testnet10 only"));
        }
        let client = tokio::select! {
            _ = shutdown_rx.wait_for(|v| *v) => return Err(anyhow::anyhow!("shutdown requested")),
            result = tokio::time::timeout(Duration::from_secs(5), GrpcClient::connect_scoped(config)) => {
                result.map_err(|_| anyhow::anyhow!("scoped bridge connection timed out"))?
                    .map_err(|_| anyhow::anyhow!("scoped bridge authentication refused"))?
            }
        };
        client.start(None).await;
        let admission: Result<()> = tokio::select! {
            _ = shutdown_rx.wait_for(|v| *v) => Err(anyhow::anyhow!("shutdown requested")),
            result = tokio::time::timeout(Duration::from_secs(5), async {
                let info = client.get_server_info().await?;
                if info.network_id.to_string() != expected_network {
                    return Err(anyhow::anyhow!("scoped bridge RPC network identity mismatch"));
                }
                client.start_notify(ListenerId::default(), NewBlockTemplateScope {}.into()).await?;
                if let Some(reward)=scoped_mining_reward.as_deref(){
                    if !info.is_synced{return Err(anyhow::anyhow!("scoped mining requires synchronized Testnet10"));}
                    let address=Self::scoped_reward_address(reward)?;
                    let template=client.get_block_template_call(None,GetBlockTemplateRequest::new(
                        address,build_coinbase_tag_bytes(None))).await
                        .map_err(|_|anyhow::anyhow!("scoped mining template permission not verified"))?;
                    if !template.is_synced{return Err(anyhow::anyhow!("scoped mining template not synchronized"));}
                    // Do not mine, publish or retain this admission template.
                }
                Ok::<(), anyhow::Error>(())
            }) => result.unwrap_or_else(|_| Err(anyhow::anyhow!("scoped bridge RPC attestation timed out"))),
        };
        if let Err(error) = admission {
            let _ = tokio::time::timeout(Duration::from_secs(3), client.disconnect()).await;
            return Err(error);
        }

        // No miner consumes block notifications in this qualified read-only mode.
        // Drain, do not retain, the native notification stream. The owning Tokio
        // runtime and watch receiver terminate this task on shutdown.
        let receiver = client.notification_channel_receiver();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = shutdown_rx.wait_for(|v| *v) => break,
                    result = receiver.recv() => if result.is_err() { break; },
                }
            }
        });
        if scoped_mining_reward.is_some(){
            info!("Native scoped Testnet10 controlled mining attachment admitted; engines not started");
        }else{
            info!("Native scoped Testnet10 bridge RPC subscription ready; mining disabled");
        }
        Ok(Arc::new(Self {
            client: Arc::new(client),
            notification_rx: Arc::new(Mutex::new(None)),
            connected: Arc::new(Mutex::new(true)),
            coinbase_tag: build_coinbase_tag_bytes(None),
            scoped_read_only: scoped_mining_reward.is_none(),
            scoped_mining_reward,
        }))
    }

    /// Attest the exact attached client. A second RPC client is not evidence
    /// of this bridge's own attachment.
    pub async fn scoped_server_info(&self) -> Result<(String, bool)> {
        if !self.scoped_read_only && self.scoped_mining_reward.is_none() {
            return Err(anyhow::anyhow!("not a scoped attachment"));
        }
        let info = self.client.get_server_info().await?;
        Ok((info.network_id.to_string(), info.is_synced))
    }

    pub async fn stop_scoped_bridge_only(&self) -> Result<()> {
        if !self.scoped_read_only {
            return Err(anyhow::anyhow!("not a scoped bridge-only attachment"));
        }
        self.stop_scoped_attachment().await
    }

    #[cfg(feature="rkstratum_cpu_miner")]
    pub async fn stop_scoped_controlled_mining(&self)->Result<()>{
        if self.scoped_mining_reward.is_none(){return Err(anyhow::anyhow!("not a scoped controlled mining attachment"));}
        self.stop_scoped_attachment().await
    }

    async fn stop_scoped_attachment(&self)->Result<()>{
        *self.connected.lock() = false;
        tokio::time::timeout(Duration::from_secs(3), self.client.disconnect())
            .await.map_err(|_| anyhow::anyhow!("scoped bridge disconnect timed out"))??;
        Ok(())
    }

    /// Start network stats thread
    /// Fetches network stats every 30 seconds and records them in Prometheus
    async fn start_stats_thread(self: Arc<Self>) {
        use crate::prom::record_network_stats;
        use kaspa_rpc_core::{EstimateNetworkHashesPerSecondRequest, GetBlockDagInfoRequest};

        let mut interval = tokio::time::interval(Duration::from_secs(30));
        loop {
            interval.tick().await;

            // Get block DAG info
            // GetBlockDagInfoRequest is a unit struct, construct directly
            let dag_response = match self.client.get_block_dag_info_call(None, GetBlockDagInfoRequest {}).await {
                Ok(r) => r,
                Err(e) => {
                    warn!("failed to get network hashrate from kaspa, prom stats will be out of date: {}", e);
                    continue;
                }
            };

            // Get tip hash (first one)
            // tip_hashes is Vec<Hash> in the response (already parsed)
            let tip_hash = match dag_response.tip_hashes.first() {
                Some(hash) => Some(*hash), // Clone the Hash
                None => {
                    warn!("no tip hashes available for network hashrate estimation");
                    continue;
                }
            };

            // Estimate network hashes per second
            // new(window_size: u32, start_hash: Option<RpcHash>)
            // RpcHash is the same as Hash, so we can use tip_hash directly
            let hashrate_response = match self
                .client
                .estimate_network_hashes_per_second_call(None, EstimateNetworkHashesPerSecondRequest::new(1000, tip_hash))
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    warn!("failed to get network hashrate from kaspa, prom stats will be out of date: {}", e);
                    continue;
                }
            };

            // Record network stats
            record_network_stats(hashrate_response.network_hashes_per_second, dag_response.block_count, dag_response.difficulty);
        }
    }

    async fn start_node_status_thread(self: Arc<Self>) {
        let mut interval = tokio::time::interval(Duration::from_secs(10));
        loop {
            interval.tick().await;

            let connected = self.client.is_connected();

            let server_info_fut = self.client.get_server_info_call(None, GetServerInfoRequest {});
            let dag_info_fut = self.client.get_block_dag_info_call(None, GetBlockDagInfoRequest {});
            let peers_fut = self.client.get_connected_peer_info_call(None, GetConnectedPeerInfoRequest {});
            let info_fut = self.client.get_info_call(None, GetInfoRequest {});

            let (server_info, dag_info, peers_info, info_resp) = tokio::join!(server_info_fut, dag_info_fut, peers_fut, info_fut);

            let mut snapshot = NODE_STATUS.lock();
            snapshot.last_updated = Some(std::time::Instant::now());
            snapshot.is_connected = connected;

            if let Ok(server_info) = server_info {
                snapshot.is_synced = Some(server_info.is_synced);
                snapshot.network_id = Some(format!("{:?}", server_info.network_id));
                snapshot.server_version = Some(server_info.server_version);
                snapshot.virtual_daa_score = Some(server_info.virtual_daa_score);
            }

            if let Ok(dag) = dag_info {
                snapshot.block_count = Some(dag.block_count);
                snapshot.header_count = Some(dag.header_count);
                snapshot.difficulty = Some(dag.difficulty);
                snapshot.tip_hash = dag.tip_hashes.first().map(|h| format!("{}", h));
                if snapshot.virtual_daa_score.is_none() {
                    snapshot.virtual_daa_score = Some(dag.virtual_daa_score);
                }
                if snapshot.network_id.is_none() {
                    snapshot.network_id = Some(format!("{:?}", dag.network));
                }
            }

            if let Ok(peers) = peers_info {
                snapshot.peers = Some(peers.peer_info.len());
            }

            if let Ok(info) = info_resp {
                snapshot.mempool_size = Some(info.mempool_size);
                if snapshot.server_version.is_none() {
                    snapshot.server_version = Some(info.server_version);
                }
            }
        }
    }

    async fn require_scoped_mining_ready(&self)->Result<()>{
        if self.scoped_mining_reward.is_some(){
            if !self.is_connected()||!matches!(tokio::time::timeout(Duration::from_secs(2),self.client.get_server_info()).await,
                Ok(Ok(info)) if info.network_id.to_string()=="testnet-10"&&info.is_synced){
                return Err(anyhow::anyhow!("scoped mining lost authenticated synchronized Testnet10"));
            }
        }
        Ok(())
    }

    /// Submit a block
    pub async fn submit_block(&self, block: Block) -> Result<SubmitBlockResponse> {
        if self.scoped_read_only {
            return Err(anyhow::anyhow!("block submission forbidden for scoped bridge-only"));
        }
        self.require_scoped_mining_ready().await?;
        use kaspa_consensus_core::hashing::header;
        let hash = header::hash(&block.header);
        if block.header.hash != hash {
            return Err(anyhow::anyhow!("Unfinalized block header; local submission denied"));
        }
        let _reservation = crate::kgw_block_policy::reserve_block(hash.to_string())?;
        let rpc_block: RpcRawBlock = (&block).into();
        // No automatic retry. A transport failure or cancellation may follow
        // successful remote receipt. Keep the process-local identity reserved.
        let result = self.client.submit_block_call(None, SubmitBlockRequest::new(rpc_block, false))
            .await.context("Block submission result unavailable");
        match &result {
            Ok(response) if response.report.is_success() => info!("Block accepted by node: {hash}"),
            Ok(response) => warn!("Node returned a rejection report for {hash}: {:?}", response.report),
            Err(_) => warn!("No confirmed node response for block {hash}; outcome unknown"),
        }
        // Preserve typed rejection reports for CPU, CUDA and external shares.
        // No detached tip-hash query: the bounded confirmation owner observes
        // the result separately; presence in tips is not a reward receipt.
        result
    }

    /// Wait for node to sync
    async fn wait_for_sync(&self) -> Result<()> {
        loop {
            match self.client.get_sync_status().await {
                Ok(is_synced) => {
                    if is_synced {
                        break;
                    }
                }
                Err(e) => {
                    debug!("failed to get sync status: {}, retrying...", e);
                }
            }

            sleep(Duration::from_secs(10)).await;
        }

        Ok(())
    }

    pub async fn wait_for_sync_with_shutdown(&self, mut shutdown_rx: watch::Receiver<bool>) -> Result<()> {
        debug!("checking kaspad sync state");

        loop {
            let sync_fut = self.client.get_sync_status();
            let sync_res = tokio::select! {
                _ = shutdown_rx.wait_for(|v| *v) => {
                    return Err(anyhow::anyhow!("shutdown requested"));
                }
                res = sync_fut => res,
            };

            match sync_res {
                Ok(is_synced) => {
                    if is_synced {
                        debug!("kaspad synced, starting server");
                        break;
                    }
                }
                Err(e) => {
                    warn!("failed to get sync status: {}, retrying...", e);
                }
            }

            warn!("Kaspa is not synced, waiting for sync before starting bridge");

            tokio::select! {
                _ = shutdown_rx.wait_for(|v| *v) => {
                    return Err(anyhow::anyhow!("shutdown requested"));
                }
                _ = sleep(Duration::from_secs(10)) => {}
            }
        }

        Ok(())
    }

    /// Check if connected
    pub fn is_connected(&self) -> bool {
        *self.connected.lock() && ((!self.scoped_read_only && self.scoped_mining_reward.is_none()) || self.client.is_connected())
    }

    /// Get block template for a client
    #[cfg(feature = "rkstratum_cpu_miner")]
    pub async fn is_synced_for_cuda_mining(&self) -> Result<bool> {
        if self.scoped_read_only{return Ok(false);}
        if self.scoped_mining_reward.is_some(){return self.is_verified_synced_testnet10().await;}
        Ok(self.client.get_sync_status().await?)
    }
    /// Read from the exact attached RPC client, not a frontend endpoint or flag.
    pub async fn is_verified_synced_testnet10(&self) -> Result<bool> {
        if self.scoped_read_only { return Ok(false); }
        if self.scoped_mining_reward.is_some()&&!self.is_connected(){return Ok(false);}
        let info=self.client.get_server_info().await?;
        Ok(info.network_id.to_string()=="testnet-10"&&info.is_synced)
    }

    pub async fn get_block_template(&self, wallet_addr: &str, _remote_app: &str, _canxium_addr: &str) -> Result<Block> {
        if self.scoped_read_only {
            return Err(anyhow::anyhow!("mining templates forbidden for scoped bridge-only"));
        }
        if let Some(reward)=self.scoped_mining_reward.as_deref(){
            if wallet_addr!=reward||!matches!(_remote_app,"internal"|"kgw-cuda-internal"){
                return Err(anyhow::anyhow!("scoped mining template caller or approved reward mismatch"));
            }
            self.require_scoped_mining_ready().await?;
        }
        // Retry up to 3 times if we get "Odd number of digits" error
        // This error can occur if the block template has malformed hash fields
        let max_retries = 3;
        let mut last_error = None;

        for attempt in 0..max_retries {
            // Parse wallet address each time (in case Address doesn't implement Clone)
            let address =
                Address::try_from(wallet_addr).map_err(|e| anyhow::anyhow!("Could not decode address {}: {}", wallet_addr, e))?;

            // Request block template using RPC client wrapper
            let response = match self
                .client
                .get_block_template_call(None, GetBlockTemplateRequest::new(address, self.coinbase_tag.clone()))
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    if attempt < max_retries - 1 {
                        #[allow(clippy::arithmetic_side_effects, reason = "attempt is in 0..3, so attempt + 1 <= 3.")]
                        {
                            warn!("Failed to get block template (attempt {}/{}): {}, retrying...", attempt + 1, max_retries, e);
                        }
                        #[allow(
                            clippy::arithmetic_side_effects,
                            reason = "attempt is in 0..3, so the backoff is at most 300 milliseconds."
                        )]
                        {
                            sleep(Duration::from_millis(100 * (attempt + 1) as u64)).await;
                        }
                        continue;
                    }
                    return Err(anyhow::anyhow!("Failed to get block template after {} attempts: {}", max_retries, e));
                }
            };

            if (self.scoped_mining_reward.is_some()||matches!(_remote_app, "internal" | "kgw-cuda-internal")) && !response.is_synced {
                return Err(anyhow::anyhow!("Internal mining requires a synchronized template"));
            }
            // Get RPC block from response
            let rpc_block = response.block;

            // Convert RpcRawBlock to Block
            // The RpcRawBlock contains the block data that we need to convert
            // The "Odd number of digits" error can occur here if hash fields have malformed hex strings
            match Block::try_from(rpc_block) {
                Ok(block) => {
                    // Validate that we can serialize the block header
                    // This catches "Odd number of digits" errors early
                    // Convert error to String immediately to avoid Send issues
                    let serialize_result = crate::hasher::serialize_block_header(&block).map_err(|e| e.to_string());

                    match serialize_result {
                        Ok(_) => {
                            return Ok(block);
                        }
                        Err(error_str) => {
                            if error_str.contains("Odd number of digits") {
                                last_error = Some(format!("Block has malformed hash field: {}", error_str));
                                if attempt < max_retries - 1 {
                                    #[allow(clippy::arithmetic_side_effects, reason = "attempt is in 0..3, so attempt + 1 <= 3.")]
                                    {
                                        warn!(
                                            "Block template has malformed hash field (attempt {}/{}), retrying...",
                                            attempt + 1,
                                            max_retries
                                        );
                                    }
                                    #[allow(
                                        clippy::arithmetic_side_effects,
                                        reason = "attempt is in 0..3, so the backoff is at most 300 milliseconds."
                                    )]
                                    {
                                        sleep(Duration::from_millis(100 * (attempt + 1) as u64)).await;
                                    }
                                    continue;
                                }
                            }
                            // If it's a different error, return it
                            return Err(anyhow::anyhow!("Failed to serialize block header: {}", error_str));
                        }
                    }
                }
                Err(e) => {
                    let error_str = format!("{:?}", e);
                    last_error = Some(error_str.clone());
                    if error_str.contains("Odd number of digits") && attempt < max_retries - 1 {
                        #[allow(clippy::arithmetic_side_effects, reason = "attempt is in 0..3, so attempt + 1 <= 3.")]
                        {
                            warn!(
                                "Block conversion failed with 'Odd number of digits' error (attempt {}/{}), retrying...",
                                attempt + 1,
                                max_retries
                            );
                        }
                        #[allow(
                            clippy::arithmetic_side_effects,
                            reason = "attempt is in 0..3, so the backoff is at most 300 milliseconds."
                        )]
                        {
                            sleep(Duration::from_millis(100 * (attempt + 1) as u64)).await;
                        }
                        continue;
                    }
                    // If the error contains "Odd number of digits", provide more context
                    if error_str.contains("Odd number of digits") {
                        return Err(anyhow::anyhow!(
                            "Failed to convert RPC block to Block after {} attempts: {} - This usually indicates a malformed hash field in the block template from the Kaspa node. The block may have a hash with an odd-length hex string.",
                            max_retries,
                            error_str
                        ));
                    } else {
                        return Err(anyhow::anyhow!("Failed to convert RPC block to Block: {}", error_str));
                    }
                }
            }
        }

        // Should never reach here, but handle it just in case
        Err(anyhow::anyhow!("Failed to get valid block template after {} attempts: {:?}", max_retries, last_error))
    }

    /// Get balances by addresses (for Prometheus metrics)
    pub async fn get_balances_by_addresses(&self, addresses: &[String]) -> Result<Vec<(String, u64)>> {
        if self.scoped_read_only||self.scoped_mining_reward.is_some(){
            return Err(anyhow::anyhow!("wallet queries forbidden for scoped RPC attachment"));
        }
        let parsed_addresses: Result<Vec<Address>, _> = addresses.iter().map(|addr| Address::try_from(addr.as_str())).collect();

        let addresses = parsed_addresses.map_err(|e| anyhow::anyhow!("Failed to parse addresses: {:?}", e))?;

        let utxos = self
            .client
            .get_utxos_by_addresses_call(None, kaspa_rpc_core::GetUtxosByAddressesRequest::new(addresses))
            .await
            .context("Failed to get UTXOs by addresses")?;

        // Calculate balances from UTXOs
        // Group entries by address
        let mut balance_map: HashMap<String, u64> = HashMap::new();
        for entry in utxos.entries {
            if let Some(address) = entry.address {
                let addr_str = address.to_string();
                let amount = entry.utxo_entry.amount;
                let balance = balance_map.entry(addr_str).or_insert(0);
                *balance = balance.checked_add(amount).context("address balance exceeds u64::MAX")?;
            }
        }
        let balances: Vec<(String, u64)> = balance_map.into_iter().collect();

        Ok(balances)
    }

    pub async fn get_current_block_color(&self, block_hash: &str) -> Result<bool> {
        if self.scoped_read_only{return Err(anyhow::anyhow!("block confirmation forbidden for scoped observer"));}
        self.require_scoped_mining_ready().await?;
        let hash = RpcHash::from_str(block_hash).context("Failed to parse block hash")?;
        let resp = self
            .client
            .get_current_block_color_call(None, GetCurrentBlockColorRequest { hash })
            .await
            .context("Failed to query current block color")?;
        Ok(resp.blue)
    }

    /// Start listening for block template notifications
    /// Uses RegisterForNewBlockTemplateNotifications with ticker fallback
    /// This provides immediate notifications when new blocks are available, with polling as fallback
    pub async fn start_block_template_listener<F>(self: Arc<Self>, block_wait_time: Duration, mut block_cb: F) -> Result<()>
    where
        F: FnMut() + Send + 'static,
    {
        let mut rx = self.notification_rx.lock().take().ok_or_else(|| anyhow::anyhow!("Notification receiver already taken"))?;

        let api_clone = Arc::clone(&self);
        tokio::spawn(async move {
            let mut restart_channel = true;
            let mut ticker = tokio::time::interval(block_wait_time);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

            loop {
                // Check sync state and reconnect if needed
                if let Err(e) = api_clone.wait_for_sync().await {
                    error!("error checking kaspad sync state, attempting reconnect: {}", e);
                    // Note: gRPC client handles reconnection automatically, but we log it
                    // In Go, reconnect() is called explicitly, but Rust gRPC handles it
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    restart_channel = true;
                }

                // Re-register for notifications if needed
                if restart_channel {
                    // In Go, RegisterForNewBlockTemplateNotifications is called here when restartChannel is true
                    // In Rust, we already subscribed in new(), and the notification channel persists
                    // If the connection is lost, the gRPC client handles reconnection automatically
                    // The notification subscription should be maintained by the gRPC client
                    // If notifications stop working, we'll fall back to ticker polling
                    restart_channel = false;
                }

                // Wait for either notification or ticker timeout
                tokio::select! {
                    // Notification received
                    notification_result = rx.recv() => {
                        match notification_result {
                            Some(Notification::NewBlockTemplate(_)) => {
                                // Drain any additional notifications
                                while rx.try_recv().is_ok() {}

                                // Call callback
                                block_cb();

                                // Reset ticker
                                ticker = tokio::time::interval(block_wait_time);
                                ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                            }
                            Some(_) => {
                                // Other notification types - ignore
                            }
                            None => {
                                // Channel closed - exit loop
                                warn!("Block template notification channel closed");
                                break;
                            }
                        }
                    }
                    // Ticker timeout - manually check for new blocks
                    _ = ticker.tick() => {
                        block_cb();
                    }
                }
            }
        });

        Ok(())
    }

    pub async fn start_block_template_listener_with_shutdown<F>(
        self: Arc<Self>,
        block_wait_time: Duration,
        mut shutdown_rx: watch::Receiver<bool>,
        mut block_cb: F,
    ) -> Result<()>
    where
        F: FnMut() + Send + 'static,
    {
        let mut rx = self.notification_rx.lock().take().ok_or_else(|| anyhow::anyhow!("Notification receiver already taken"))?;

        let api_clone = Arc::clone(&self);
        tokio::spawn(async move {
            let mut restart_channel = true;
            let mut ticker = tokio::time::interval(block_wait_time);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

            loop {
                if *shutdown_rx.borrow() {
                    break;
                }

                if let Err(e) = api_clone.wait_for_sync().await {
                    error!("error checking kaspad sync state, attempting reconnect: {}", e);
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    restart_channel = true;
                }

                if restart_channel {
                    restart_channel = false;
                }

                tokio::select! {
                    _ = shutdown_rx.changed() => {
                        if *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    notification_result = rx.recv() => {
                        match notification_result {
                            Some(Notification::NewBlockTemplate(_)) => {
                                while rx.try_recv().is_ok() {}
                                block_cb();
                                ticker = tokio::time::interval(block_wait_time);
                                ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                            }
                            Some(_) => {}
                            None => {
                                warn!("Block template notification channel closed");
                                break;
                            }
                        }
                    }
                    _ = ticker.tick() => {
                        block_cb();
                    }
                }
            }
        });

        Ok(())
    }
}

#[async_trait::async_trait]
impl KaspaApiTrait for KaspaApi {
    async fn get_block_template(
        &self,
        wallet_addr: &str,
        _remote_app: &str,
        _canxium_addr: &str,
    ) -> Result<Block, Box<dyn std::error::Error + Send + Sync>> {
        KaspaApi::get_block_template(self, wallet_addr, "", "").await.map_err(|e| {
            let error_msg = e.to_string();
            Box::new(std::io::Error::other(error_msg)) as Box<dyn std::error::Error + Send + Sync>
        })
    }

    async fn submit_block(
        &self,
        block: Block,
    ) -> Result<kaspa_rpc_core::SubmitBlockResponse, Box<dyn std::error::Error + Send + Sync>> {
        KaspaApi::submit_block(self, block)
            .await
            .map_err(|e| Box::new(std::io::Error::other(e.to_string())) as Box<dyn std::error::Error + Send + Sync>)
    }

    async fn get_balances_by_addresses(
        &self,
        addresses: &[String],
    ) -> Result<Vec<(String, u64)>, Box<dyn std::error::Error + Send + Sync>> {
        KaspaApi::get_balances_by_addresses(self, addresses)
            .await
            .map_err(|e| Box::new(std::io::Error::other(e.to_string())) as Box<dyn std::error::Error + Send + Sync>)
    }

    async fn get_current_block_color(&self, block_hash: &str) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
        KaspaApi::get_current_block_color(self, block_hash)
            .await
            .map_err(|e| Box::new(std::io::Error::other(e.to_string())) as Box<dyn std::error::Error + Send + Sync>)
    }
}
