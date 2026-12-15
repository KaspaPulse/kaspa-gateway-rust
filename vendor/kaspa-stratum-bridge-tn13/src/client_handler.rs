use crate::{
    hasher::{calculate_target, generate_iceriver_job_params, generate_job_header, generate_large_job_params, serialize_block_header},
    jsonrpc_event::JsonRpcEvent,
    mining_state::{GetMiningState, Job, valid_job_difficulty},
    prom::*,
    share_handler::{KaspaApiTrait, ShareHandler},
    stratum_context::StratumContext,
};
use parking_lot::Mutex;
use regex::Regex;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::{Duration, Instant};
use tracing::{debug, error, warn};

static BIG_JOB_REGEX: once_cell::sync::Lazy<Regex> = once_cell::sync::Lazy::new(|| Regex::new(r".*(BzMiner|IceRiverMiner).*").unwrap());

const BALANCE_DELAY: Duration = Duration::from_secs(60);
const CLIENT_TIMEOUT: Duration = Duration::from_secs(20);

static GLOBAL_NEXT_EXTRANONCE: AtomicI32 = AtomicI32::new(0);

fn take_extranonce(counter: &AtomicI32, max: i32) -> i32 {
    let mut current = counter.load(Ordering::SeqCst);
    loop {
        let next = if current < max { current + 1 } else { 0 };
        match counter.compare_exchange_weak(current, next, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(previous) => return previous,
            Err(actual) => current = actual,
        }
    }
}

#[cfg(test)]
mod counter_regression {
    use super::*;
    #[test]
    fn concurrent_allocations_and_rollover() {
        let c = AtomicI32::new(0);
        let mut ids = std::thread::scope(|scope| {
            let handles: Vec<_> =
                (0..8).map(|_| scope.spawn(|| (0..8192).map(|_| take_extranonce(&c, 65535)).collect::<Vec<_>>())).collect();
            handles.into_iter().flat_map(|h| h.join().unwrap()).collect::<Vec<_>>()
        });
        ids.sort_unstable();
        assert_eq!(ids, (0..=65535).collect::<Vec<_>>());
        assert_eq!(take_extranonce(&c, 65535), 0);
    }
}

pub struct ClientHandler {
    clients: Arc<Mutex<HashMap<i32, Arc<StratumContext>>>>,
    client_counter: AtomicI32,
    // The handler owns only read-only template and balance work. Submissions
    // and confirmation policy have their own lifetimes and are never enqueued.
    refreshes: Mutex<Option<tokio::task::JoinSet<()>>>,
    min_share_diff: f64,
    _extranonce_size: i8, // Kept for backward compatibility, but now auto-detected per client
    _max_extranonce: i32, // Kept for backward compatibility
    last_template_time: Arc<Mutex<Instant>>,
    last_balance_check: Arc<Mutex<Instant>>,
    share_handler: Arc<ShareHandler>,
    instance_id: String, // Instance identifier for logging
}

impl ClientHandler {
    pub fn new(share_handler: Arc<ShareHandler>, min_share_diff: f64, extranonce_size: i8, instance_id: String) -> Self {
        let max_extranonce = if extranonce_size > 0 { (2_f64.powi(8 * extranonce_size.min(3) as i32) - 1.0) as i32 } else { 0 };

        Self {
            clients: Arc::new(Mutex::new(HashMap::new())),
            client_counter: AtomicI32::new(1),
            refreshes: Mutex::new(Some(tokio::task::JoinSet::new())),
            min_share_diff,
            _extranonce_size: extranonce_size,
            _max_extranonce: max_extranonce,
            last_template_time: Arc::new(Mutex::new(Instant::now())),
            last_balance_check: Arc::new(Mutex::new(Instant::now())),
            share_handler,
            instance_id,
        }
    }

    pub fn on_connect(&self, ctx: Arc<StratumContext>) {
        ctx.extranonce.lock().clear();
        // Zero denotes an unregistered client. Serialize allocation with
        // insertion so rollover skips all currently active identifiers.
        let mut clients = self.clients.lock();
        let mut idx = self.client_counter.load(Ordering::Relaxed);
        while clients.contains_key(&idx) {
            idx = idx.checked_add(1).unwrap_or(1);
        }
        self.client_counter.store(idx.checked_add(1).unwrap_or(1), Ordering::Relaxed);
        ctx.set_id(idx);
        clients.insert(idx, Arc::clone(&ctx));
        drop(clients);

        debug!(client_id = idx, "[CONNECTION] Client connected");
        // Authorization already invokes sync_worker_prom_metrics. A delayed
        // retry would retain the socket and could resurrect a closed session.
    }

    /// Sync Prometheus session metrics for an authorized worker (hashrate/uptime labels).
    pub fn sync_worker_prom_metrics(&self, ctx: &StratumContext) {
        if ctx.wallet_addr.lock().is_empty() {
            return;
        }
        self.share_handler.get_create_stats(ctx);
    }

    /// Assign extranonce to a client based on detected miner type
    /// Called from handle_subscribe after miner type is detected
    pub fn assign_extranonce_for_miner(&self, ctx: &StratumContext, remote_app: &str) {
        // Detect miner type and determine required extranonce size
        // Bitmain (GodMiner) requires extranonce_size = 0 (no extranonce)
        // IceRiver, BzMiner, Goldshell require extranonce_size = 2
        let remote_app_lower = remote_app.to_lowercase();
        let is_bitmain =
            remote_app_lower.contains("godminer") || remote_app_lower.contains("bitmain") || remote_app_lower.contains("antminer");

        let required_extranonce_size = if is_bitmain { 0 } else { 2 };

        let extranonce = if required_extranonce_size > 0 {
            // Calculate max extranonce for size 2
            let max_extranonce = (2_f64.powi(16) - 1.0) as i32; // 2 bytes = 16 bits = 65535

            let extranonce_val = take_extranonce(&GLOBAL_NEXT_EXTRANONCE, max_extranonce);
            if extranonce_val >= max_extranonce {
                warn!("wrapped extranonce! new clients may be duplicating work...");
            }

            format!("{:0width$x}", extranonce_val, width = (required_extranonce_size * 2) as usize)
        } else {
            String::new()
        };
        *ctx.extranonce.lock() = extranonce;
        debug!(client_id = ?ctx.id(), bytes = required_extranonce_size, "[AUTO-EXTRANONCE] Assigned");
    }

    pub fn on_disconnect(&self, ctx: &StratumContext) {
        ctx.disconnect();
        let Some(id) = ctx.id() else {
            return;
        };
        let mut clients = self.clients.lock();
        if !clients.get(&id).is_some_and(|live| Arc::ptr_eq(&live.id, &ctx.id)) {
            return;
        }
        clients.remove(&id);
        drop(clients);
        let wallet_addr = ctx.wallet_addr.lock().clone();
        let worker_name = ctx.worker_name.lock().clone();
        let remote_app = ctx.remote_app.lock().clone();

        let is_unauthed = wallet_addr.is_empty() && worker_name.is_empty();
        if !is_unauthed {
            record_disconnect(&WorkerContext::from_stratum(&self.instance_id, ctx, &remote_app));
        }
    }

