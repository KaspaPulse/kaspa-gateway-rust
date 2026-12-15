use crate::jsonrpc_event::{JsonRpcEvent, JsonRpcResponse};
use parking_lot::Mutex;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;
use tokio::sync::mpsc;

/// Error for disconnected clients
#[derive(Debug, thiserror::Error)]
#[error("disconnecting")]
pub struct ErrorDisconnected;

/// Context summary for logging
#[derive(Debug, Clone)]
pub struct ContextSummary {
    pub remote_addr: String,
    pub remote_port: u16,
    pub wallet_addr: String,
    pub worker_name: String,
    pub remote_app: String,
}

/// Stratum client context
pub struct StratumContext {
    pub remote_addr: String,
    pub remote_port: u16,
    pub wallet_addr: Arc<Mutex<String>>,
    pub worker_name: Arc<Mutex<String>>,
    pub canxium_addr: Arc<Mutex<String>>,
    pub remote_app: Arc<Mutex<String>>,
    // One handshake at a time across clones. Empty app labels and empty extranonces are both valid.
    pub(crate) subscribed: Arc<tokio::sync::Mutex<bool>>,
    pub id: Arc<Mutex<i32>>,
    pub extranonce: Arc<Mutex<String>>,
    pub state: Arc<crate::mining_state::MiningState>,
    disconnecting: Arc<AtomicBool>,
    closed: tokio::sync::watch::Sender<bool>,
    write_lock: Arc<AtomicBool>,
    read_half: Arc<Mutex<Option<tokio::io::ReadHalf<TcpStream>>>>,
    write_half: Arc<Mutex<Option<tokio::io::WriteHalf<TcpStream>>>>,
}

struct WriteAttempt<'a> {
    ctx: &'a StratumContext,
    complete: bool,
}

impl Drop for WriteAttempt<'_> {
    fn drop(&mut self) {
        if !self.complete {
            self.ctx.disconnect();
        }
        self.ctx.write_lock.store(false, Ordering::Release);
    }
}

async fn write_frame_once<W: tokio::io::AsyncWrite + Unpin>(
    writer: &mut W,
    data: &[u8],
    budget: Duration,
) -> Result<(), ErrorDisconnected> {
    match tokio::time::timeout(budget, writer.write_all(data)).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => {
            tracing::warn!("Stratum write failed kind={:?}; closing", error.kind());
            Err(ErrorDisconnected)
        }
        Err(_) => {
            tracing::warn!("Stratum write deadline exceeded; closing without replay");
            Err(ErrorDisconnected)
        }
    }
}

impl StratumContext {
    pub fn new(
        remote_addr: String,
        remote_port: u16,
        stream: TcpStream,
        state: Arc<crate::mining_state::MiningState>,
        on_disconnect: mpsc::UnboundedSender<Arc<StratumContext>>,
    ) -> Arc<Self> {
        // Keep the public constructor signature for existing callers. The
        // listener owns cleanup directly; no queued disconnect notifications.
        let _ = on_disconnect;
        Self::new_owned(remote_addr, remote_port, stream, state)
    }

    pub(crate) fn new_owned(
        remote_addr: String,
        remote_port: u16,
        stream: TcpStream,
        state: Arc<crate::mining_state::MiningState>,
    ) -> Arc<Self> {
        let (read_half, write_half) = tokio::io::split(stream);
        Arc::new(Self {
            remote_addr,
            remote_port,
            wallet_addr: Arc::new(Mutex::new(String::new())),
            worker_name: Arc::new(Mutex::new(String::new())),
            canxium_addr: Arc::new(Mutex::new(String::new())),
            remote_app: Arc::new(Mutex::new(String::new())),
            subscribed: Arc::new(tokio::sync::Mutex::new(false)),
            id: Arc::new(Mutex::new(0)),
            extranonce: Arc::new(Mutex::new(String::new())),
            state,
            disconnecting: Arc::new(AtomicBool::new(false)),
            closed: tokio::sync::watch::channel(false).0,
            write_lock: Arc::new(AtomicBool::new(false)),
            read_half: Arc::new(Mutex::new(Some(read_half))),
            write_half: Arc::new(Mutex::new(Some(write_half))),
        })
    }

