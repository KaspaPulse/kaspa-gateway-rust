use crate::jsonrpc_event::JsonRpcEvent;
use crate::net_utils::bind_addr_from_port;
use crate::stratum_context::StratumContext;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::io::AsyncReadExt;
use tokio::net::TcpListener;
use tokio::sync::{Semaphore, watch};
use tracing::{debug, error, info, warn};

/// Maximum permitted size (in bytes) for an incomplete Stratum line awaiting `\n`.
/// Legitimate JSON-RPC Stratum messages are well below this; the cap prevents unbounded
/// memory growth when a client sends data without a newline.
pub const MAX_STRATUM_LINE_BYTES: usize = 64 * 1024;
// Security invariant: hard limit on concurrent native socket handlers. Each
// acquired permit lives for the full handler task and is released on exit.
pub const MAX_ACTIVE_STRATUM_CLIENTS: usize = 128;
// Read timeout is five seconds. These are finite budgets, NOT indefinite
// retry loops. Legitimate authorized miners can be idle substantially longer.
const MAX_UNAUTHORIZED_IDLE_TIMEOUTS: u16 = 3;
const MAX_AUTHORIZED_IDLE_TIMEOUTS: u16 = 360;
const MAX_PREAUTH_LIFETIME_SECS: u64 = 30;
const MAX_JSON_MESSAGES_PER_SECOND: u16 = 128;

/// Append received data to the line buffer. Returns `false` if the append would exceed
/// [`MAX_STRATUM_LINE_BYTES`], leaving the buffer unchanged.
pub fn append_line_data(line_buffer: &mut String, data: &str) -> bool {
    if line_buffer.len().saturating_add(data.len()) > MAX_STRATUM_LINE_BYTES {
        return false;
    }
    line_buffer.push_str(data);
    true
}

/// Event handler function type
pub type EventHandler = Arc<
    dyn Fn(
            Arc<StratumContext>,
            JsonRpcEvent,
        )
            -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), Box<dyn std::error::Error + Send + Sync>>> + Send>>
        + Send
        + Sync,
>;

/// Client listener trait
pub trait StratumClientListener: Send + Sync {
    fn on_connect(&self, ctx: Arc<StratumContext>);
    fn on_disconnect(&self, ctx: Arc<StratumContext>);
}

/// State generator function type
pub type StateGenerator = Box<dyn Fn() -> Arc<dyn std::any::Any + Send + Sync> + Send + Sync>;

/// Stratum listener statistics
#[derive(Debug, Default)]
pub struct StratumStats {
    pub disconnects: u64,
}

/// Configuration for the Stratum listener
pub struct StratumListenerConfig {
    pub handler_map: Arc<HashMap<String, EventHandler>>,
    pub on_connect: Arc<dyn Fn(Arc<StratumContext>) + Send + Sync>,
    pub on_disconnect: Arc<dyn Fn(Arc<StratumContext>) + Send + Sync>,
    pub port: String,
}

/// Stratum TCP listener
pub struct StratumListener {
    config: StratumListenerConfig,
    stats: Arc<parking_lot::Mutex<StratumStats>>,
    shutting_down: Arc<std::sync::atomic::AtomicBool>,
}

// Ownership of cleanup follows the handler, including cancellation and panic.
// Keep the permit until the registered client has been removed.
struct ClientCleanup {
    ctx: Arc<StratumContext>,
    on_disconnect: Arc<dyn Fn(Arc<StratumContext>) + Send + Sync>,
    stats: Arc<parking_lot::Mutex<StratumStats>>,
    _permit: tokio::sync::OwnedSemaphorePermit,
}
impl Drop for ClientCleanup {
    fn drop(&mut self) {
        self.ctx.disconnect();
        (self.on_disconnect)(self.ctx.clone());
        let mut stats = self.stats.lock();
        stats.disconnects = stats.disconnects.saturating_add(1);
    }
}