    fn spawn_refresh(&self, task: impl std::future::Future<Output = ()> + Send + 'static) {
        let mut slot = self.refreshes.lock();
        let Some(set) = slot.as_mut() else {
            return;
        };
        while let Some(result) = set.try_join_next() {
            if result.is_err_and(|err| err.is_panic()) {
                warn!("Background refresh ended unexpectedly");
            }
        }
        set.spawn(task);
    }

    fn spawn_job(&self, client: Arc<StratumContext>, job: impl std::future::Future<Output = ()> + Send + 'static) {
        // Suppress overlapping jobs at admission, before any task allocation.
        let Some(permit) = client.state.try_dispatch() else {
            return;
        };
        self.spawn_refresh(async move {
            let _permit = permit;
            tokio::select! {
                biased;
                _ = client.disconnected() => {}
                _ = job => {}
            }
        });
    }

    // Close admission first. No parking_lot guard can cross a join await.
    pub(crate) async fn shutdown(&self) {
        let tasks = self.refreshes.lock().take();
        self.disconnect_all();
        if let Some(mut tasks) = tasks {
            tasks.abort_all();
            while let Some(result) = tasks.join_next().await {
                if result.is_err_and(|err| err.is_panic()) {
                    warn!("Background refresh ended unexpectedly during shutdown");
                }
            }
        }
    }

    pub fn disconnect_all(&self) {
        let clients = std::mem::take(&mut *self.clients.lock());
        for client in clients.into_values() {
            client.disconnect();
        }
        if let Some(set) = self.refreshes.lock().as_mut() {
            set.abort_all();
        }
    }

