use crate::jsonrpc_event::{JsonRpcEvent, JsonRpcResponse};
use crate::stratum_context::StratumContext;
use kaspa_addresses::Address;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;

/// Default logger configuration
pub fn default_logger() {
    // Logger is configured via tracing-subscriber in main
    // This function is kept for API compatibility
}

/// Default handler map
pub fn default_handlers() -> HashMap<String, crate::stratum_listener::EventHandler> {
    let mut handlers = HashMap::new();

    handlers.insert(
        "mining.subscribe".to_string(),
        Arc::new(|ctx: Arc<StratumContext>, event: JsonRpcEvent| {
            let ctx = ctx.clone();
            let event = event.clone();
            Box::pin(async move { handle_subscribe(ctx, event, None).await })
                as std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), Box<dyn std::error::Error + Send + Sync>>> + Send>>
        }) as crate::stratum_listener::EventHandler,
    );

    handlers.insert(
        "mining.extranonce.subscribe".to_string(),
        Arc::new(|ctx: Arc<StratumContext>, event: JsonRpcEvent| {
            let ctx = ctx.clone();
            let event = event.clone();
            Box::pin(async move { handle_extranonce_subscribe(ctx, event).await })
                as std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), Box<dyn std::error::Error + Send + Sync>>> + Send>>
        }) as crate::stratum_listener::EventHandler,
    );

    handlers.insert(
        "mining.authorize".to_string(),
        Arc::new(|ctx: Arc<StratumContext>, event: JsonRpcEvent| {
            let ctx = ctx.clone();
            let event = event.clone();
            Box::pin(async move {
                // Default handler - no client_handler/kaspa_api (will use polling fallback)
                handle_authorize(ctx, event, None, None).await
            })
                as std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), Box<dyn std::error::Error + Send + Sync>>> + Send>>
        }) as crate::stratum_listener::EventHandler,
    );

    handlers.insert(
        "mining.submit".to_string(),
        Arc::new(|ctx: Arc<StratumContext>, event: JsonRpcEvent| {
            let ctx = ctx.clone();
            let event = event.clone();
            Box::pin(async move { handle_submit(ctx, event).await })
                as std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), Box<dyn std::error::Error + Send + Sync>>> + Send>>
        }) as crate::stratum_listener::EventHandler,
    );

    handlers
}

/// Handle subscribe request
pub async fn handle_subscribe(
    ctx: Arc<StratumContext>,
    event: JsonRpcEvent,
    client_handler: Option<Arc<crate::client_handler::ClientHandler>>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    // Handshake input may contain credentials, worker labels and arbitrary IDs.
    tracing::info!(client_id = ?ctx.id(), fields = event.params.len(), "[HANDSHAKE] subscribe");

    let mut subscribed = ctx.subscribed.lock().await;
    let remote_app = event.params.first().and_then(Value::as_str).unwrap_or_default();
    let conflict = if *subscribed { ctx.remote_app.lock().as_str() != remote_app } else { !ctx.wallet_addr.lock().is_empty() };
    if conflict {
        ctx.reply(JsonRpcResponse::error(event.id, 20, "Reconnect to change subscription", None)).await?;
        return Err("subscription conflict".into());
    }
    if !*subscribed {
        *ctx.remote_app.lock() = remote_app.to_owned();
        if let Some(handler) = client_handler {
            handler.assign_extranonce_for_miner(&ctx, remote_app);
        }
        *subscribed = true;
    }

    let extranonce = ctx.extranonce.lock().clone();

    // Check if this is a Bitmain miner - use same detection logic as assign_extranonce_for_miner
    // (case-insensitive matching for consistency)
    let remote_app_lower = remote_app.to_lowercase();
    let is_bitmain = remote_app_lower.contains("godminer") || remote_app_lower.contains("bitmain") || remote_app_lower.contains("antminer");
    tracing::debug!(is_bitmain, "[SUBSCRIBE] Response format selected");
    let response = if is_bitmain {
        // Bitmain format - extranonce in subscribe response
        let extranonce2_size = 8 - (extranonce.len() / 2);
        JsonRpcResponse::new(
            &event,
            Some(Value::Array(vec![Value::Null, Value::String(extranonce.clone()), Value::Number(extranonce2_size.into())])),
            None,
        )
    } else {
        // Standard format (for IceRiver, BzMiner, and other miners)
        JsonRpcResponse::new(&event, Some(Value::Array(vec![Value::Bool(true), Value::String("EthereumStratum/1.0.0".to_string())])), None)
    };

    ctx.reply(response).await.map_err(|e| format!("failed to send response to subscribe: {}", e))?;

    Ok(())
}