async fn wait_for_shutdown(mut rx: Option<watch::Receiver<bool>>) {
    if let Some(ref mut receiver) = rx {
        loop {
            if *receiver.borrow() || receiver.changed().await.is_err() {
                return;
            }
        }
    } else {
        std::future::pending::<()>().await;
    }
}

impl StratumListener {
    /// Create a new Stratum listener
    pub fn new(config: StratumListenerConfig) -> Self {
        Self {
            config,
            stats: Arc::new(parking_lot::Mutex::new(StratumStats::default())),
            shutting_down: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }

    /// Start listening for connections
    pub async fn listen(&self) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.listen_impl(None).await
    }

    pub async fn listen_with_shutdown(
        &self,
        shutdown_rx: watch::Receiver<bool>,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.listen_impl(Some(shutdown_rx)).await
    }

    async fn listen_impl(
        &self,
        shutdown_rx: Option<watch::Receiver<bool>>,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.shutting_down.store(false, std::sync::atomic::Ordering::Release);
        let addr_str = bind_addr_from_port(&self.config.port);
        let listener =
            TcpListener::bind(&addr_str).await.map_err(|e| format!("failed listening to socket {}: {}", self.config.port, e))?;
        let connection_budget = Arc::new(Semaphore::new(MAX_ACTIVE_STRATUM_CLIENTS));
        let mut handlers = tokio::task::JoinSet::new();
        let stop = wait_for_shutdown(shutdown_rx.clone());
        tokio::pin!(stop);
        debug!("Stratum listener started on {}", self.config.port);

        loop {
            tokio::select! {
                biased;
                _ = &mut stop => break,
                Some(joined) = handlers.join_next(), if !handlers.is_empty() => {
                    if joined.is_err() {
                        warn!("Stratum client handler ended unexpectedly");
                    }
                }
                accepted = listener.accept() => {
                    let (stream, addr) = match accepted {
                        Ok(pair) => pair,
                        Err(error) => {
                            warn!("Stratum accept failed kind={:?}", error.kind());
                            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                            continue;
                        }
                    };
                    let Ok(permit) = Arc::clone(&connection_budget).try_acquire_owned() else {
                        drop(stream);
                        continue;
                    };
                    let ctx = StratumContext::new_owned(
                        addr.ip().to_string(), addr.port(), stream,
                        Arc::new(crate::mining_state::MiningState::new()),
                    );
                    let cleanup = ClientCleanup {
                        ctx: ctx.clone(), on_disconnect: self.config.on_disconnect.clone(),
                        stats: self.stats.clone(), _permit: permit,
                    };
                    (self.config.on_connect)(ctx.clone());
                    let handler_map = self.config.handler_map.clone();
                    let client_shutdown = shutdown_rx.clone();
                    handlers.spawn(async move {
                        let _cleanup = cleanup;
                        tokio::select! {
                            biased;
                            _ = wait_for_shutdown(client_shutdown) => {},
                            _ = Self::spawn_client_listener(ctx, &handler_map) => {},
                        }
                    });
                }
            }
        }

        self.shutting_down.store(true, std::sync::atomic::Ordering::Release);
        drop(listener);
        // Every handler observes the same shutdown signal. Join all of them
        // before returning; cleanup removes the client before releasing capacity.
        while let Some(joined) = handlers.join_next().await {
            if joined.is_err() {
                warn!("Stratum client handler ended unexpectedly during shutdown");
            }
        }
        Ok(())
    }