    /// Send an immediate job to a specific client (for use after authorization)
    /// This ensures IceRiver and other ASICs get a job immediately, not waiting for polling
    pub async fn send_immediate_job_to_client<T: KaspaApiTrait + Send + Sync + ?Sized + 'static>(
        &self,
        client: Arc<StratumContext>,
        kaspa_api: Arc<T>,
    ) {
        if client.wallet_addr.lock().is_empty() {
            return;
        }

        if !client.connected() {
            debug!("send_immediate_job: client {} not connected, skipping", client.id().unwrap_or_default());
            return;
        }

        let client_clone = Arc::clone(&client);
        let kaspa_api_clone = Arc::clone(&kaspa_api);
        let share_handler = Arc::clone(&self.share_handler);
        let min_diff = self.min_share_diff;
        let instance_id = self.instance_id.clone();

        self.spawn_job(client, async move {
            let state = GetMiningState(&client_clone);
            if !client_clone.connected() {
                return;
            }

            // Get client info
            let (wallet_addr, remote_app, canxium_addr) = {
                let wallet = client_clone.wallet_addr.lock().clone();
                let app = client_clone.remote_app.lock().clone();
                let canx = client_clone.canxium_addr.lock().clone();
                (wallet, app, canx)
            };

            debug!(
                "send_immediate_job: fetching block template for client {} wallet_bytes={}",
                client_clone.id().unwrap_or_default(),
                wallet_addr.len()
            );

            // Get block template
            let template_result = match tokio::time::timeout(
                Duration::from_secs(10),
                kaspa_api_clone.get_block_template(&wallet_addr, &remote_app, &canxium_addr),
            )
            .await
            {
                Ok(result) => result,
                Err(_) => {
                    warn!("Block template fetch timed out");
                    return;
                }
            };

            let block = match template_result {
                Ok(block) => {
                    debug!("send_immediate_job: successfully fetched block template for client {}", client_clone.id().unwrap_or_default());

                    // === LOG NEW BLOCK TEMPLATE HEADER === (moved to debug level)
                    debug!("=== NEW BLOCK TEMPLATE RECEIVED ===");
                    debug!("  blue_score: {}", block.header.blue_score);
                    debug!("  bits: {} (0x{:08x})", block.header.bits, block.header.bits);
                    debug!("  timestamp: {}", block.header.timestamp);
                    debug!("  version: {}", block.header.version);
                    debug!("  daa_score: {}", block.header.daa_score);

                    // Track and log what changed from previous header
                    if let Some(old_header) = state.get_last_header() {
                        debug!("=== HEADER CHANGES ===");
                        debug!("  blue_score_changed: {}", old_header.blue_score != block.header.blue_score);
                        debug!("    old: {}, new: {}", old_header.blue_score, block.header.blue_score);
                        debug!("  bits_changed: {}", old_header.bits != block.header.bits);
                        debug!("    old: 0x{:08x}, new: 0x{:08x}", old_header.bits, block.header.bits);
                        debug!("  timestamp_changed: {}", old_header.timestamp != block.header.timestamp);
                        debug!("    delta: {} ms", (block.header.timestamp as i64).saturating_sub(old_header.timestamp as i64));
                        debug!("  daa_score_changed: {}", old_header.daa_score != block.header.daa_score);
                        debug!("  version_changed: {}", old_header.version != block.header.version);
                    } else {
                        debug!("=== FIRST HEADER === (no previous header to compare)");
                    }

                    // Store this header for next comparison
                    state.set_last_header((*block.header).clone());

                    block
                }
                Err(e) => {
                    if e.to_string().contains("Could not decode address") {
                        record_worker_error(&instance_id, &wallet_addr, crate::errors::ErrorShortCode::InvalidAddressFmt.as_str());
                        error!("send_immediate_job: failed fetching block template category=INVALID_ADDRESS");
                        client_clone.disconnect();
                    } else {
                        record_worker_error(&instance_id, &wallet_addr, crate::errors::ErrorShortCode::FailedBlockFetch.as_str());
                        error!("send_immediate_job: failed fetching block template category=FETCH_REJECTED");
                    }
                    return;
                }
            };

            // Calculate target
            let big_diff = calculate_target(block.header.bits as u64);
            state.set_big_diff(big_diff);

            // Serialize header - now returns Hash type directly
            // The "Odd number of digits" error typically indicates a malformed hex string
            // in one of the hash fields. This can happen if the block data from the node
            // contains an invalid hash representation.
            let pre_pow_hash = match serialize_block_header(&block) {
                Ok(h) => h,
                Err(e) => {
                    let error_msg = e.to_string();
                    record_worker_error(&instance_id, &wallet_addr, crate::errors::ErrorShortCode::BadDataFromMiner.as_str());
                    error!("send_immediate_job: failed to serialize block header: {}", error_msg);

                    // Log block header details for debugging
                    debug!("Block header version: {}", block.header.version);
                    debug!("Block header timestamp: {}", block.header.timestamp);
                    debug!("Block header bits: {}", block.header.bits);

                    // Skip this block and continue - the next block template should work
                    return;
                }
            };

            let initial = !state.is_initialized();
            let difficulty = if initial {
                let mut diff = crate::hasher::KaspaDiff::new();
                diff.set_diff_value_for_miner(min_diff, &remote_app);
                diff
            } else {
                let Some(diff) = state.stratum_diff() else {
                    client_clone.disconnect();
                    return;
                };
                diff
            };
            // Always announce difficulty on the immediate-job path.
            if !send_client_diff(&instance_id, &client_clone, &difficulty).await {
                return;
            }
            state.set_stratum_diff(difficulty.clone());
            if initial {
                state.set_use_big_job(BIG_JOB_REGEX.is_match(&remote_app));
                state.set_initialized(true);
            }
            update_worker_difficulty(&WorkerContext::from_stratum(&instance_id, &client_clone, &remote_app), difficulty.diff_value);
            share_handler.set_client_vardiff(&client_clone, difficulty.diff_value);
            let Some(publication) = state.prepare_job(Job { block: block.clone(), pre_pow_hash }, difficulty) else {
                client_clone.disconnect();
                return;
            };
            let job_id = publication.id();

            // Build job params - check if this is an IceRiver or Bitmain miner
            let remote_app_lower = remote_app.to_lowercase();
            let is_iceriver =
                remote_app_lower.contains("iceriver") || remote_app_lower.contains("icemining") || remote_app_lower.contains("icm");
            let is_bitmain =
                remote_app_lower.contains("godminer") || remote_app_lower.contains("bitmain") || remote_app_lower.contains("antminer");

            debug!("[JOB] ===== BUILDING JOB FOR {} =====", client_clone.id().unwrap_or_default());
            debug!("[JOB] Job ID: {}", job_id);
            debug!("[JOB] remote_app_bytes={}", remote_app.len());
            debug!("[JOB] Is IceRiver: {}, Is Bitmain: {}, use_big_job: {}", is_iceriver, is_bitmain, state.use_big_job());
            debug!("[JOB] Pre-PoW hash: {}", pre_pow_hash);
            debug!("[JOB] Block timestamp: {}", block.header.timestamp);

            let mut job_params = vec![serde_json::Value::String(job_id.to_string())];
            debug!("[JOB] Job params initialized with job_id: {}", job_id);
            if state.use_big_job() && !is_iceriver {
                // BzMiner format - single hex string (big endian hash)
                // Convert Hash to bytes for BzMiner format
                debug!("[JOB] Generating BzMiner format job params");
                let header_bytes = pre_pow_hash.as_bytes();
                let large_params = generate_large_job_params(&header_bytes, block.header.timestamp);
                debug!("[JOB] BzMiner job_data length: {} (expected 80)", large_params.len());
                debug!("[JOB] BzMiner job_data (first 20 chars): {}", &large_params[..large_params.len().min(20)]);
                debug!("[JOB] BzMiner job_data (full): {}", large_params);
                job_params.push(serde_json::Value::String(large_params));
            } else if is_iceriver {
                // IceRiver format - single hex string (uses Hash::to_string() to match working stratum code)
                // This matches Ghostpool and other working implementations
                debug!("[JOB] Generating IceRiver format job params");
                let iceriver_params = generate_iceriver_job_params(&pre_pow_hash, block.header.timestamp);
                debug!("[JOB] IceRiver job_data length: {} (expected 80)", iceriver_params.len());
                debug!("[JOB] IceRiver job_data (first 20 chars): {}", &iceriver_params[..iceriver_params.len().min(20)]);
                debug!("[JOB] IceRiver job_data (full): {}", iceriver_params);
                job_params.push(serde_json::Value::String(iceriver_params));
            } else {
                // Legacy format - array + number (for Bitmain and other miners)
                let header_bytes = pre_pow_hash.as_bytes();
                let job_header = generate_job_header(&header_bytes);
                debug!("send_immediate_job: using Legacy format, array size: {}", job_header.len());
                job_params.push(serde_json::Value::Array(job_header.iter().map(|&v| serde_json::Value::Number(v.into())).collect()));
                job_params.push(serde_json::Value::Number(block.header.timestamp.into()));
            }

            debug!("[JOB] ===== SENDING MINING.NOTIFY TO {} =====", client_clone.id().unwrap_or_default());
            debug!("[JOB] Method: mining.notify");
            debug!("[JOB] Params count: {}", job_params.len());

            // Also log the raw job data for verification
            if let Some(serde_json::Value::String(job_data)) = job_params.get(1) {
                debug!("[JOB] Job data string length: {} chars", job_data.len());
                if job_data.len() == 80 {
                    let hash_part = &job_data[..64];
                    let timestamp_part = &job_data[64..];
                    debug!("[JOB] Hash part (64 hex): {}", hash_part);
                    debug!("[JOB] Timestamp part (16 hex): {}", timestamp_part);
                    debug!("[JOB] Full job_data: {}", job_data);
                } else {
                    let expected_for = if is_iceriver {
                        "IceRiver"
                    } else if is_bitmain {
                        "Bitmain"
                    } else {
                        "standard"
                    };
                    warn!("[JOB] WARNING - job_data length is {} (expected 80 for {})", job_data.len(), expected_for);
                }
            }

            let format_name = if is_iceriver {
                "IceRiver"
            } else if state.use_big_job() {
                "BzMiner"
            } else {
                "Legacy"
            };
            debug!(
                "[JOB] Sending job ID {} to {} (format: {}, params: {})",
                job_id,
                client_clone.id().unwrap_or_default(),
                format_name,
                job_params.len()
            );

            // IceRiver expects minimal notification format (method + params only, no id or jsonrpc)
            // Send job ID in mining.notify
            let send_result = if is_iceriver {
                // IceRiver expects minimal notification format (method + params only, no id or jsonrpc)
                client_clone.send_notification("mining.notify", job_params.clone()).await
            } else {
                // For non-IceRiver, use standard JSON-RPC format with job ID
                let notify_event = JsonRpcEvent {
                    jsonrpc: "2.0".to_string(),
                    method: "mining.notify".to_string(),
                    id: Some(serde_json::Value::Number(job_id.into())),
                    params: job_params.clone(),
                };
                client_clone.send(notify_event).await
            };

            if let Err(e) = send_result {
                client_clone.disconnect();
                if e.to_string().contains("disconnected") {
                    record_worker_error(&instance_id, &wallet_addr, crate::errors::ErrorShortCode::Disconnected.as_str());
                    error!("[JOB] ERROR: Failed to send job {} - client disconnected", job_id);
                } else {
                    record_worker_error(&instance_id, &wallet_addr, crate::errors::ErrorShortCode::FailedSendWork.as_str());
                    error!("[JOB] work packet delivery failed job_id={}", job_id);
                }
                debug!("[JOB] ===== JOB SEND FAILED FOR {} =====", client_clone.id().unwrap_or_default());
            } else {
                publication.commit();
                record_new_job(&WorkerContext::from_stratum(&instance_id, &client_clone, ""));
                debug!("[JOB] Successfully sent job ID {} to client {}", job_id, client_clone.id().unwrap_or_default());
                debug!("[JOB] ===== JOB SENT SUCCESSFULLY TO {} =====", client_clone.id().unwrap_or_default());
            }
        });
    }

    pub async fn new_block_available<T: KaspaApiTrait + Send + Sync + 'static>(&self, kaspa_api: Arc<T>) {
        // Rate limit templates (250ms minimum between sends)
        {
            let mut last_time = self.last_template_time.lock();
            if last_time.elapsed() < Duration::from_millis(250) {
                return;
            }
            *last_time = Instant::now();
        }

        let clients = {
            let clients_guard = self.clients.lock();
            clients_guard.values().cloned().collect::<Vec<_>>()
        };

        // Collect addresses for balance checking
        let mut addresses: Vec<String> = Vec::new();
        let mut client_count: usize = 0;

        for client in clients {
            if !client.connected() {
                continue;
            }

            if client_count > 0 {
                tokio::time::sleep(Duration::from_micros(500)).await;
            }

            {
                client_count += 1;
            }

            // Collect wallet address for balance checking
            {
                let wallet_addr = client.wallet_addr.lock();
                if !wallet_addr.is_empty() {
                    addresses.push(wallet_addr.clone());
                }
            }

            let client_clone = Arc::clone(&client);
            let kaspa_api_clone = Arc::clone(&kaspa_api);
            let share_handler = Arc::clone(&self.share_handler);
            let min_diff = self.min_share_diff;
            let instance_id = self.instance_id.clone();

            self.spawn_job(client, async move {
                let state = GetMiningState(&client_clone);
                if !client_clone.connected() {
                    return;
                }

                // Check if client has wallet address
                let wallet_addr_str = {
                    let wallet_addr = client_clone.wallet_addr.lock();
                    if wallet_addr.is_empty() {
                        let connect_time = state.connect_time();
                        if let Ok(elapsed) = connect_time.elapsed()
                            && elapsed > CLIENT_TIMEOUT
                        {
                            warn!("client misconfigured, no miner address specified - disconnecting");
                            let wallet_str = wallet_addr.clone();
                            record_worker_error(&instance_id, &wallet_str, crate::errors::ErrorShortCode::NoMinerAddress.as_str());
                            drop(wallet_addr); // Drop before disconnect
                            client_clone.disconnect();
                        }
                        debug!("new_block_available: client {} has no wallet address yet, skipping", client_clone.id().unwrap_or_default());
                        return;
                    }
                    wallet_addr.clone()
                };

                debug!(
                    "new_block_available: fetching block template for client {} wallet_bytes={}",
                    client_clone.id().unwrap_or_default(),
                    wallet_addr_str.len()
                );

                // Get block template
                let (wallet_addr, remote_app, canxium_addr) = {
                    let wallet = client_clone.wallet_addr.lock().clone();
                    let app = client_clone.remote_app.lock().clone();
                    let canx = client_clone.canxium_addr.lock().clone();
                    (wallet, app, canx)
                };

                let template_result = match tokio::time::timeout(
                    Duration::from_secs(10),
                    kaspa_api_clone.get_block_template(&wallet_addr, &remote_app, &canxium_addr),
                )
                .await
                {
                    Ok(result) => result,
                    Err(_) => {
                        warn!("Block template fetch timed out");
                        return;
                    }
                };

                let block = match template_result {
                    Ok(block) => {
                        debug!(
                            "new_block_available: successfully fetched block template for client {}",
                            client_clone.id().unwrap_or_default()
                        );
                        block
                    }
                    Err(e) => {
                        if e.to_string().contains("Could not decode address") {
                            record_worker_error(&instance_id, &wallet_addr, crate::errors::ErrorShortCode::InvalidAddressFmt.as_str());
                            error!("failed fetching new block template category=INVALID_ADDRESS");
                            client_clone.disconnect();
                        } else {
                            record_worker_error(&instance_id, &wallet_addr, crate::errors::ErrorShortCode::FailedBlockFetch.as_str());
                            error!("failed fetching new block template category=FETCH_REJECTED");
                        }
                        return;
                    }
                };

                // Calculate target
                let big_diff = calculate_target(block.header.bits as u64);
                state.set_big_diff(big_diff);

                // Serialize header - now returns Hash type directly
                // The "Odd number of digits" error typically indicates a malformed hex string
                // in one of the hash fields. This can happen if the block data from the node
                // contains an invalid hash representation.
                let pre_pow_hash = match serialize_block_header(&block) {
                    Ok(h) => h,
                    Err(e) => {
                        let error_msg = e.to_string();
                        record_worker_error(&instance_id, &wallet_addr, crate::errors::ErrorShortCode::BadDataFromMiner.as_str());
                        error!("failed to serialize block header: {}", error_msg);

                        // Log block header details for debugging
                        debug!("Block header version: {}", block.header.version);
                        debug!("Block header timestamp: {}", block.header.timestamp);
                        debug!("Block header bits: {}", block.header.bits);
                        debug!("Block header daa_score: {}", block.header.daa_score);
                        debug!("Block header blue_score: {}", block.header.blue_score);
                        debug!("Block header parents_by_level expanded_len: {}", block.header.parents_by_level.expanded_len());

                        // Skip this block and continue - the next block template should work
                        return;
                    }
                };

                let initial = !state.is_initialized();
                let difficulty = if initial {
                    let mut diff = crate::hasher::KaspaDiff::new();
                    diff.set_diff_value_for_miner(min_diff, &remote_app);
                    if !send_client_diff(&instance_id, &client_clone, &diff).await {
                        return;
                    }
                    state.set_stratum_diff(diff.clone());
                    state.set_use_big_job(BIG_JOB_REGEX.is_match(&remote_app));
                    state.set_initialized(true);
                    update_worker_difficulty(&WorkerContext::from_stratum(&instance_id, &client_clone, &remote_app), diff.diff_value);
                    share_handler.set_client_vardiff(&client_clone, diff.diff_value);
                    diff
                } else {
                    let Some(mut diff) = state.stratum_diff() else {
                        client_clone.disconnect();
                        return;
                    };
                    let current_diff = diff.diff_value;
                    let mut var_diff = share_handler.get_client_vardiff(&client_clone);
                    // Preserve the existing pruned-stats recovery policy.
                    if var_diff <= 0.0 && current_diff > 0.0 {
                        share_handler.set_client_vardiff(&client_clone, current_diff);
                        share_handler.start_client_vardiff(&client_clone);
                        var_diff = current_diff;
                    }
                    if var_diff != current_diff {
                        diff.set_diff_value_for_miner(var_diff, &remote_app);
                        if !send_client_diff(&instance_id, &client_clone, &diff).await {
                            return;
                        }
                        state.set_stratum_diff(diff.clone());
                        update_worker_difficulty(&WorkerContext::from_stratum(&instance_id, &client_clone, &remote_app), diff.diff_value);
                        share_handler.start_client_vardiff(&client_clone);
                    }
                    diff
                };
                let Some(publication) = state.prepare_job(Job { block: block.clone(), pre_pow_hash }, difficulty) else {
                    client_clone.disconnect();
                    return;
                };
                let job_id = publication.id();

                // Build job params
                // Check if this is an IceRiver or Bitmain miner - they need single hex string format
                let remote_app = client_clone.remote_app.lock().clone();
                let remote_app_lower = remote_app.to_lowercase();
                let is_iceriver =
                    remote_app_lower.contains("iceriver") || remote_app_lower.contains("icemining") || remote_app_lower.contains("icm");
                let is_bitmain =
                    remote_app_lower.contains("godminer") || remote_app_lower.contains("bitmain") || remote_app_lower.contains("antminer");

                debug!(
                    "[JOB] new_block_available: client {}, is_iceriver: {}, is_bitmain: {}, use_big_job: {}",
                    client_clone.id().unwrap_or_default(),
                    is_iceriver,
                    is_bitmain,
                    state.use_big_job()
                );

                let mut job_params = vec![serde_json::Value::String(job_id.to_string())];
                if is_iceriver {
                    // IceRiver format - single hex string (uses Hash::to_string() to match working stratum code)
                    // This matches Ghostpool and other working implementations
                    debug!("[JOB] new_block_available: Generating IceRiver format job params");
                    let iceriver_params = generate_iceriver_job_params(&pre_pow_hash, block.header.timestamp);
                    debug!("[JOB] new_block_available: IceRiver job_data length: {} (expected 80)", iceriver_params.len());
                    job_params.push(serde_json::Value::String(iceriver_params));
                } else if state.use_big_job() && !is_iceriver {
                    // BzMiner format - single hex string (big endian hash)
                    // Convert Hash to bytes for BzMiner format
                    debug!("[JOB] new_block_available: Generating BzMiner format job params");
                    let header_bytes = pre_pow_hash.as_bytes();
                    let large_params = generate_large_job_params(&header_bytes, block.header.timestamp);
                    debug!("[JOB] new_block_available: BzMiner job_data length: {} (expected 80)", large_params.len());
                    job_params.push(serde_json::Value::String(large_params));
                } else {
                    // Legacy format - array + number (for Bitmain and other miners)
                    debug!("[JOB] new_block_available: Using Legacy format (array + timestamp)");
                    let header_bytes = pre_pow_hash.as_bytes();
                    let job_header = generate_job_header(&header_bytes);
                    job_params.push(serde_json::Value::Array(job_header.iter().map(|&v| serde_json::Value::Number(v.into())).collect()));
                    job_params.push(serde_json::Value::Number(block.header.timestamp.into()));
                }

                // IceRiver expects minimal notification format (method + params only, no id or jsonrpc)
                // This matches StratumNotification format used by the stratum crate
                let is_iceriver_client = {
                    let remote_app = client_clone.remote_app.lock();
                    remote_app.contains("IceRiver")
                };
                let is_bitmain_client = {
                    let remote_app = client_clone.remote_app.lock();
                    let remote_app_lower = remote_app.to_lowercase();
                    remote_app_lower.contains("godminer") || remote_app_lower.contains("bitmain") || remote_app_lower.contains("antminer")
                };

                debug!(
                    "new_block_available: sending job ID {} to client {} (params count: {}, is_iceriver: {}, is_bitmain: {})",
                    job_id,
                    client_clone.id().unwrap_or_default(),
                    job_params.len(),
                    is_iceriver_client,
                    is_bitmain_client
                );

                // Send job ID in mining.notify
                // })
                let send_result = if is_iceriver_client {
                    // IceRiver expects minimal notification format (method + params only, no id or jsonrpc)
                    client_clone.send_notification("mining.notify", job_params.clone()).await
                } else {
                    // For non-IceRiver, use standard JSON-RPC format with job ID
                    let notify_event = JsonRpcEvent {
                        jsonrpc: "2.0".to_string(),
                        method: "mining.notify".to_string(),
                        id: Some(serde_json::Value::Number(job_id.into())),
                        params: job_params.clone(),
                    };
                    client_clone.send(notify_event).await
                };

                if let Err(e) = send_result {
                    client_clone.disconnect();
                    if e.to_string().contains("disconnected") {
                        record_worker_error(&instance_id, &wallet_addr, crate::errors::ErrorShortCode::Disconnected.as_str());
                        warn!("new_block_available: failed to send job {} - client disconnected", job_id);
                    } else {
                        record_worker_error(&instance_id, &wallet_addr, crate::errors::ErrorShortCode::FailedSendWork.as_str());
                        error!("failed sending work packet job_id={}", job_id);
                        error!("new_block_available: failed to send job {} to client {}", job_id, client_clone.id().unwrap_or_default());
                    }
                } else {
                    publication.commit();
                    record_new_job(&WorkerContext::from_stratum(&instance_id, &client_clone, ""));
                    debug!("new_block_available: successfully sent job ID {} to client {}", job_id, client_clone.id().unwrap_or_default());
                }
            });
        }

        // Check balances periodically
        {
            let mut last_check = self.last_balance_check.lock();
            if last_check.elapsed() > BALANCE_DELAY && !addresses.is_empty() {
                *last_check = Instant::now();
                drop(last_check);

                // Fetch balances via kaspa_api
                let addresses_clone = addresses;
                let kaspa_api_clone = Arc::clone(&kaspa_api);
                let instance_id = self.instance_id.clone();
                self.spawn_refresh(async move {
                    let request = kaspa_api_clone.get_balances_by_addresses(&addresses_clone);
                    match tokio::time::timeout(Duration::from_secs(10), request).await {
                        Ok(Ok(balances)) => {
                            // Record balances
                            crate::prom::record_balances(&instance_id, &balances);
                        }
                        Ok(Err(_)) => warn!("Balance refresh failed"),
                        Err(_) => warn!("Balance refresh timed out"),
                    }
                });
            }
        }
    }
}