/// Handle extranonce subscribe request
async fn handle_extranonce_subscribe(
    ctx: Arc<StratumContext>,
    event: JsonRpcEvent,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    tracing::debug!(client_id = ?ctx.id(), "[EXTRANONCE_SUBSCRIBE] Requested");

    let response = JsonRpcResponse::new(&event, Some(Value::Bool(true)), None);
    ctx.reply(response).await.map_err(|e| format!("failed to send response to extranonce subscribe: {}", e))?;

    Ok(())
}

/// Handle authorize request
/// If client_handler and kaspa_api are provided, sends immediate job after authorization
pub async fn handle_authorize(
    ctx: Arc<StratumContext>,
    event: JsonRpcEvent,
    client_handler: Option<Arc<crate::client_handler::ClientHandler>>,
    kaspa_api: Option<Arc<dyn crate::share_handler::KaspaApiTrait + Send + Sync>>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    tracing::info!(client_id = ?ctx.id(), fields = event.params.len(), "[HANDSHAKE] authorize");

    let handshake = ctx.subscribed.lock().await;
    let mut parts = event.params.first().and_then(Value::as_str).unwrap_or_default().split('.');
    let Some(address) = clean_wallet(parts.next().unwrap_or_default()) else {
        ctx.reply(JsonRpcResponse::error(event.id, 24, "Invalid wallet", None)).await?;
        return Err("invalid wallet".into());
    };
    let worker = parts.next().unwrap_or_default();
    let worker_name = if worker.trim().is_empty() { ctx.default_worker_name() } else { worker.to_owned() };
    let canxium_address = parts.next().filter(|s| !s.is_empty()).map(process_canxium_address).unwrap_or_default();

    // Outstanding jobs and duplicate tracking belong to this connection's original identity.
    let current = ctx.wallet_addr.lock().clone();
    if !current.is_empty() {
        let same_worker = *ctx.worker_name.lock() == worker_name;
        let same_aux = *ctx.canxium_addr.lock() == canxium_address;
        if current != address || !same_worker || !same_aux {
            ctx.reply(JsonRpcResponse::error(event.id, 24, "Reconnect to change worker", None)).await?;
            return Err("authorization conflict".into());
        }
        ctx.reply(JsonRpcResponse::success(event.id, Value::Bool(true))).await?;
        return Ok(());
    }

    ctx.reply(JsonRpcResponse::success(event.id, Value::Bool(true))).await?;
    tracing::info!(client_id = ?ctx.id(), "[HANDSHAKE] authorized");

    // CRITICAL: Message order for IceRiver must be:
    // 1. authorize response (done above)
    // 2. extranonce (if enabled) - MUST complete before difficulty/job
    // 3. difficulty
    // 4. job

    if !ctx.extranonce.lock().is_empty() {
        send_extranonce(ctx.clone()).await?;
    }

    // Polling sees a nonempty wallet as ready. Publish it last, after both wire writes.
    *ctx.worker_name.lock() = worker_name;
    *ctx.canxium_addr.lock() = canxium_address;
    *ctx.wallet_addr.lock() = address;
    if let Some(ref handler) = client_handler {
        handler.sync_worker_prom_metrics(&ctx);
    }
    drop(handshake);

    // CRITICAL: Send immediate job after authorization (IceRiver KS2L expects this)
    // Don't wait for polling loop - send job immediately
    // Difficulty will be sent inside send_immediate_job_to_client
    if let (Some(client_handler), Some(kaspa_api)) = (client_handler, kaspa_api) {
        client_handler.send_immediate_job_to_client(ctx.clone(), kaspa_api).await;
    } else {
        // Fallback: let polling loop handle it (may cause disconnects for IceRiver)
        tracing::warn!(
            "[AUTHORIZE] WARNING: No client_handler/kaspa_api available - job will be sent by polling loop (may cause IceRiver disconnect)"
        );
    }

    Ok(())
}