    /// Check if client is connected
    pub fn connected(&self) -> bool {
        !self.disconnecting.load(Ordering::Acquire)
    }

    /// Get client ID
    pub fn id(&self) -> Option<i32> {
        let id = *self.id.lock();
        if id > 0 { Some(id) } else { None }
    }

    /// Set client ID
    pub fn set_id(&self, id: i32) {
        *self.id.lock() = id;
    }

    /// Get context summary
    pub fn summary(&self) -> ContextSummary {
        ContextSummary {
            remote_addr: self.remote_addr.clone(),
            remote_port: self.remote_port,
            wallet_addr: self.wallet_addr.lock().clone(),
            worker_name: self.worker_name.lock().clone(),
            remote_app: self.remote_app.lock().clone(),
        }
    }

    /// Get remote address string
    pub fn remote_addr(&self) -> &str {
        &self.remote_addr
    }

    /// Get remote port
    pub fn remote_port(&self) -> u16 {
        self.remote_port
    }

    /// Assign a stable display label when the miner omits `wallet.worker` in authorize.
    ///
    /// Uses connection id (`asic-3`), not IP, so Prometheus/dashboard metrics stay non-empty and
    /// do not leak addresses.
    pub fn ensure_default_worker_name(&self) {
        let mut name = self.worker_name.lock();
        if !name.trim().is_empty() {
            return;
        }
        *name = self.default_worker_name();
    }

    pub(crate) fn default_worker_name(&self) -> String {
        if let Some(id) = self.id() { format!("asic-{}", id) } else { format!("asic-{}", self.remote_port) }
    }

    /// Worker label for stats, Prometheus, and dashboard (never empty after authorize).
    pub fn effective_worker_name(&self) -> String {
        self.ensure_default_worker_name();
        self.worker_name.lock().clone()
    }

    /// Send a JSON-RPC response
    pub async fn reply(&self, response: JsonRpcResponse) -> Result<(), ErrorDisconnected> {
        if self.disconnecting.load(Ordering::Acquire) {
            return Err(ErrorDisconnected);
        }

        let json = serde_json::to_string(&response).map_err(|_| ErrorDisconnected)?;
        let data = format!("{}\n", json);

        // Security: only log bounded wire metadata; raw payload and miner identity are redacted.
        tracing::debug!("[STRATUM_OUTBOUND] reply bytes={}", data.len());

        self.write_data(data.as_bytes()).await?;
        Ok(())
    }

    /// Send a JSON-RPC event
    pub async fn send(&self, event: JsonRpcEvent) -> Result<(), ErrorDisconnected> {
        if self.disconnecting.load(Ordering::Acquire) {
            return Err(ErrorDisconnected);
        }

        let json = serde_json::to_string(&event).map_err(|_| ErrorDisconnected)?;
        let data = format!("{}\n", json);

        // Security: only log bounded wire metadata; raw payload and miner identity are redacted.
        tracing::debug!("[STRATUM_OUTBOUND] event bytes={}", data.len());

        self.write_data(data.as_bytes()).await?;
        Ok(())
    }

    /// Send a minimal Stratum notification (method + params only, no id or jsonrpc)
    /// This matches the format used by the stratum crate and expected by IceRiver ASICs
    pub async fn send_notification(&self, method: &str, params: Vec<serde_json::Value>) -> Result<(), ErrorDisconnected> {
        if self.disconnecting.load(Ordering::Acquire) {
            return Err(ErrorDisconnected);
        }

        // Manually construct JSON without id or jsonrpc fields (matches StratumNotification format)
        let notification = serde_json::json!({
            "method": method,
            "params": params
        });

        let json = serde_json::to_string(&notification).map_err(|_| ErrorDisconnected)?;
        let data = format!("{}\n", json);

        // Security: only log bounded wire metadata; raw payload and miner identity are redacted.
        tracing::debug!("[STRATUM_OUTBOUND] notification bytes={}", data.len());

        self.write_data(data.as_bytes()).await?;
        Ok(())
    }

