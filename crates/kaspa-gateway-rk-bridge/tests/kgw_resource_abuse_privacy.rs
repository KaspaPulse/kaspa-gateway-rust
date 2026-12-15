//! OP612R129 real patched StratumListener loopback-only TCP abuse tests.
//! This file is staged OUTSIDE the upstream vendor crate until R118 compile completes.
//! Run only with explicit isolated test marker, no production node or ASIC control.
use kaspa_stratum_bridge_mainline::{StratumListener, StratumListenerConfig};
use std::{
    collections::HashMap,
    net::TcpListener as StdTcpListener,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::watch,
    task::JoinHandle,
    time::{Instant, sleep, timeout},
};

const TEST_MARKER: &str = "KGW_OP612R129_LOOPBACK_ONLY_ISOLATED";

type ServerJoin = JoinHandle<Result<(), String>>;

fn allocate_loopback_port() -> u16 {
    let probe = StdTcpListener::bind("127.0.0.1:0").expect("loopback ephemeral port");
    let p = probe.local_addr().unwrap().port();
    drop(probe);
    p
}

async fn start_listener(port: u16) -> (watch::Sender<bool>, ServerJoin, Arc<AtomicUsize>) {
    assert_eq!(
        std::env::var("KGW_R129_NATIVE_TEST_ONLY").as_deref(),
        Ok(TEST_MARKER)
    );
    let accepted = Arc::new(AtomicUsize::new(0));
    let observed = accepted.clone();
    let config = StratumListenerConfig {
        handler_map: Arc::new(HashMap::new()),
        on_connect: Arc::new(move |_| {
            observed.fetch_add(1, Ordering::SeqCst);
        }),
        on_disconnect: Arc::new(|_| {}),
        port: format!("127.0.0.1:{port}"),
    };
    let server = StratumListener::new(config);
    let (tx, rx) = watch::channel(false);
    let join = tokio::spawn(async move {
        server
            .listen_with_shutdown(rx)
            .await
            .map_err(|error| error.to_string())
    });
    (tx, join, accepted)
}

async fn connect(port: u16) -> TcpStream {
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        if let Ok(sock) = TcpStream::connect(("127.0.0.1", port)).await {
            return sock;
        }
        assert!(
            Instant::now() < deadline,
            "Stratum listener refused local connections"
        );
        sleep(Duration::from_millis(35)).await;
    }
}

async fn stop(tx: watch::Sender<bool>, task: ServerJoin) {
    tx.send(true).expect("send stop");
    let ended = timeout(Duration::from_secs(4), task)
        .await
        .expect("server shutdown timeout");
    assert!(
        ended.expect("server task panicked").is_ok(),
        "server failed to stop"
    );
}

async fn is_disconnected(stream: &mut TcpStream, maximum: Duration) -> bool {
    let mut byte = [0u8; 16];
    matches!(
        timeout(maximum, stream.read(&mut byte)).await,
        Ok(Ok(0)) | Ok(Err(_))
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn malformed_json_causes_immediate_native_disconnect_without_hanging() {
    let port = allocate_loopback_port();
    let (tx, server, _) = start_listener(port).await;
    let mut sock = connect(port).await;
    sock.write_all(b"{INVALID_JSON:\xFF}\n")
        .await
        .expect("send malformed frame");
    assert!(
        is_disconnected(&mut sock, Duration::from_secs(4)).await,
        "R109 malformed input retained open TCP instead of disconnect"
    );
    drop(sock);
    stop(tx, server).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hard_limit_128_sockets_rejects_excess_without_spawning_more_contexts() {
    let port = allocate_loopback_port();
    let (tx, server, accepted) = start_listener(port).await;
    let mut holding = Vec::with_capacity(128);
    for _ in 0..128 {
        holding.push(connect(port).await);
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while accepted.load(Ordering::SeqCst) < 128 && Instant::now() < deadline {
        sleep(Duration::from_millis(40)).await;
    }
    assert_eq!(
        accepted.load(Ordering::SeqCst),
        128,
        "did not accept the 128 permitted clients"
    );
    for _ in 0..8 {
        let mut excess = connect(port).await;
        assert!(
            is_disconnected(&mut excess, Duration::from_secs(3)).await,
            "excess native socket was NOT refused by the 128-slot semaphore"
        );
    }
    assert_eq!(
        accepted.load(Ordering::SeqCst),
        128,
        "excess connection wrongly created an unbounded StratumContext"
    );
    drop(holding);
    stop(tx, server).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn preauthorization_idle_peer_is_eventually_disconnected() {
    let port = allocate_loopback_port();
    let (tx, server, _) = start_listener(port).await;
    let mut sock = connect(port).await;
    assert!(
        is_disconnected(&mut sock, Duration::from_secs(20)).await,
        "unverified unauthenticated socket stayed open past finite idle-read budget"
    );
    drop(sock);
    stop(tx, server).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn trickling_bytes_cannot_extend_preauth_lifetime_indefinitely() {
    let port = allocate_loopback_port();
    let (tx, server, _) = start_listener(port).await;
    let mut sock = connect(port).await;
    let deadline = Instant::now() + Duration::from_secs(37);
    // Drip-feeding valid-looking bytes does not complete a Stratum JSON frame.
    let mut ended = false;
    while Instant::now() < deadline {
        if sock.write_all(b"{").await.is_err() {
            ended = true;
            break;
        }
        if is_disconnected(&mut sock, Duration::from_millis(150)).await {
            ended = true;
            break;
        }
        sleep(Duration::from_secs(2)).await;
    }
    assert!(
        ended,
        "native Stratum preauth absolute timeout was bypassed with slow input"
    );
    drop(sock);
    stop(tx, server).await;
}
