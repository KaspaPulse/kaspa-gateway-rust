use crate::jsonrpc_event::JsonRpcEvent;
use crate::net_utils::bind_addr_from_port;
use crate::stratum_context::StratumContext;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::io::AsyncReadExt;
use tokio::net::TcpListener;
use tokio::sync::{Semaphore, watch};
use tracing::{debug, warn};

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
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), Box<dyn std::error::Error + Send + Sync>>> + Send>>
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

async fn wait_for_shutdown(rx: Option<watch::Receiver<bool>>) {
    if let Some(mut rx) = rx {
        // wait_for observes the initial value. Loss of the owner also stops work.
        let _ = rx.wait_for(|stopped| *stopped).await;
    } else {
        std::future::pending::<()>().await;
    }
}

// A read can contain part of a UTF-8 code point or more than one frame.
// Bound each line independently. Ignore miner NUL padding as before, but
// count it against the wire limit so unterminated padding is bounded too.
#[derive(Default)]
struct Frame {
    bytes: Vec<u8>,
    received: usize,
}
impl Frame {
    fn push(&mut self, part: &[u8]) -> Result<Option<&str>, ()> {
        if self.received == 0 {
            self.bytes.clear();
        }
        let payload = part.strip_suffix(b"\n");
        let data = payload.unwrap_or(part);
        self.received = self.received.saturating_add(data.len());
        if self.received > MAX_STRATUM_LINE_BYTES {
            return Err(());
        }
        self.bytes.extend(data.iter().copied().filter(|&b| b != 0));
        if payload.is_none() {
            return Ok(None);
        }
        self.received = 0;
        std::str::from_utf8(&self.bytes).map(|s| Some(s.trim())).map_err(|_| ())
    }
}

struct MessageWindow {
    start: tokio::time::Instant,
    count: u16,
}
impl MessageWindow {
    fn new(start: tokio::time::Instant) -> Self {
        Self { start, count: 0 }
    }
    fn admit(&mut self, now: tokio::time::Instant) -> bool {
        if now.saturating_duration_since(self.start).as_secs() >= 1 {
            self.start = now;
            self.count = 0;
        }
        self.count = self.count.saturating_add(1);
        self.count <= MAX_JSON_MESSAGES_PER_SECOND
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

    pub async fn listen_with_shutdown(&self, shutdown_rx: watch::Receiver<bool>) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.listen_impl(Some(shutdown_rx)).await
    }