    /// Serialize writes; retry lock contention only, never an attempted frame.
    async fn write_data(&self, data: &[u8]) -> Result<(), ErrorDisconnected> {
        for _ in 0..3 {
            if !self.connected() {
                return Err(ErrorDisconnected);
            }
            if self.write_lock.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
                tokio::time::sleep(Duration::from_millis(10)).await;
                continue;
            }
            let mut attempt = WriteAttempt { ctx: self, complete: false };
            if !self.connected() {
                return Err(ErrorDisconnected);
            }
            let half = self.write_half.lock().take();
            let Some(mut writer) = half else {
                return Err(ErrorDisconnected);
            };
            tokio::select! {
                biased;
                _ = self.disconnected() => return Err(ErrorDisconnected),
                written = write_frame_once(&mut writer, data, Duration::from_secs(5)) => written?,
            }
            // A concurrent disconnect must not resurrect the socket half.
            let mut slot = self.write_half.lock();
            if !self.connected() {
                drop(slot);
                return Err(ErrorDisconnected);
            }
            *slot = Some(writer);
            drop(slot);
            attempt.complete = true;
            return Ok(());
        }
        Err(ErrorDisconnected)
    }

    /// Reply with stale share error
    pub async fn reply_stale_share(&self, id: Option<Value>) -> Result<(), ErrorDisconnected> {
        tracing::debug!("[BRIDGE->ASIC] Preparing STALE SHARE response (Error Code: 21, Job not found)");
        self.reply(JsonRpcResponse::error(id, 21, "Job not found", None)).await
    }

    /// Reply with duplicate share error
    pub async fn reply_dupe_share(&self, id: Option<Value>) -> Result<(), ErrorDisconnected> {
        tracing::debug!("[BRIDGE->ASIC] Preparing DUPLICATE SHARE response (Error Code: 22, Duplicate share submitted)");
        self.reply(JsonRpcResponse::error(id, 22, "Duplicate share submitted", None)).await
    }

    /// Reply with bad share error
    pub async fn reply_bad_share(&self, id: Option<Value>) -> Result<(), ErrorDisconnected> {
        tracing::debug!("[BRIDGE->ASIC] Preparing BAD SHARE response (Error Code: 20, Unknown problem)");
        self.reply(JsonRpcResponse::error(id, 20, "Unknown problem", None)).await
    }

    /// Reply with low difficulty share error
    pub async fn reply_low_diff_share(&self, id: &serde_json::Value) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        tracing::debug!("[BRIDGE->ASIC] Preparing LOW DIFFICULTY SHARE response (Error Code: 23, Invalid difficulty)");
        self.reply(JsonRpcResponse::error(Some(id.clone()), 23, "Invalid difficulty", None))
            .await
            .map_err(|e| Box::new(std::io::Error::other(e.to_string())) as Box<dyn std::error::Error + Send + Sync>)
    }

    /// Send a response (async)
    #[allow(dead_code)]
    async fn send_response(&self, response: JsonRpcResponse) -> Result<(), ErrorDisconnected> {
        let json = serde_json::to_string(&response).map_err(|_| ErrorDisconnected)?;
        let data = format!("{}\n", json);
        self.write_data(data.as_bytes()).await
    }

    // A task may subscribe after the caller has already disconnected.
    // send_replace below retains that terminal value even with no receivers.
    pub(crate) async fn disconnected(&self) {
        let mut rx = self.closed.subscribe();
        let _ = rx.wait_for(|closed| *closed).await;
    }

    /// Disconnect the client
    pub fn disconnect(&self) {
        if !self.disconnecting.swap(true, Ordering::AcqRel) {
            self.closed.send_replace(true);
            tracing::debug!("Stratum client disconnecting");
            // The reader and any current writer can already own their halves.
            // Wake the reader and cancel background jobs without locking labels.
            drop(self.write_half.lock().take());
            drop(self.read_half.lock().take());
        }
    }

    /// Get a reference to the read half (for reading)
    pub fn get_read_half(&self) -> parking_lot::MutexGuard<'_, Option<tokio::io::ReadHalf<TcpStream>>> {
        self.read_half.lock()
    }
}

