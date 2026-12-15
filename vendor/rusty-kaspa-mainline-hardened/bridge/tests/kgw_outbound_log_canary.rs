//! OP612R175: real Tokio TCP + actual Rust tracing-subscriber test.
//! Synthetic tokens only. Source staged OUTSIDE repo until R172 terminates.
//! No external network, no production controls, no RPC or ASIC interaction.
use kaspa_stratum_bridge::{JsonRpcEvent, JsonRpcResponse, MiningState, StratumContext};
use serde_json::{Value, json};
use std::{
    io::{self, Write},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    net::{TcpListener, TcpStream},
    sync::mpsc,
    time::timeout,
};
use tracing_subscriber::fmt;

const MARKER: &str = "KGW_OP612R175_SYNTHETIC_CANARY_LOOPBACK_ONLY";
const WALLET: &str = "KGW_SYNTHETIC_WALLET_R175_8c4d9fb7";
const WORKER: &str = "KGW_SYNTHETIC_WORKER_R175_13c8ee50";
const MINER: &str = "KGW_SYNTHETIC_APP_R175_a11fae3d";
const RPC_ID: &str = "KGW_SYNTHETIC_RPC_ID_R175_669e3f8a";
const RPC_BODY: &str = "KGW_SYNTHETIC_RPC_PAYLOAD_R175_36c8a82e";

#[derive(Clone)]
struct LogBuffer(Arc<Mutex<Vec<u8>>>);
impl Write for LogBuffer {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[tokio::test(flavor = "current_thread")]
async fn wire_bytes_unchanged_and_debug_logs_have_no_synthetic_secrets() {
    assert_eq!(std::env::var("KGW_R175_NATIVE_SECRET_CANARY_TEST_ONLY").as_deref(), Ok(MARKER));
    let capture = Arc::new(Mutex::new(Vec::new()));
    let buf = capture.clone();
    let sub = fmt()
        .with_writer(move || LogBuffer(buf.clone()))
        .without_time()
        .with_ansi(false)
        .with_max_level(tracing::Level::DEBUG)
        .finish();
    let _guard = tracing::subscriber::set_default(sub);

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("ephemeral loopback");
    let address = listener.local_addr().unwrap();
    assert!(address.ip().is_loopback());
    let tcp_client = TcpStream::connect(address).await.expect("local client connect");
    let (tcp_server, addr) = listener.accept().await.expect("local server accept");
    assert!(addr.ip().is_loopback());
    let (tx, _rx) = mpsc::unbounded_channel();
    let ctx = StratumContext::new("127.0.0.1".into(), addr.port(), tcp_server, Arc::new(MiningState::new()), tx);
    *ctx.wallet_addr.lock() = WALLET.into();
    *ctx.worker_name.lock() = WORKER.into();
    *ctx.remote_app.lock() = MINER.into();

    let mut wire = BufReader::new(tcp_client);
    ctx.reply(JsonRpcResponse::success(Some(json!(RPC_ID)), json!(RPC_BODY))).await.expect("native reply successful");
    let mut response = String::new();
    timeout(Duration::from_secs(3), wire.read_line(&mut response)).await.expect("reply timeout").expect("read reply");
    let msg: Value = serde_json::from_str(&response).expect("response JSON");
    assert_eq!(msg["id"], RPC_ID);
    assert_eq!(msg["result"], RPC_BODY);

    ctx.send(JsonRpcEvent::new(Some(RPC_ID.into()), "mining.notify", vec![json!(RPC_BODY)])).await.expect("native event successful");
    let mut event = String::new();
    timeout(Duration::from_secs(3), wire.read_line(&mut event)).await.expect("event timeout").expect("read event");
    let msg: Value = serde_json::from_str(&event).expect("event JSON");
    assert_eq!(msg["params"][0], RPC_BODY);
    assert_eq!(msg["id"], RPC_ID);

    ctx.send_notification("mining.notify", vec![json!(RPC_BODY)]).await.expect("native notification successful");
    let mut notification = String::new();
    timeout(Duration::from_secs(3), wire.read_line(&mut notification))
        .await
        .expect("notification timeout")
        .expect("read notification");
    let msg: Value = serde_json::from_str(&notification).expect("notification JSON");
    assert_eq!(msg["params"][0], RPC_BODY);
    assert!(msg.get("id").is_none(), "minimal notification unexpectedly gained JSON-RPC id");

    let logged = String::from_utf8(capture.lock().unwrap().clone()).expect("UTF-8 log");
    assert!(
        logged.matches("[STRATUM_OUTBOUND]").count() >= 3,
        "test logger was not active: must prove actual runtime instrumentation"
    );
    for token in [WALLET, WORKER, MINER, RPC_ID, RPC_BODY] {
        assert!(!logged.contains(token), "native tracing leaked a synthetic outbound secret; FAIL CLOSED");
    }
    assert!(logged.len() < 8192, "one session emitted unbounded DEBUG log data");
}