// Write the target notification before preparing its job. State is committed
// by the caller only after this write succeeds, under its dispatch permit.
async fn send_client_diff(instance_id: &str, client: &StratumContext, difficulty: &crate::hasher::KaspaDiff) -> bool {
    if !valid_job_difficulty(difficulty) {
        warn!("Invalid difficulty snapshot; disconnecting without publishing work");
        client.disconnect();
        return false;
    }
    let Some(value) = serde_json::Number::from_f64(difficulty.diff_value) else {
        client.disconnect();
        return false;
    };
    let event = JsonRpcEvent {
        jsonrpc: "2.0".to_string(),
        method: "mining.set_difficulty".to_string(),
        id: None,
        params: vec![serde_json::Value::Number(value)],
    };
    if client.send(event).await.is_err() {
        let wallet_addr = client.wallet_addr.lock().clone();
        record_worker_error(instance_id, &wallet_addr, crate::errors::ErrorShortCode::FailedSetDiff.as_str());
        error!("[DIFFICULTY] failed sending difficulty; detailed error redacted");
        client.disconnect();
        return false;
    }
    true
}

#[cfg(test)]
mod client_lifecycle {
    use super::*;
    use tokio::net::{TcpListener, TcpStream};

    fn handler() -> ClientHandler {
        ClientHandler::new(Arc::new(ShareHandler::new("test".into())), 8192.0, 2, "test".into())
    }