impl Clone for StratumContext {
    fn clone(&self) -> Self {
        Self {
            remote_addr: self.remote_addr.clone(),
            remote_port: self.remote_port,
            wallet_addr: self.wallet_addr.clone(),
            worker_name: self.worker_name.clone(),
            canxium_addr: self.canxium_addr.clone(),
            remote_app: self.remote_app.clone(),
            subscribed: self.subscribed.clone(),
            id: self.id.clone(),
            extranonce: self.extranonce.clone(),
            state: self.state.clone(),
            disconnecting: self.disconnecting.clone(),
            closed: self.closed.clone(),
            write_lock: self.write_lock.clone(),
            read_half: self.read_half.clone(),
            write_half: self.write_half.clone(),
        }
    }
}

use serde_json::Value;

#[cfg(test)]
mod io_hardening_tests {
    use super::*;
    use std::{
        io,
        pin::Pin,
        task::{Context, Poll},
    };
    use tokio::io::{AsyncReadExt, AsyncWrite};
    struct PartialThenPending {
        accepted: usize,
    }
    impl AsyncWrite for PartialThenPending {
        fn poll_write(mut self: Pin<&mut Self>, _: &mut Context<'_>, data: &[u8]) -> Poll<io::Result<usize>> {
            if self.accepted == 0 {
                self.accepted = data.len().min(3);
                Poll::Ready(Ok(self.accepted))
            } else {
                Poll::Pending
            }
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }
    async fn pair() -> (Arc<StratumContext>, TcpStream) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
        let (server, addr) = listener.accept().await.unwrap();
        let (tx, _rx) = mpsc::unbounded_channel();
        (StratumContext::new(addr.ip().to_string(), addr.port(), server, Arc::new(crate::mining_state::MiningState::new()), tx), client)
    }
    #[tokio::test]
    async fn partial_frame_timeout_is_terminal_for_attempt() {
        let mut writer = PartialThenPending { accepted: 0 };
        assert!(write_frame_once(&mut writer, b"abcdef\n", Duration::from_millis(20)).await.is_err());
        assert_eq!(writer.accepted, 3);
    }
    #[tokio::test]
    async fn abandoned_write_guard_disconnects_and_releases_lock() {
        let (ctx, mut peer) = pair().await;
        ctx.write_lock.store(true, Ordering::Release);
        drop(WriteAttempt { ctx: &ctx, complete: false });
        assert!(!ctx.connected());
        assert!(!ctx.write_lock.load(Ordering::Acquire));
        assert!(ctx.write_data(b"late\n").await.is_err());
        let mut byte = [0u8; 1];
        assert_eq!(tokio::time::timeout(Duration::from_secs(1), peer.read(&mut byte)).await.unwrap().unwrap(), 0);
    }
    #[tokio::test]
    async fn successful_frames_written_once_in_order() {
        let (ctx, mut peer) = pair().await;
        ctx.write_data(b"one\n").await.unwrap();
        ctx.write_data(b"two\n").await.unwrap();
        let mut bytes = [0u8; 8];
        tokio::time::timeout(Duration::from_secs(1), peer.read_exact(&mut bytes)).await.unwrap().unwrap();
        assert_eq!(&bytes, b"one\ntwo\n");
        assert!(ctx.connected());
        assert!(!ctx.write_lock.load(Ordering::Acquire));
        ctx.disconnect();
    }
}
