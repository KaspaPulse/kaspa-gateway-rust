//! R300 cancel contract. Loopback HTTP + disposable SQLite only.
#![cfg(feature = "atomic-history-test-harness")]

use kaspa_gateway_api::transactions::TransactionFetchConfig;
use kaspa_gateway_db::{DatabaseManager, DatabasePaths, TransactionRecord};
use kaspa_gateway_runtime::transaction_sync::{
    TransactionSyncRequest, request_transaction_sync_cancel, sync_transactions_with_test_config,
};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const ADDRESS: &str =
    "kaspa:qz0yqq8z3twwgg7lq2mjzg6w4edqys45w2wslz7tym2tc6s84580vvx9zr44g";
const REQUEST_ID: &str = "r300-cancel-isolated-fixture";

#[tokio::test(flavor = "current_thread")]
async fn r300_force_cancel_keeps_exact_known_good_db_and_releases_request_id() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("valid timestamp")
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "kgw-r300-cancel-only-{}-{nonce}",
        std::process::id()
    ));
    assert!(!root.exists(), "never overwrite prior fixture");
    let db = DatabaseManager::new(DatabasePaths::new(&root).expect("test paths"));
    let repo = db.transactions_repository().expect("isolated SQLite");
    let start = 1_700_000_000_i64;
    let end = start + 7 * 86_400;
    let mut old = TransactionRecord::new(
        "r300-known-good-old",
        ADDRESS,
        "transfer",
        "incoming",
        999_999,
    )
    .expect("old record");
    old.timestamp_ms = (start + 100) * 1000;
    old.raw_json = Some("{}".to_owned());
    repo.upsert(&old).expect("fixture initial write");
    assert_eq!(repo.count_for_address(ADDRESS).expect("count"), 1);

    // The only HTTP endpoint is a listener on localhost; never contact mainnet.
    // Wait to cancel until the HTTP request really reached this server.
    let listener = TcpListener::bind("127.0.0.1:0").expect("local-only listener");
    listener.set_nonblocking(true).expect("nonblocking");
    let url = format!("http://{}", listener.local_addr().expect("local port"));
    let received = Arc::new(AtomicBool::new(false));
    let thread_received = received.clone();
    let server = thread::spawn(move || {
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(5) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream.set_read_timeout(Some(Duration::from_secs(2))).ok();
                    let mut buffer = [0_u8; 4096];
                    let n = stream.read(&mut buffer).unwrap_or(0);
                    assert!(n > 0, "real local HTTP GET reached fixture");
                    assert!(
                        String::from_utf8_lossy(&buffer[..n]).starts_with("GET "),
                        "test must receive an HTTP GET"
                    );
                    thread_received.store(true, Ordering::SeqCst);
                    thread::sleep(Duration::from_millis(650));
                    // The client may have cancelled the socket. A broken pipe
                    // is expected and must never trigger a new sync.
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n[]",
                    );
                    return;
                }
                Err(ref error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("local listener failed: {error}"),
            }
        }
        panic!("fetch never reached local-only test endpoint");
    });

    let request = TransactionSyncRequest {
        address: ADDRESS.to_owned(),
        start_ts: Some(start),
        end_ts: Some(end),
        force: true,
        page_limit: Some(500),
        max_pages: Some(5),
        request_id: Some(REQUEST_ID.to_owned()),
        tx_type: None,
        direction: None,
        search_query: None,
    };
    let config = TransactionFetchConfig {
        base_url: url,
        max_retries: 0,
        retry_base_delay_ms: 1,
        retry_max_delay_ms: 5,
        ..TransactionFetchConfig::default()
    };
    let cancellation = async {
        for _ in 0..800 {
            if received.load(Ordering::SeqCst) {
                return request_transaction_sync_cancel(REQUEST_ID);
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        false
    };
    let (result, accepted) = tokio::join!(
        sync_transactions_with_test_config(&repo, request, config),
        cancellation
    );
    assert!(accepted, "Cancel must be accepted by the actual sync owner");
    let error = result.expect_err("a cancelled Force Fetch must not promote");
    assert!(
        error.to_ascii_lowercase().contains("cancel"),
        "cancellation must not be mistaken for normal completion: {error}"
    );
    server.join().expect("local HTTP fixture thread");
    let kept = repo
        .filter_for_address(kaspa_gateway_db::TransactionFilter {
            address: ADDRESS,
            start_ms: None,
            end_ms: None,
            tx_type: None,
            direction: None,
            search: None,
            limit: Some(5),
            offset: None,
        })
        .expect("post-cancel read");
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].txid, "r300-known-good-old");
    assert_eq!(kept[0].amount_sompi, 999_999);
    assert_eq!(
        repo.force_refresh_staged_count(ADDRESS)
            .expect("no force residue"),
        0,
        "cancel must not leave uncommitted promoted rows"
    );
    assert!(
        !request_transaction_sync_cancel(REQUEST_ID),
        "the completed cancellation must release its request ID"
    );

    drop(repo);
    drop(db);
    std::fs::remove_dir_all(root).expect("cleanup only exact disposable fixture");
}