/// Handle submit request (stub - actual implementation in share_handler)
async fn handle_submit(ctx: Arc<StratumContext>, event: JsonRpcEvent) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    tracing::debug!(client_id = ?ctx.id(), fields = event.params.len(), "[SUBMIT] Received");
    Ok(())
}

/// Process Canxium address
fn process_canxium_address(address: &str) -> String {
    let mut addr = address.to_string();

    // Remove 0x prefix if present
    if addr.starts_with("0x") {
        addr = addr[2..].to_string();
    } else if addr.to_lowercase().starts_with("canxiuminer:0x") {
        // If it has both prefixes, remove the 0x part
        let prefix = &addr[.."canxiuminer:".len()];
        let address_part = &addr["canxiuminer:0x".len()..];
        addr = format!("{}{}", prefix, address_part);
    }

    // Make sure the address has the canxiuminer: prefix
    if !addr.to_lowercase().starts_with("canxiuminer:") {
        addr = format!("canxiuminer:{}", addr);
    }

    addr
}

/// Accept only a complete, canonical Kaspa address. Preserve prefix-free mainnet input.
fn clean_wallet(input: &str) -> Option<String> {
    if !input.is_ascii() || input.len() > "kaspatest:".len() + 63 {
        return None;
    }
    let (prefix, payload) = input.split_once(':').unwrap_or(("kaspa", input));

    // The pinned decoder constructs Address::new with an asserted payload length.
    // Check the version byte (two leading 5-bit symbols) and size before it runs.
    let symbol = |byte: u8| b"qpzry9x8gf2tvdw0s3jn54khce6mua7l".iter().position(|b| *b == byte).map(|n| n as u8);
    let [hi, lo, ..] = payload.as_bytes() else { return None };
    let version = kaspa_addresses::Version::try_from((symbol(*hi)? << 3) | (symbol(*lo)? >> 2)).ok()?;
    let symbols = ((1 + version.public_key_len()) * 8).div_ceil(5);
    if payload.len() != symbols + 8 {
        return None;
    }
    let address = format!("{prefix}:{payload}");
    let parsed = Address::try_from(address.as_str()).ok()?;
    (parsed.to_string() == address).then_some(address)
}

/// Send extranonce to client
async fn send_extranonce(ctx: Arc<StratumContext>) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let remote_app = ctx.remote_app.lock().clone();
    let extranonce = ctx.extranonce.lock().clone();

    // Bitmain requires extranonce2_size parameter - use same detection logic as assign_extranonce_for_miner
    // (case-insensitive matching for consistency)
    let remote_app_lower = remote_app.to_lowercase();
    let is_bitmain = remote_app_lower.contains("godminer") || remote_app_lower.contains("bitmain") || remote_app_lower.contains("antminer");

    let params = if is_bitmain {
        let extranonce2_size = 8 - (extranonce.len() / 2);
        vec![Value::String(extranonce.clone()), Value::Number(extranonce2_size.into())]
    } else {
        vec![Value::String(extranonce.clone())]
    };

    // IceRiver expects minimal notification format (method + params only, no id or jsonrpc)
    let is_iceriver = remote_app.contains("IceRiver");

    if is_iceriver {
        ctx.send_notification("mining.set_extranonce", params).await.map_err(|e| format!("failed to set extranonce: {}", e))?;
    } else {
        // For non-IceRiver, use standard JSON-RPC format with jsonrpc field
        let event = JsonRpcEvent::new(None, "mining.set_extranonce", params);
        ctx.send(event).await.map_err(|e| format!("failed to set extranonce: {}", e))?;
    }

    Ok(())
}