    /// Spawn a client listener task
    async fn spawn_client_listener(ctx: Arc<StratumContext>, handler_map: &Arc<HashMap<String, EventHandler>>) {
        debug!("[CLIENT_LISTENER] Starting client listener for {}:{}", ctx.remote_addr, ctx.remote_port);
        let mut buffer = [0u8; 1024];
        let mut line_buffer = String::new();
        let mut first_message = true;
        let connection_started = std::time::Instant::now();
        let mut idle_timeouts: u16 = 0;
        let mut message_window_started = std::time::Instant::now();
        let mut message_window_count: u16 = 0;

        loop {
            // Check if disconnected
            if !ctx.connected() {
                debug!("[CLIENT_LISTENER] Client {}:{} disconnected", ctx.remote_addr, ctx.remote_port);
                break;
            }

            // Close slow handshakes even if a peer trickles 1 byte at a time.
            // Authenticated miners are identified from upstream state, not from
            // merely sending a syntactically valid (possibly malicious) frame.
            let authorized = !ctx.worker_name.lock().is_empty();
            if !authorized && connection_started.elapsed().as_secs() >= MAX_PREAUTH_LIFETIME_SECS {
                warn!("[SECURITY] Stratum pre-authorization deadline exceeded; closing socket");
                break;
            }
            // Get read half for reading (must drop guard before await)
            let read_half_opt = {
                let mut read_guard = ctx.get_read_half();
                read_guard.take()
            };

            let read_result = if let Some(mut read_half) = read_half_opt {
                // Set read deadline
                #[allow(clippy::arithmetic_side_effects, reason = "ARITH-SAFETY(TIMESTAMP)")]
                let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);

                let result = tokio::time::timeout_at(deadline, read_half.read(&mut buffer)).await;

                // Put read half back
                {
                    let mut read_guard = ctx.get_read_half();
                    if ctx.connected() { *read_guard = Some(read_half); }
                }

                result
            } else {
                // Read half is None, disconnect
                warn!("[CONNECTION] Read half is None for {}, disconnecting", ctx.remote_addr);
                break;
            };

            match read_result {
                Ok(Ok(0)) => {
                    debug!("[CONNECTION] Client socket closed (EOF)");
                    break;
                }
                Ok(Ok(n)) => {
                    idle_timeouts = 0;
                    debug!("[CLIENT_LISTENER] Read {} bytes from {}:{}", n, ctx.remote_addr, ctx.remote_port);

                    // Remove null bytes and process
                    let data: Vec<u8> = buffer[..n].iter().copied().filter(|&b| b != 0).collect();

                    if first_message {
                        let message_str = String::from_utf8_lossy(&data);
                        let first_line = message_str.lines().next().unwrap_or("").trim();
                        if first_line.starts_with("PRI * HTTP/2.0")
                            || first_line.starts_with("PRI * HTTP/2")
                            || first_line == "SM"
                            || first_line.starts_with("GET ")
                            || first_line.starts_with("POST ")
                            || first_line.starts_with("PUT ")
                            || first_line.starts_with("DELETE ")
                            || first_line.starts_with("HEAD ")
                            || first_line.starts_with("OPTIONS ")
                        {
                            warn!("[SECURITY] Non-Stratum protocol rejected ({} bytes)", data.len());
                            ctx.disconnect();
                            return;
                        }
                        first_message = false;
                    }

                    let chunk = String::from_utf8_lossy(&data);
                    if !append_line_data(&mut line_buffer, &chunk) {
                        warn!(
                            "[CONNECTION] Client {}:{} exceeded maximum Stratum line size ({} bytes), disconnecting",
                            ctx.remote_addr, ctx.remote_port, MAX_STRATUM_LINE_BYTES
                        );
                        ctx.disconnect();
                        break;
                    }

                    // Process complete lines
                    while let Some(newline_pos) = line_buffer.find('\n') {
                        let line = line_buffer[..newline_pos].trim().to_string();
                        #[allow(clippy::arithmetic_side_effects, reason = "ARITH-SAFETY(INDEX)")]
                        {
                            line_buffer = line_buffer[newline_pos + 1..].to_string();
                        }

                        if !line.is_empty() {
                            // Get client context for detailed logging
                            if line.starts_with("PRI * HTTP/2.0")
                                || line.starts_with("PRI * HTTP/2")
                                || line == "SM"
                                || line.starts_with("GET ")
                                || line.starts_with("POST ")
                                || line.starts_with("PUT ")
                                || line.starts_with("DELETE ")
                                || line.starts_with("HEAD ")
                                || line.starts_with("OPTIONS ")
                            {
                                warn!("[SECURITY] Non-Stratum frame rejected ({} bytes)", line.len());
                                ctx.disconnect();
                                return;
                            }
                            // A bounded message-rate budget also prevents JSON parser CPU
                            // saturation over ONE long-lived authorized connection.
                            if message_window_started.elapsed().as_secs() >= 1 {
                                message_window_started = std::time::Instant::now();
                                message_window_count = 0;
                            }
                            message_window_count = message_window_count.saturating_add(1);
                            if message_window_count > MAX_JSON_MESSAGES_PER_SECOND {
                                warn!("[SECURITY] Stratum message-rate limit exceeded; closing");
                                ctx.disconnect();
                                return;
                            }
                            debug!("[STRATUM] parsing JSON-RPC frame ({} bytes)", line.len());
                            match crate::jsonrpc_event::unmarshal_event(&line) {
                                Ok(event) => {
                                    // Never log JSON-RPC parameter values: mining.authorize
                                    // can contain passwords or miner private metadata.
                                    // Method is clamped to 64 chars to bound log size.
                                    let method_label: String = event.method.chars().take(64).collect();
                                    debug!(
                                        "[STRATUM] parsed method={:?} params_count={} frame_bytes={}",
                                        method_label,
                                        event.params.len(),
                                        line.len()
                                    );
                                    if let Some(handler) = handler_map.get(&event.method) {
                                        if let Err(e) = handler(ctx.clone(), event).await {
                                            // Convert untrusted handler text to a fixed-size
                                            // diagnostic category. Never print raw errors.
                                            let detail = e.to_string();
                                            let category = if detail.contains("stale") || detail.contains("job does not exist") {
                                                "STALE_JOB"
                                            } else if detail.contains("job id is not parsable") {
                                                "INVALID_JOB_ID"
                                            } else {
                                                "HANDLER_REJECTED"
                                            };
                                            warn!("[STRATUM] request declined category={category}");
                                        } else {
                                            debug!("[STRATUM] request processed");
                                        }
                                    }
                                }
                                Err(_e) => {
                                    warn!("[SECURITY] Malformed Stratum JSON rejected ({} bytes)", line.len());
                                    ctx.disconnect();
                                    return;
                                }
                            }
                        }
                    }
                }
                Ok(Err(e)) => {
                    // Check if it's a connection closed error (expected when client disconnects)
                    let error_msg = e.to_string();
                    if error_msg.contains("forcibly closed")
                        || error_msg.contains("Connection reset")
                        || error_msg.contains("Broken pipe")
                        || e.kind() == std::io::ErrorKind::ConnectionReset
                        || e.kind() == std::io::ErrorKind::BrokenPipe
                    {
                        let authorized = !ctx.worker_name.lock().is_empty();
                        if authorized {
                            info!("[CONNECTION] Stratum authorized client disconnected kind={:?}", e.kind());
                        } else {
                            debug!("[CONNECTION] Stratum preauth client disconnected kind={:?}", e.kind());
                        }
                    } else {
                        error!("[CONNECTION] Stratum socket I/O error kind={:?}", e.kind());
                    }
                    break;
                }
                Err(_) => {
                    idle_timeouts = idle_timeouts.saturating_add(1);
                    let authorized = !ctx.worker_name.lock().is_empty();
                    let max_idle = if authorized { MAX_AUTHORIZED_IDLE_TIMEOUTS } else { MAX_UNAUTHORIZED_IDLE_TIMEOUTS };
                    if idle_timeouts >= max_idle {
                        warn!("[SECURITY] Stratum connection idle-time budget reached; closing");
                        break;
                    }
                    continue;
                }
            }
        }

        ctx.disconnect();
    }

    /// Handle an event
    pub fn handle_event(
        &self,
        _ctx: Arc<StratumContext>,
        event: JsonRpcEvent,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        if let Some(_handler) = self.config.handler_map.get(&event.method) {
            // Note: This is a sync wrapper - actual handlers should be async
            // For now, we'll handle this in spawn_client_listener
            Ok(())
        } else {
            Ok(())
        }
    }
}