    async fn client() -> Arc<StratumContext> {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer = TcpStream::connect(l.local_addr().unwrap()).await.unwrap();
        let (stream, addr) = l.accept().await.unwrap();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        drop(peer);
        StratumContext::new(addr.ip().to_string(), addr.port(), stream, Arc::new(crate::mining_state::MiningState::new()), tx)
    }

    #[tokio::test]
    async fn first_disconnect_removes_first_client() {
        let h = handler();
        let ctx = client().await;
        h.on_connect(ctx.clone());
        h.on_disconnect(&ctx);
        assert!(h.clients.lock().is_empty(), "retained first client with id {:?}", ctx.id());
    }

    #[tokio::test]
    async fn disconnect_releases_session_without_delayed_stats() {
        let h = handler();
        let ctx = client().await;
        let watch = Arc::downgrade(&ctx);
        h.on_connect(ctx.clone());
        h.on_disconnect(&ctx);
        h.clients.lock().clear();
        drop(ctx);
        assert!(watch.upgrade().is_none());
    }

    #[tokio::test]
    async fn rollover_and_late_cleanup_preserve_live_sessions() {
        let h = handler();
        let (a, b, c, d) = (client().await, client().await, client().await, client().await);
        h.on_connect(a.clone());
        h.client_counter.store(i32::MAX, Ordering::Relaxed);
        h.on_connect(b.clone());
        h.on_connect(c.clone());
        assert_eq!((a.id(), b.id(), c.id()), (Some(1), Some(i32::MAX), Some(2)));
        h.on_disconnect(&a);
        h.client_counter.store(1, Ordering::Relaxed);
        h.on_connect(d.clone());
        h.on_disconnect(&a);
        assert!(Arc::ptr_eq(&h.clients.lock()[&1], &d));
        assert_eq!(h.clients.lock().len(), 3);
    }