    async fn listen_impl(&self, shutdown_rx: Option<watch::Receiver<bool>>) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.shutting_down.store(false, std::sync::atomic::Ordering::Release);
        if shutdown_rx.as_ref().is_some_and(|rx| *rx.borrow() || rx.has_changed().is_err()) {
            self.shutting_down.store(true, std::sync::atomic::Ordering::Release);
            return Ok(());
        }
        let addr_str = bind_addr_from_port(&self.config.port);
        let listener = TcpListener::bind(&addr_str).await.map_err(|e| format!("failed listening to socket {}: {}", self.config.port, e))?;
        self.accept_bound(listener, shutdown_rx).await
    }

    async fn accept_bound(
        &self, listener: TcpListener, shutdown_rx: Option<watch::Receiver<bool>>,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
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
    // Consume the read half once. The task owns it until EOF, stop or cancellation.
    async fn spawn_client_listener(ctx: Arc<StratumContext>, handler_map: &Arc<HashMap<String, EventHandler>>) {
        use tokio::time::{Duration, Instant, timeout};
        let Some(mut reader) = ctx.get_read_half().take() else {
            return;
        };
        let mut buf = [0u8; 4096];
        let mut frame = Frame::default();
        let mut idle = 0u16;
        let mut window = MessageWindow::new(Instant::now());
        let preauth_deadline = Instant::now() + Duration::from_secs(MAX_PREAUTH_LIFETIME_SECS);
        let disconnected = ctx.disconnected();
        tokio::pin!(disconnected);
        while ctx.connected() {
            let authorized = !ctx.wallet_addr.lock().is_empty();
            let mut budget = Duration::from_secs(5);
            if !authorized {
                budget = budget.min(preauth_deadline.saturating_duration_since(Instant::now()));
                if budget.is_zero() {
                    return;
                }
            }
            // Wake idle reads immediately on server-side disconnect. Do not
            // interrupt a submitted share while a handler is processing it.
            let read = tokio::select! {
                biased;
                _ = &mut disconnected => return,
                read = timeout(budget, reader.read(&mut buf)) => read,
            };
            let n = match read {
                Ok(Ok(0)) => return,
                Ok(Ok(n)) => {
                    idle = 0;
                    n
                }
                Ok(Err(err)) => {
                    debug!("Stratum connection ended kind={:?}", err.kind());
                    return;
                }
                Err(_) => {
                    idle = idle.saturating_add(1);
                    let limit = if authorized { MAX_AUTHORIZED_IDLE_TIMEOUTS } else { MAX_UNAUTHORIZED_IDLE_TIMEOUTS };
                    if idle >= limit {
                        return;
                    }
                    continue;
                }
            };
            for part in buf[..n].split_inclusive(|&b| b == b'\n') {
                if !ctx.connected() {
                    return;
                }
                let line = match frame.push(part) {
                    Ok(Some(line)) => line,
                    Ok(None) => continue,
                    Err(()) => {
                        warn!("Stratum frame exceeds byte limit or has invalid UTF-8");
                        return;
                    }
                };
                if line.is_empty() {
                    continue;
                }
                if !window.admit(Instant::now()) {
                    warn!("Stratum message-rate limit exceeded");
                    return;
                }
                // Only a complete JSON-RPC event is dispatched. Payloads and
                // handler error strings can include a worker identity.
                let Ok(event) = crate::jsonrpc_event::unmarshal_event(line) else {
                    warn!("Malformed Stratum message ({} bytes)", line.len());
                    return;
                };
                if let Some(handler) = handler_map.get(&event.method) {
                    if handler(ctx.clone(), event).await.is_err() {
                        warn!("Stratum handler declined request");
                    }
                }
            }
        }
    }

    /// Handle an event
    pub fn handle_event(&self, _ctx: Arc<StratumContext>, event: JsonRpcEvent) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        if let Some(_handler) = self.config.handler_map.get(&event.method) {
            // Note: This is a sync wrapper - actual handlers should be async
            // For now, we'll handle this in spawn_client_listener
            Ok(())
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod listener_regression {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;
    use tokio::net::TcpStream;
    use tokio::time::{sleep, timeout};

    struct Fixture {
        listener: Arc<StratumListener>,
        addr: std::net::SocketAddr,
        socket: Option<TcpListener>,
        connected: Arc<AtomicUsize>,
        cleaned: Arc<AtomicUsize>,
    }

    impl Fixture {
        async fn new(handlers: HashMap<String, EventHandler>) -> Self {
            let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = socket.local_addr().unwrap();
            assert!(addr.ip().is_loopback());
            let connected = Arc::new(AtomicUsize::new(0));
            let cleaned = Arc::new(AtomicUsize::new(0));
            let up = connected.clone();
            let down = cleaned.clone();
            let config = StratumListenerConfig {
                port: addr.to_string(),
                handler_map: Arc::new(handlers),
                on_connect: Arc::new(move |ctx| {
                    assert!(ctx.connected());
                    up.fetch_add(1, Ordering::SeqCst);
                }),
                on_disconnect: Arc::new(move |ctx| {
                    assert!(!ctx.connected());
                    down.fetch_add(1, Ordering::SeqCst);
                }),
            };
            Self { listener: Arc::new(StratumListener::new(config)), addr, socket: Some(socket), connected, cleaned }
        }

        fn start(&mut self, rx: watch::Receiver<bool>) -> tokio::task::JoinHandle<()> {
            let listener = self.listener.clone();
            // Transfer the original socket. Rebinding a dropped ephemeral port
            // allowed parallel tests to connect to the wrong listener.
            let socket = self.socket.take().expect("fixture started twice");
            tokio::spawn(async move { listener.accept_bound(socket, Some(rx)).await.unwrap() })
        }

        async fn connect(&self) -> TcpStream {
            timeout(Duration::from_secs(3), TcpStream::connect(self.addr))
                .await.expect("fixture connect deadline").expect("connect to prebound socket")
        }

        async fn wait_count(count: &AtomicUsize, n: usize) {
            timeout(Duration::from_secs(2), async {
                while count.load(Ordering::SeqCst) < n {
                    sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap_or_else(|_| panic!("callback deadline: expected {n}, observed {}", count.load(Ordering::SeqCst)));
        }
    }

    #[tokio::test]
    async fn shutdown_already_requested_finishes_immediately() {
        let f = Fixture::new(HashMap::new()).await;
        let (_keep_sender, rx) = watch::channel(true);
        timeout(Duration::from_secs(1), f.listener.listen_with_shutdown(rx)).await.expect("pre-existing stop").unwrap();
        assert_eq!(f.connected.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn fixture_retains_its_bound_port_until_accept_starts() {
        let f = Fixture::new(HashMap::new()).await;
        let addr = f.addr;
        assert!(TcpListener::bind(addr).await.is_err(), "fixture released its port before start");
        drop(f);
        let rebound = TcpListener::bind(addr).await.unwrap();
        assert_eq!(rebound.local_addr().unwrap(), addr);
    }

    #[tokio::test]
    async fn peer_eof_cleans_up_without_waiting_for_shutdown() {
        let mut f = Fixture::new(HashMap::new()).await;
        let (stop, rx) = watch::channel(false);
        let task = f.start(rx);
        let peer = f.connect().await;
        Fixture::wait_count(&f.connected, 1).await;
        drop(peer);
        Fixture::wait_count(&f.cleaned, 1).await;
        stop.send(true).unwrap();
        timeout(Duration::from_secs(2), task).await.unwrap().unwrap();
        assert_eq!(f.cleaned.load(Ordering::SeqCst), 1);
        assert_eq!(f.listener.stats.lock().disconnects, 1);
    }

    #[tokio::test]
    async fn shutdown_joins_every_client_before_returning() {
        let mut f = Fixture::new(HashMap::new()).await;
        let (stop, rx) = watch::channel(false);
        let task = f.start(rx);
        let mut peers = Vec::new();
        for _ in 0..4 {
            peers.push(f.connect().await);
        }
        Fixture::wait_count(&f.connected, 4).await;
        stop.send(true).unwrap();
        timeout(Duration::from_secs(2), task).await.unwrap().unwrap();
        assert_eq!(f.cleaned.load(Ordering::SeqCst), 4);
        assert_eq!(f.listener.stats.lock().disconnects, 4);
        let rebound = TcpListener::bind(f.addr).await.unwrap();
        assert_eq!(rebound.local_addr().unwrap(), f.addr);
    }

    #[test]
    fn arbitrary_utf8_splits_preserve_the_original_frame() {
        let msg = "test-\u{639}\u{645}\u{64a}\u{644}";
        for i in 0..=msg.len() {
            let mut frame = Frame::default();
            let bytes = msg.as_bytes();
            assert_eq!(frame.push(&bytes[..i]), Ok(None));
            assert_eq!(frame.push(&bytes[i..]), Ok(None));
            assert_eq!(frame.push(b"\0\r\n"), Ok(Some(msg)));
        }
    }

    #[test]
    fn coalesced_lines_have_independent_limits() {
        let mut bytes = vec![b'x'; MAX_STRATUM_LINE_BYTES];
        bytes.extend(b"\nnext\n");
        let mut parts = bytes.split_inclusive(|&b| b == b'\n');
        let mut f = Frame::default();
        assert_eq!(f.push(parts.next().unwrap()).unwrap().unwrap().len(), MAX_STRATUM_LINE_BYTES);
        assert_eq!(f.push(parts.next().unwrap()), Ok(Some("next")));
        assert_eq!(f.push(&vec![0; MAX_STRATUM_LINE_BYTES]), Ok(None));
        assert!(f.push(b"y\n").is_err());
        assert!(Frame::default().push(b"\xff\n").is_err());
    }

    #[test]
    fn rate_limit_resets_at_the_window_boundary() {
        let now = tokio::time::Instant::now();
        let mut w = MessageWindow::new(now);
        for _ in 0..MAX_JSON_MESSAGES_PER_SECOND {
            assert!(w.admit(now));
        }
        assert!(!w.admit(now + Duration::from_millis(999)));
        assert!(w.admit(now + Duration::from_secs(1)));
    }

    #[tokio::test]
    async fn losing_shutdown_owner_cancels_a_pending_handler() {
        use tokio::io::AsyncWriteExt;
        let entered = Arc::new(tokio::sync::Notify::new());
        let notify = entered.clone();
        let handler: EventHandler = Arc::new(move |_, _| {
            notify.notify_one();
            Box::pin(std::future::pending())
        });
        let mut f = Fixture::new(HashMap::from([("test".into(), handler)])).await;
        let (stop, rx) = watch::channel(false);
        let task = f.start(rx);
        let mut peer = f.connect().await;
        peer.write_all(b"{\"id\":1,\"method\":\"test\",\"params\":[]}\n").await.unwrap();
        timeout(Duration::from_secs(2), entered.notified()).await.unwrap();
        drop(stop);
        timeout(Duration::from_secs(2), task).await.unwrap().unwrap();
        assert_eq!(f.cleaned.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn capacity_is_reclaimed_after_disconnect() {
        let mut f = Fixture::new(HashMap::new()).await;
        let (stop, rx) = watch::channel(false);
        let task = f.start(rx);
        let mut peers = Vec::new();
        for _ in 0..MAX_ACTIVE_STRATUM_CLIENTS {
            peers.push(f.connect().await);
        }
        Fixture::wait_count(&f.connected, MAX_ACTIVE_STRATUM_CLIENTS).await;
        let mut extra = f.connect().await;
        let res = timeout(Duration::from_secs(2), extra.read(&mut [0])).await.unwrap();
        assert!(matches!(res, Ok(0) | Err(_)));
        assert_eq!(f.connected.load(Ordering::SeqCst), MAX_ACTIVE_STRATUM_CLIENTS);
        drop(peers.pop());
        Fixture::wait_count(&f.cleaned, 1).await;
        peers.push(f.connect().await);
        Fixture::wait_count(&f.connected, MAX_ACTIVE_STRATUM_CLIENTS + 1).await;
        stop.send(true).unwrap();
        timeout(Duration::from_secs(3), task).await.unwrap().unwrap();
        assert_eq!(f.cleaned.load(Ordering::SeqCst), MAX_ACTIVE_STRATUM_CLIENTS + 1);
    }

    #[tokio::test]
    async fn local_disconnect_wakes_an_idle_socket() {
        use tokio::io::AsyncWriteExt;
        let (tx, mut clients) = tokio::sync::mpsc::channel(1);
        let handler: EventHandler = Arc::new(move |ctx, _| {
            tx.try_send(ctx).unwrap();
            Box::pin(async { Ok(()) })
        });
        let mut f = Fixture::new(HashMap::from([("local".into(), handler)])).await;
        let (stop, rx) = watch::channel(false);
        let task = f.start(rx);
        let mut peer = f.connect().await;
        peer.write_all(b"{\"id\":1,\"method\":\"local\",\"params\":[]}\n").await.unwrap();
        let ctx = timeout(Duration::from_secs(2), clients.recv()).await.unwrap().unwrap();
        assert!(ctx.get_read_half().is_none());
        ctx.disconnect();
        Fixture::wait_count(&f.cleaned, 1).await;
        stop.send(true).unwrap();
        timeout(Duration::from_secs(2), task).await.unwrap().unwrap();
        assert_eq!(f.cleaned.load(Ordering::SeqCst), 1);
    }
}