    type TestError = Box<dyn std::error::Error + Send + Sync>;
    use kaspa_consensus_core::block::Block;
    use tokio::{sync::Notify, time::timeout};

    #[derive(Default)]
    struct HeldApi {
        template: Notify,
        balance: Notify,
        requests: std::sync::atomic::AtomicUsize,
    }
    #[async_trait::async_trait]
    impl KaspaApiTrait for HeldApi {
        async fn get_block_template(&self, _: &str, _: &str, _: &str) -> Result<Block, TestError> {
            self.requests.fetch_add(1, Ordering::SeqCst);
            self.template.notify_one();
            std::future::pending().await
        }
        async fn submit_block(&self, _: Block) -> Result<kaspa_rpc_core::SubmitBlockResponse, TestError> {
            panic!("unexpected submission");
        }
        async fn get_balances_by_addresses(&self, _: &[String]) -> Result<Vec<(String, u64)>, TestError> {
            self.balance.notify_one();
            std::future::pending().await
        }
        async fn get_current_block_color(&self, _: &str) -> Result<bool, TestError> {
            panic!("unexpected color query");
        }
    }

    async fn waiting_client(h: &ClientHandler) -> Arc<StratumContext> {
        let ctx = client().await;
        *ctx.wallet_addr.lock() = "fixture".to_string();
        h.on_connect(ctx.clone());
        ctx
    }

    async fn unreferenced(api: &Arc<HeldApi>) {
        timeout(Duration::from_secs(1), async {
            while Arc::strong_count(api) != 1 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("retained RPC owner");
    }

    #[tokio::test]
    async fn immediate_template_stops_on_local_disconnect() {
        let h = handler();
        let ctx = waiting_client(&h).await;
        let api = Arc::new(HeldApi::default());
        h.send_immediate_job_to_client(ctx.clone(), api.clone()).await;
        timeout(Duration::from_secs(1), api.template.notified()).await.unwrap();
        ctx.disconnect();
        unreferenced(&api).await;
        assert!(ctx.state.try_dispatch().is_some());
    }

    #[tokio::test]
    async fn periodic_template_stops_on_peer_cleanup() {
        let h = handler();
        let ctx = waiting_client(&h).await;
        let weak = Arc::downgrade(&ctx);
        let api = Arc::new(HeldApi::default());
        *h.last_template_time.lock() = Instant::now() - Duration::from_secs(1);
        h.new_block_available(api.clone()).await;
        timeout(Duration::from_secs(1), api.template.notified()).await.unwrap();
        h.on_disconnect(&ctx);
        drop(ctx);
        unreferenced(&api).await;
        assert!(weak.upgrade().is_none());
    }

    #[tokio::test]
    async fn disconnect_all_releases_pending_balance_request() {
        let h = handler();
        let ctx = waiting_client(&h).await;
        let api = Arc::new(HeldApi::default());
        *h.last_template_time.lock() = Instant::now() - Duration::from_secs(1);
        *h.last_balance_check.lock() = Instant::now() - Duration::from_secs(61);
        let _busy = ctx.state.try_dispatch().unwrap();
        h.new_block_available(api.clone()).await;
        timeout(Duration::from_secs(1), api.balance.notified()).await.unwrap();
        h.disconnect_all();
        unreferenced(&api).await;
        assert_eq!(api.requests.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn dropping_the_owner_cancels_background_work() {
        let h = handler();
        let ctx = waiting_client(&h).await;
        let api = Arc::new(HeldApi::default());
        h.send_immediate_job_to_client(ctx.clone(), api.clone()).await;
        timeout(Duration::from_secs(1), api.template.notified()).await.unwrap();
        drop(h);
        unreferenced(&api).await;
        assert!(ctx.state.try_dispatch().is_some());
    }

    #[derive(Clone, Default)]
    struct Capture(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for Capture {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn captured() -> (Capture, tracing::subscriber::DefaultGuard) {
        let capture = Capture::default();
        let sink = capture.clone();
        let subscriber =
            tracing_subscriber::fmt().without_time().with_max_level(tracing::Level::TRACE).with_writer(move || sink.clone()).finish();
        (capture, tracing::subscriber::set_default(subscriber))
    }

    fn assert_private(cap: &Capture, markers: &[&str]) {
        let log = String::from_utf8(cap.0.lock().clone()).unwrap();
        assert!(log.contains("capture-active"));
        // Never include a captured payload in a test diagnostic.
        assert_eq!(markers.iter().filter(|m| log.contains(**m)).count(), 0, "identifiers present in tracing output");
    }

    async fn wire_client() -> (Arc<StratumContext>, tokio::io::Lines<tokio::io::BufReader<TcpStream>>) {
        use tokio::io::AsyncBufReadExt;
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer = TcpStream::connect(l.local_addr().unwrap()).await.unwrap();
        let (stream, addr) = l.accept().await.unwrap();
        let ctx = StratumContext::new_owned("peer-marker".into(), addr.port(), stream, Arc::new(crate::mining_state::MiningState::new()));
        (ctx, tokio::io::BufReader::new(peer).lines())
    }

    async fn read_response(lines: &mut tokio::io::Lines<tokio::io::BufReader<TcpStream>>) -> serde_json::Value {
        let line = timeout(Duration::from_secs(2), lines.next_line()).await.unwrap().unwrap().unwrap();
        serde_json::from_str(&line).unwrap()
    }

    #[tokio::test(flavor = "current_thread")]
    async fn privacy_authorization_preserves_wire_and_hides_credentials() {
        use crate::default_client::handle_subscribe;
        use serde_json::json;
        let (cap, _scope) = captured();
        tracing::debug!("capture-active");
        let (ctx, mut lines) = wire_client().await;
        let h = Arc::new(handler());
        h.on_connect(ctx.clone());
        let address =
            kaspa_addresses::Address::new(kaspa_addresses::Prefix::Testnet, kaspa_addresses::Version::PubKey, &[7; 32]).to_string();
        let event = JsonRpcEvent::new(Some("id-marker".into()), "mining.subscribe", vec![json!("IceRiver/app-marker")]);
        handle_subscribe(ctx.clone(), event, Some(h.clone())).await.unwrap();
        let sub = read_response(&mut lines).await;
        assert_eq!(sub["id"], "id-marker");
        assert_eq!(sub["result"], json!([true, "EthereumStratum/1.0.0"]));
        let event = JsonRpcEvent::new(
            Some("auth-marker".into()),
            "mining.authorize",
            vec![json!(format!("{address}.worker-marker.aux-marker")), json!("password-marker")],
        );
        crate::default_client::handle_authorize(ctx.clone(), event, Some(h.clone()), None).await.unwrap();
        let auth = read_response(&mut lines).await;
        assert_eq!(auth["id"], "auth-marker");
        assert_eq!(auth["result"], true);
        let extra = read_response(&mut lines).await;
        assert_eq!(extra["method"], "mining.set_extranonce");
        assert!(extra.get("id").is_none());
        assert_eq!(extra["params"][0], ctx.extranonce.lock().as_str());
        assert_eq!(*ctx.wallet_addr.lock(), address);
        assert_eq!(*ctx.worker_name.lock(), "worker-marker");
        h.on_disconnect(&ctx);
        assert_private(
            &cap,
            &["password-marker", "auth-marker", "id-marker", "worker-marker", "aux-marker", "peer-marker", "app-marker", &address],
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn privacy_invalid_input_does_not_log_raw_parameters() {
        use serde_json::json;
        let (cap, _scope) = captured();
        tracing::debug!("capture-active");
        let (ctx, mut lines) = wire_client().await;
        let event = JsonRpcEvent::new(None, "mining.subscribe", vec![json!({"label":"invalid-marker"})]);
        crate::default_client::handle_subscribe(ctx.clone(), event, None).await.unwrap();
        let _ = read_response(&mut lines).await;
        let event = JsonRpcEvent::new(None, "mining.authorize", vec![json!(null), json!("credential-marker")]);
        assert!(crate::default_client::handle_authorize(ctx.clone(), event, None, None).await.is_err());
        let event = JsonRpcEvent::new(
            None,
            "mining.submit",
            vec![json!("identity-marker"), json!({"tag":"bad-job-marker"}), json!("nonce-marker")],
        );
        assert!(ShareHandler::new("test".into()).handle_submit(ctx.clone(), event.clone(), Arc::new(HeldApi::default())).await.is_err());
        let defaults = crate::default_client::default_handlers();
        defaults["mining.submit"](ctx, event).await.unwrap();
        assert_private(&cap, &["peer-marker", "invalid-marker", "credential-marker", "identity-marker", "bad-job-marker", "nonce-marker"]);
    }

    #[tokio::test]
    async fn shutdown_joins_every_pending_refresh_and_rejects_late_work() {
        let h = handler();
        let ctx = waiting_client(&h).await;
        let api = Arc::new(HeldApi::default());
        *h.last_template_time.lock() = Instant::now() - Duration::from_secs(1);
        *h.last_balance_check.lock() = Instant::now() - Duration::from_secs(61);
        h.new_block_available(api.clone()).await;
        timeout(Duration::from_secs(1), api.template.notified()).await.unwrap();
        timeout(Duration::from_secs(1), api.balance.notified()).await.unwrap();
        timeout(Duration::from_secs(2), h.shutdown()).await.unwrap();
        assert!(h.refreshes.lock().is_none());
        assert!(!ctx.connected());
        assert!(ctx.state.try_dispatch().is_some());
        assert_eq!(Arc::strong_count(&api), 1);
        let late = client().await;
        *late.wallet_addr.lock() = "fixture".into();
        h.send_immediate_job_to_client(late.clone(), api.clone()).await;
        assert_eq!(Arc::strong_count(&api), 1);
        assert!(late.state.try_dispatch().is_some());
        h.shutdown().await;
    }

    #[tokio::test]
    async fn isolated_sessions_admit_one_refresh_per_client() {
        let h = handler();
        let first = waiting_client(&h).await;
        let other = waiting_client(&h).await;
        let a = Arc::new(HeldApi::default());
        let b = Arc::new(HeldApi::default());
        for _ in 0..512 {
            h.send_immediate_job_to_client(first.clone(), a.clone()).await;
            h.send_immediate_job_to_client(other.clone(), b.clone()).await;
        }
        assert_eq!(h.refreshes.lock().as_ref().unwrap().len(), 2);
        timeout(Duration::from_secs(1), a.template.notified()).await.unwrap();
        timeout(Duration::from_secs(1), b.template.notified()).await.unwrap();
        first.disconnect();
        unreferenced(&a).await;
        assert_eq!(a.requests.load(Ordering::SeqCst), 1);
        assert_eq!(b.requests.load(Ordering::SeqCst), 1);
        assert!(other.state.try_dispatch().is_none());
        assert!(other.connected());
        h.shutdown().await;
        assert_eq!(Arc::strong_count(&b), 1);
    }

    #[tokio::test]
    async fn interruption_before_first_poll_releases_the_slot() {
        let h = handler();
        let ctx = waiting_client(&h).await;
        let api = Arc::new(HeldApi::default());
        h.send_immediate_job_to_client(ctx.clone(), api.clone()).await;
        assert!(ctx.state.try_dispatch().is_none());
        ctx.disconnect();
        timeout(Duration::from_secs(1), ctx.disconnected()).await.unwrap();
        unreferenced(&api).await;
        assert_eq!(api.requests.load(Ordering::SeqCst), 0);
        assert!(ctx.state.try_dispatch().is_some());
        h.shutdown().await;
    }

    #[tokio::test]
    async fn cancelled_owner_before_first_poll_releases_the_slot() {
        let h = handler();
        let ctx = waiting_client(&h).await;
        let api = Arc::new(HeldApi::default());
        h.send_immediate_job_to_client(ctx.clone(), api.clone()).await;
        h.shutdown().await;
        assert_eq!(api.requests.load(Ordering::SeqCst), 0);
        assert_eq!(Arc::strong_count(&api), 1);
        assert!(ctx.state.try_dispatch().is_some());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn privacy_bitmain_and_extranonce_replies_keep_request_ids() {
        use serde_json::json;
        let (cap, _scope) = captured();
        tracing::debug!("capture-active");
        let (ctx, mut lines) = wire_client().await;
        let h = Arc::new(handler());
        h.on_connect(ctx.clone());
        let event = JsonRpcEvent::new(Some("id-marker".into()), "mining.subscribe", vec![json!("AntMiner/app-marker")]);
        crate::default_client::handle_subscribe(ctx.clone(), event, Some(h.clone())).await.unwrap();
        let sub = read_response(&mut lines).await;
        assert_eq!(sub["id"], "id-marker");
        assert_eq!(sub["result"], json!([null, "", 8]));
        let defaults = crate::default_client::default_handlers();
        let event = JsonRpcEvent::new(Some("extra-marker".into()), "mining.extranonce.subscribe", vec![]);
        defaults["mining.extranonce.subscribe"](ctx.clone(), event).await.unwrap();
        let extra = read_response(&mut lines).await;
        assert_eq!(extra["result"], true);
        assert_eq!(extra["id"], "extra-marker");
        h.on_disconnect(&ctx);
        assert_private(&cap, &["id-marker", "extra-marker", "app-marker", "peer-marker"]);
    }

    fn auth_event(id: i32, user: &str) -> JsonRpcEvent {
        JsonRpcEvent::new(Some(id.to_string()), "mining.authorize", vec![user.into(), "secret-marker".into()])
    }

    fn test_wallet(seed: u8) -> String {
        kaspa_addresses::Address::new(kaspa_addresses::Prefix::Mainnet, kaspa_addresses::Version::PubKey, &[seed; 32]).to_string()
    }

    #[tokio::test]
    async fn handshake_checksum_and_full_input_required() {
        let wallet = test_wallet(9);
        let mut bad = wallet.clone();
        bad.pop();
        bad.push(if wallet.ends_with('q') { 'p' } else { 'q' });
        for value in [bad, format!("junk{wallet}"), format!("{wallet}junk"), format!("{wallet} "), format!("kaspa:{wallet}")] {
            let (ctx, mut lines) = wire_client().await;
            assert!(crate::default_client::handle_authorize(ctx.clone(), auth_event(17, &value), None, None).await.is_err());
            assert!(ctx.wallet_addr.lock().is_empty() && ctx.worker_name.lock().is_empty());
            let reply = read_response(&mut lines).await;
            assert_eq!(reply["id"], "17");
            assert_eq!(reply["error"][0], 24);
            assert!(!reply.to_string().contains(&value));
            crate::default_client::handle_authorize(ctx.clone(), auth_event(18, &wallet), None, None).await.unwrap();
            assert_eq!(read_response(&mut lines).await["result"], true);
        }
    }

    #[tokio::test]
    async fn handshake_single_identity_per_connection() {
        use crate::default_client::handle_authorize;
        let (ctx, mut lines) = wire_client().await;
        let wallet = test_wallet(1);
        let initial = format!("{wallet}.rig.0xab");
        handle_authorize(ctx.clone(), auth_event(1, &initial), None, None).await.unwrap();
        assert_eq!(read_response(&mut lines).await["result"], true);
        for changed in
            [format!("{}.rig.0xab", test_wallet(2)), format!("{wallet}.rig"), format!("{wallet}.other.0xab"), format!("{wallet}.rig.0xac")]
        {
            assert!(handle_authorize(ctx.clone(), auth_event(2, &changed), None, None).await.is_err());
            assert_eq!(read_response(&mut lines).await["error"][0], 24);
            assert_eq!(*ctx.wallet_addr.lock(), wallet);
            assert_eq!(*ctx.worker_name.lock(), "rig");
            assert_eq!(*ctx.canxium_addr.lock(), "canxiuminer:ab");
        }
    }

    #[tokio::test]
    async fn handshake_subscribe_retry_keeps_extranonce() {
        use crate::default_client::handle_subscribe;
        let (ctx, mut lines) = wire_client().await;
        let h = Arc::new(handler());
        let sub = |id: i32, label: &str| JsonRpcEvent::new(Some(id.to_string()), "mining.subscribe", vec![label.into()]);
        handle_subscribe(ctx.clone(), sub(1, "IceRiver"), Some(h.clone())).await.unwrap();
        let first = read_response(&mut lines).await;
        let extra = ctx.extranonce.lock().clone();
        assert_eq!(extra.len(), 4);
        handle_subscribe(ctx.clone(), sub(2, "IceRiver"), Some(h.clone())).await.unwrap();
        let second = read_response(&mut lines).await;
        assert_eq!(first["result"], second["result"]);
        assert_eq!(second["id"], "2");
        assert_eq!(*ctx.extranonce.lock(), extra);
        assert!(handle_subscribe(ctx.clone(), sub(3, "AntMiner"), Some(h)).await.is_err());
        assert_eq!(read_response(&mut lines).await["error"][0], 20);
        assert_eq!(*ctx.extranonce.lock(), extra);
        assert_eq!(*ctx.remote_app.lock(), "IceRiver");
    }

    #[tokio::test]
    async fn handshake_address_matrix_and_replay() {
        use crate::default_client::handle_authorize;
        use kaspa_addresses::{Address, Prefix, Version};
        for prefix in [Prefix::Mainnet, Prefix::Testnet, Prefix::Devnet, Prefix::Simnet] {
            for version in [Version::PubKey, Version::PubKeyECDSA, Version::ScriptHash] {
                let wallet = Address::new(prefix, version, &vec![0x85; version.public_key_len()]).to_string();
                let (ctx, mut lines) = wire_client().await;
                let name = ctx.default_worker_name();
                *ctx.extranonce.lock() = "0011".into();
                handle_authorize(ctx.clone(), auth_event(1, &wallet), None, None).await.unwrap();
                assert_eq!(read_response(&mut lines).await["result"], true);
                assert_eq!(read_response(&mut lines).await["method"], "mining.set_extranonce");
                let bare = wallet.strip_prefix("kaspa:").unwrap_or(&wallet);
                for id in 2..=4 {
                    let mut event = auth_event(id, bare);
                    event.id = Some(id.into());
                    handle_authorize(ctx.clone(), event, None, None).await.unwrap();
                    let reply = read_response(&mut lines).await;
                    assert_eq!(reply["id"], id);
                    assert_eq!(reply["result"], true);
                }
                assert_eq!(*ctx.worker_name.lock(), name);
                assert_eq!(*ctx.wallet_addr.lock(), wallet);
                assert!(ctx.canxium_addr.lock().is_empty());
            }
        }
    }

    #[tokio::test]
    async fn handshake_concurrent_auth_has_one_winner() {
        use crate::default_client::handle_authorize;
        let (ctx, mut lines) = wire_client().await;
        let a = test_wallet(2);
        let b = test_wallet(3);
        let other = Arc::new((*ctx).clone());
        let (one, two) = tokio::join!(
            handle_authorize(ctx.clone(), auth_event(1, &format!("{a}.first")), None, None),
            handle_authorize(other, auth_event(2, &format!("{b}.second")), None, None)
        );
        assert_ne!(one.is_ok(), two.is_ok());
        let (id, wallet, worker) = if one.is_ok() { ("1", a, "first") } else { ("2", b, "second") };
        let first = read_response(&mut lines).await;
        assert_eq!(first["id"], id);
        assert_eq!(first["result"], true);
        assert_eq!(read_response(&mut lines).await["error"][0], 24);
        assert_eq!(*ctx.wallet_addr.lock(), wallet);
        assert_eq!(*ctx.worker_name.lock(), worker);
    }

    #[tokio::test]
    async fn handshake_failed_reply_never_publishes_wallet() {
        let (ctx, _lines) = wire_client().await;
        ctx.disconnect();
        let event = auth_event(1, &format!("{}.worker.aux", test_wallet(12)));
        assert!(crate::default_client::handle_authorize(ctx.clone(), event, None, None).await.is_err());
        assert!(ctx.wallet_addr.lock().is_empty());
        assert!(ctx.worker_name.lock().is_empty());
        assert!(ctx.canxium_addr.lock().is_empty());
    }
}
