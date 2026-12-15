use kaspa_gateway_api::transactions::TransactionFetchConfig;
use kaspa_gateway_db::TransactionsRepository;
use kaspa_gateway_runtime::transaction_sync::{
    TransactionSyncRequest, set_transaction_sync_progress_callback,
    sync_transactions_with_test_config,
};
use serde_json::Value;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

fn op163_single_sync_guard() -> MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

const TEST_ADDRESS: &str = "kaspa:qz0yqq8z3twwgg7lq2mjzg6w4edqys45w2wslz7tym2tc6s84580vvx9zr44g";

fn fixture(label: &str) -> (std::path::PathBuf, TransactionsRepository) {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "kgw-op103-parallel-{label}-{}-{nonce}",
        std::process::id()
    ));
    let paths = kaspa_gateway_db::DatabasePaths::new(&root).expect("db paths");
    let manager = kaspa_gateway_db::DatabaseManager::new(paths);
    (
        root,
        manager.transactions_repository().expect("db repository"),
    )
}

fn request(start: i64, end: i64, id: &str) -> TransactionSyncRequest {
    TransactionSyncRequest {
        address: TEST_ADDRESS.to_owned(),
        start_ts: Some(start),
        end_ts: Some(end),
        force: false,
        page_limit: Some(500),
        max_pages: Some(100),
        request_id: Some(id.to_owned()),
        tx_type: None,
        direction: None,
        search_query: None,
    }
}

fn raw_coinbase(id: &str, timestamp: i64) -> Value {
    serde_json::json!({
        "is_accepted": true, "transaction_id": id,
        "inputs": [], "outputs": [
            {"script_public_key_address": TEST_ADDRESS, "amount": 123456789}
        ], "block_time": timestamp
    })
}

fn response(status: u16, body: &str) -> String {
    let message = if status == 200 {
        "OK"
    } else {
        "Service Unavailable"
    };
    format!(
        "HTTP/1.1 {status} {message}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn server(start: i64, end: i64, fail_lower: bool) -> (String, thread::JoinHandle<()>) {
    let split = end - 180 * 86_400;
    let upper_before = end * 1000 + 1000;
    let lower_before = split * 1000 + 1000;
    let listener = TcpListener::bind("127.0.0.1:0").expect("local-only test bind");
    listener.set_nonblocking(true).expect("nonblocking");
    let addr = listener.local_addr().expect("local port");
    let handle = thread::spawn(move || {
        let begin = Instant::now();
        let mut seen = std::collections::HashSet::new();
        while seen.len() < 2 && begin.elapsed() < Duration::from_secs(8) {
            match listener.accept() {
                Ok((mut conn, _)) => {
                    conn.set_nonblocking(false)
                        .expect("accepted socket must be blocking on Windows");
                    conn.set_read_timeout(Some(Duration::from_secs(3)))
                        .expect("read timeout");
                    let mut bytes = [0_u8; 8192];
                    let count = conn.read(&mut bytes).expect("request bytes");
                    let req = String::from_utf8_lossy(&bytes[..count]);
                    let path = req.lines().next().unwrap_or("");
                    let before_text = path
                        .split("before=")
                        .nth(1)
                        .and_then(|value| value.split('&').next())
                        .expect("before query");
                    let cursor: i64 = before_text.parse().expect("ms cursor");
                    let upper = if cursor == upper_before {
                        true
                    } else if cursor == lower_before {
                        false
                    } else {
                        panic!("unexpected cursor {cursor}");
                    };
                    assert!(seen.insert(cursor), "duplicate lane cursor request");
                    let payload = if upper {
                        response(
                            200,
                            &serde_json::to_string(&vec![raw_coinbase(
                                &"a".repeat(64),
                                split + 10,
                            )])
                            .expect("upper JSON"),
                        )
                    } else if fail_lower {
                        response(503, r#"{"error":"test fault"}"#)
                    } else {
                        response(
                            200,
                            &serde_json::to_string(&vec![raw_coinbase(
                                &"b".repeat(64),
                                start + 10,
                            )])
                            .expect("lower JSON"),
                        )
                    };
                    conn.write_all(payload.as_bytes()).expect("reply");
                    conn.flush().expect("flush");
                }
                Err(ref err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(err) => panic!("accept error: {err}"),
            }
        }
        assert_eq!(seen.len(), 2, "exactly two independent cursor requests");
    });
    (format!("http://{addr}"), handle)
}

fn config(url: String) -> TransactionFetchConfig {
    TransactionFetchConfig {
        base_url: url,
        max_retries: 0,
        retry_base_delay_ms: 1,
        retry_max_delay_ms: 5,
        ..TransactionFetchConfig::default()
    }
}

#[tokio::test(flavor = "current_thread")]
async fn two_independent_cursors_commit_atomically_and_no_duplicate_txids() {
    let _single_sync = op163_single_sync_guard();
    let (root, repo) = fixture("success");
    let start = 1_650_000_000_i64;
    let end = start + 540 * 86_400;
    let (url, worker) = server(start, end, false);
    let result = sync_transactions_with_test_config(
        &repo,
        request(start, end, "op103-success"),
        config(url),
    )
    .await
    .expect("both windows complete");
    worker.join().expect("HTTP test worker");
    assert_eq!(result.pages, 2);
    assert_eq!(result.stored, 2);
    assert_eq!(repo.count_for_address(TEST_ADDRESS).expect("count"), 2);
    assert_eq!(
        result.stop_reason,
        "parallel_two_time_windows_complete_verified"
    );
    assert_eq!(
        repo.force_refresh_staged_count(TEST_ADDRESS)
            .expect("stage empty"),
        0
    );
    drop(repo);
    std::fs::remove_dir_all(root).expect("cleanup");
}

#[tokio::test(flavor = "current_thread")]
async fn error_in_one_lane_never_promotes_other_lane_history() {
    let _single_sync = op163_single_sync_guard();
    let (root, repo) = fixture("error");
    let start = 1_650_000_000_i64;
    let end = start + 540 * 86_400;
    let (url, worker) = server(start, end, true);
    let error =
        sync_transactions_with_test_config(&repo, request(start, end, "op103-fault"), config(url))
            .await
            .expect_err("one lane HTTP 503 must fail entire history");
    worker.join().expect("HTTP test worker");
    assert!(error.contains("parallel lane failed closed"), "{error}");
    assert_eq!(
        repo.count_for_address(TEST_ADDRESS)
            .expect("zero persisted"),
        0
    );
    assert_eq!(
        repo.force_refresh_staged_count(TEST_ADDRESS)
            .expect("stage rollback"),
        0
    );
    drop(repo);
    std::fs::remove_dir_all(root).expect("cleanup");
}

// OP162: local-only fault recovery, single writer, and atomic two-lane completion.
async fn op162_transient_recovery(status: u16) {
    let _single_sync = op163_single_sync_guard();
    let label = format!("op162-retry-{status}");
    let (root, repo) = fixture(&label);
    let start = 1_650_000_000_i64;
    let end = start + 540 * 86_400;
    let split = end - 180 * 86_400;
    let upper_before = end * 1000 + 1000;
    let lower_before = split * 1000 + 1000;
    let listener = TcpListener::bind("127.0.0.1:0").expect("loopback-only");
    listener.set_nonblocking(true).expect("nonblocking");
    let addr = listener.local_addr().expect("local address");
    let worker = thread::spawn(move || {
        let begin = Instant::now();
        let mut upper_ok = false;
        let mut lower_ok = false;
        let mut requests = 0;
        let mut lower_attempts = 0;
        while !(upper_ok && lower_ok) && begin.elapsed() < Duration::from_secs(8) {
            match listener.accept() {
                Ok((mut conn, _)) => {
                    conn.set_nonblocking(false)
                        .expect("accepted socket must be blocking on Windows");
                    conn.set_read_timeout(Some(Duration::from_secs(3)))
                        .expect("read");
                    let mut bytes = [0_u8; 8192];
                    let count = conn.read(&mut bytes).expect("request");
                    let req = String::from_utf8_lossy(&bytes[..count]);
                    let path = req.lines().next().unwrap_or("");
                    let before = path
                        .split("before=")
                        .nth(1)
                        .and_then(|x| x.split('&').next())
                        .expect("before")
                        .parse::<i64>()
                        .expect("cursor");
                    requests += 1;
                    let body = if before == upper_before {
                        assert!(!upper_ok, "unexpected upper retry");
                        upper_ok = true;
                        response(
                            200,
                            &serde_json::to_string(&vec![raw_coinbase(
                                &"c".repeat(64),
                                split + 10,
                            )])
                            .expect("json"),
                        )
                    } else if before == lower_before {
                        lower_attempts += 1;
                        if lower_attempts == 1 {
                            response(status, "temporary upstream failure")
                        } else {
                            assert_eq!(lower_attempts, 2, "unexpected retry count");
                            lower_ok = true;
                            response(
                                200,
                                &serde_json::to_string(&vec![raw_coinbase(
                                    &"d".repeat(64),
                                    start + 10,
                                )])
                                .expect("json"),
                            )
                        }
                    } else {
                        panic!("unexpected historical cursor {before}");
                    };
                    conn.write_all(body.as_bytes()).expect("respond");
                    conn.flush().expect("flush");
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10))
                }
                Err(e) => panic!("loopback accept: {e}"),
            }
        }
        assert!(upper_ok && lower_ok, "both lanes must succeed after retry");
        assert_eq!(requests, 3, "2 successful requests + 1 transient retry");
    });
    let mut options = config(format!("http://{addr}"));
    options.max_retries = 1;
    let result = sync_transactions_with_test_config(&repo, request(start, end, &label), options)
        .await
        .expect("a temporary upstream error must recover");
    worker.join().expect("loopback server");
    assert_eq!(result.stored, 2, "exact accepted tx set");
    assert_eq!(
        repo.count_for_address(TEST_ADDRESS).expect("stored rows"),
        2
    );
    assert_eq!(
        repo.force_refresh_staged_count(TEST_ADDRESS)
            .expect("stage empty"),
        0
    );
    assert_eq!(
        result.stop_reason,
        "parallel_two_time_windows_complete_verified"
    );
    drop(repo);
    std::fs::remove_dir_all(root).expect("test scratch cleanup");
}
#[tokio::test(flavor = "current_thread")]
async fn op162_temporary_503_recovers_and_promotes_only_complete_history() {
    op162_transient_recovery(503).await;
}
#[tokio::test(flavor = "current_thread")]
async fn op162_temporary_429_recovers_and_promotes_only_complete_history() {
    op162_transient_recovery(429).await;
}

#[test]
fn op251_force_predelete_is_actual_scoped_sqlite_delete_and_rollback() {
    let _single_sync = op163_single_sync_guard();
    let (root, repo) = fixture("op251-sqlite-delete-first");
    let start = 1_650_000_000_i64;
    let end = start + 540 * 86_400;
    // Ensure this test never reaches the network; preload isolated records
    // through the same repository writer used by ordinary Fetch.
    let dummy = kaspa_gateway_db::TransactionRecord {
        txid: "op251-tx-a".to_string(),
        address: TEST_ADDRESS.to_string(),
        tx_type: "coinbase".to_string(),
        direction: "incoming".to_string(),
        amount_sompi: 200_000_000,
        from_address: None,
        to_address: Some(TEST_ADDRESS.to_string()),
        counterparty: None,
        block_height: Some(123),
        timestamp_ms: start * 1000 + 100_000,
        raw_json: Some("{}".to_string()),
        created_at_ms: start * 1000 + 100_000,
        updated_at_ms: start * 1000 + 100_000,
    };
    repo.upsert(&dummy).expect("seed in-range");
    let mut out = dummy.clone();
    out.txid = "op251-tx-out".to_string();
    out.timestamp_ms = (start - 1_000) * 1_000;
    repo.upsert(&out).expect("seed out-of-range");
    let mut other = dummy.clone();
    other.txid = "op251-other".to_string();
    other.address = "kaspa:qother-address-op251".to_string();
    repo.upsert(&other).expect("seed unrelated wallet");
    assert_eq!(repo.count_for_address(TEST_ADDRESS).expect("before"), 2);
    let deleted = repo
        .begin_force_rebuild_scope(TEST_ADDRESS, start * 1000, end * 1000)
        .expect("transactional pre-delete");
    assert_eq!(
        deleted, 1,
        "in-range row physically deleted inside savepoint"
    );
    assert_eq!(
        repo.count_for_address(TEST_ADDRESS).expect("in savepoint"),
        1
    );
    assert_eq!(
        repo.count_for_address(&other.address).expect("other stays"),
        1
    );
    // Simulate a partial successful API page. Upsert inside the outer
    // savepoint must work without nested BEGIN and still roll back on abort.
    let mut downloaded = dummy.clone();
    downloaded.amount_sompi = 400_000_000;
    repo.upsert_many(&[downloaded]).expect("page-like upsert");
    assert_eq!(
        repo.count_for_address(TEST_ADDRESS).expect("page visible"),
        2
    );
    repo.rollback_force_rebuild_scope().expect("rollback");
    assert_eq!(repo.count_for_address(TEST_ADDRESS).expect("restored"), 2);
    let actual = repo
        .list_for_address(TEST_ADDRESS, 10)
        .expect("verified rows");
    assert!(
        actual
            .iter()
            .any(|r| r.txid == "op251-tx-a" && r.amount_sompi == 200_000_000)
    );
    assert!(actual.iter().any(|r| r.txid == "op251-tx-out"));
    assert_eq!(
        repo.count_for_address(&other.address)
            .expect("other preserved"),
        1
    );
    drop(repo);
    std::fs::remove_dir_all(root).expect("clean scratch DB");
}

// OP233: Force Fetch revalidates existing production-like history in two bounded
// independent lanes; replacement only happens after both complete successfully.
#[tokio::test(flavor = "current_thread")]
async fn op233_force_healthy_local_history_uses_two_lanes_and_promotes_once() {
    let _single_sync = op163_single_sync_guard();
    let (root, repo) = fixture("op233-existing-force-ok");
    let start = 1_650_000_000_i64;
    let end = start + 540 * 86_400;
    let (url, baseline_server) = server(start, end, false);
    let baseline = sync_transactions_with_test_config(
        &repo,
        request(start, end, "op233-baseline-ok"),
        config(url),
    )
    .await
    .expect("baseline history");
    baseline_server.join().expect("baseline local HTTP server");
    assert_eq!(baseline.stored, 2);
    assert_eq!(
        repo.count_for_address(TEST_ADDRESS)
            .expect("existing history"),
        2
    );

    let local_median = repo
        .median_timestamp_for_address_range(TEST_ADDRESS, start * 1_000, end * 1_000, 1)
        .expect("median query");
    assert_eq!(local_median, Some((end - 180 * 86_400 + 10) * 1_000));
    let (force_url, force_server) = server(start, end, false);
    let mut force_req = request(start, end, "op233-force-once");
    force_req.force = true;
    let replaced = sync_transactions_with_test_config(&repo, force_req, config(force_url))
        .await
        .expect("force must finish two lanes before single atomic replacement");
    force_server.join().expect("force local HTTP server");
    assert_eq!(replaced.pages, 2, "full range proven by both lanes");
    assert_eq!(
        replaced.stored, 2,
        "atomic exact replacement, no duplicates"
    );
    assert_eq!(
        replaced.stop_reason,
        "parallel_two_time_windows_complete_verified"
    );
    assert_eq!(
        repo.count_for_address(TEST_ADDRESS)
            .expect("rows after force"),
        2
    );
    assert_eq!(
        repo.force_refresh_staged_count(TEST_ADDRESS)
            .expect("empty staging"),
        0
    );
    drop(repo);
    std::fs::remove_dir_all(root).expect("clean scratch DB");
}

#[tokio::test(flavor = "current_thread")]
async fn op233_force_failure_in_second_lane_preserves_both_old_txids() {
    let _single_sync = op163_single_sync_guard();
    let (root, repo) = fixture("op233-existing-force-503");
    let start = 1_650_000_000_i64;
    let end = start + 540 * 86_400;
    let (url, baseline_server) = server(start, end, false);
    sync_transactions_with_test_config(
        &repo,
        request(start, end, "op233-baseline-503"),
        config(url),
    )
    .await
    .expect("baseline history");
    baseline_server.join().expect("baseline server");
    assert_eq!(
        repo.count_for_address(TEST_ADDRESS).expect("original rows"),
        2
    );
    let (force_url, fail_server) = server(start, end, true);
    let mut force_req = request(start, end, "op233-force-503");
    force_req.force = true;
    let err = sync_transactions_with_test_config(&repo, force_req, config(force_url))
        .await
        .expect_err("HTTP 503 in one lane must abort full force without partial DB change");
    fail_server.join().expect("fault server");
    assert!(err.contains("parallel lane failed closed"), "{err}");
    assert_eq!(
        repo.count_for_address(TEST_ADDRESS).expect("old rows kept"),
        2
    );
    assert_eq!(
        repo.force_refresh_staged_count(TEST_ADDRESS)
            .expect("stage discarded"),
        0
    );
    drop(repo);
    std::fs::remove_dir_all(root).expect("cleanup scratch DB");
}

// V281/OP299: Force revalidates with the SAME Fetch page event, then removes
// stale records only after all pages prove completeness. No extra fetch engine.
#[tokio::test(flavor = "current_thread")]
async fn op281_force_uses_normal_fetch_page_event_and_real_accepted_rows() {
    let _single_sync = op163_single_sync_guard();
    let (root, repo) = fixture("op281-force-shared-event");
    let start = 1_650_000_000_i64;
    let end = start + 540 * 86_400;
    let (seed_url, seed_server) = server(start, end, false);
    sync_transactions_with_test_config(&repo, request(start, end, "op281-seed"), config(seed_url))
        .await
        .expect("seed existing rows with normal Fetch");
    seed_server.join().expect("seed HTTP worker");
    assert_eq!(repo.count_for_address(TEST_ADDRESS).expect("seeded"), 2);

    let observations = std::sync::Arc::new(Mutex::new(
        Vec::<(String, String, usize, usize, usize)>::new(),
    ));
    let shared = std::sync::Arc::clone(&observations);
    set_transaction_sync_progress_callback(Some(std::sync::Arc::new(move |progress| {
        shared.lock().expect("event mutex").push((
            progress.mode,
            progress.phase,
            progress.page,
            progress.records.len(),
            progress.stored_total,
        ));
    })));

    let (force_url, force_server) = server(start, end, false);
    let mut request = request(start, end, "op281-force-reuse-fetch");
    request.force = true;
    let result = sync_transactions_with_test_config(&repo, request, config(force_url)).await;
    set_transaction_sync_progress_callback(None);
    let summary = result.expect("force reuses normal accepted pages");
    force_server.join().expect("force server");
    let events = observations.lock().expect("events mutex");
    let pages = events
        .iter()
        .filter(|(_, phase, _, _, _)| phase == "page_stored")
        .collect::<Vec<_>>();
    assert_eq!(
        pages.len(),
        2,
        "both existing Fetch page events must be emitted"
    );
    assert!(
        pages
            .iter()
            .all(|(mode, _, _, records, _)| mode == "force" && *records == 1),
        "native Explorer receives accepted rows for expandable days: {pages:?}"
    );
    assert!(
        events
            .iter()
            .all(|(_, phase, _, _, _)| phase != "page_staged"),
        "Force must no longer need a separate staged browser renderer: {events:?}"
    );
    assert_eq!(
        summary.deleted_before_fetch, 0,
        "trusted prior rows remain safe until API scan is complete"
    );
    assert_eq!(summary.stored, 2);
    assert_eq!(repo.count_for_address(TEST_ADDRESS).expect("reloaded"), 2);
    drop(events);
    drop(repo);
    std::fs::remove_dir_all(root).expect("cleanup local scratch");
}

// OP301: the new Force path must not mass-delete before HTTP, and may only
// remove old rows that are truly absent after the complete verified scan.
#[test]
fn op301_no_predelete_and_only_stale_scoped_rows_removed() {
    let _sync = op163_single_sync_guard();
    let (root, repo) = fixture("op301-scoped-stale-cleanup");
    let start = 1_650_000_000_i64;
    let end = start + 540 * 86_400;
    let old = kaspa_gateway_db::TransactionRecord {
        txid: "op301-retained-old".to_owned(),
        address: TEST_ADDRESS.to_owned(),
        tx_type: "coinbase".to_owned(),
        direction: "incoming".to_owned(),
        amount_sompi: 200_000_000,
        from_address: None,
        to_address: Some(TEST_ADDRESS.to_owned()),
        counterparty: None,
        block_height: Some(100),
        timestamp_ms: start * 1000 + 50_000,
        raw_json: Some("{}".to_owned()),
        created_at_ms: start * 1000 + 50_000,
        updated_at_ms: start * 1000 + 50_000,
    };
    let mut stale = old.clone();
    stale.txid = "op301-old-stale".to_owned();
    let mut untouched = old.clone();
    untouched.txid = "op301-outside-window".to_owned();
    untouched.timestamp_ms = (start - 1000) * 1000;
    let mut another = old.clone();
    another.txid = "op301-unrelated-address".to_owned();
    another.address = "kaspa:qother-address-op301".to_owned();
    for tx in [&old, &stale, &untouched, &another] {
        repo.upsert(tx).expect("seed verified local row");
    }
    let known = repo
        .begin_force_revalidate_scope(TEST_ADDRESS, start * 1000, end * 1000)
        .expect("begin safe refresh without pre-delete");
    assert_eq!(known, 2, "two selected old rows");
    assert_eq!(
        repo.count_for_address(TEST_ADDRESS).expect("old retained"),
        3,
        "old rows must remain during the external Fetch"
    );
    let mut replacement = old.clone();
    replacement.amount_sompi = 400_000_000;
    let mut newcomer = old.clone();
    newcomer.txid = "op301-new-api-record".to_owned();
    newcomer.amount_sompi = 900_000_000;
    repo.upsert_many(&[replacement.clone(), newcomer.clone()])
        .expect("same Fetch upsert writer");
    repo.mark_force_revalidate_seen_many(TEST_ADDRESS, &[replacement, newcomer])
        .expect("mark accepted ids");
    assert_eq!(
        repo.force_revalidate_seen_count(TEST_ADDRESS)
            .expect("seen"),
        2
    );
    assert!(
        repo.list_for_address(TEST_ADDRESS, 20)
            .expect("inflight")
            .iter()
            .any(|row| row.txid == stale.txid),
        "stale old row stays until final proof"
    );
    let removed = repo
        .complete_force_revalidate_scope(TEST_ADDRESS, start * 1000, end * 1000)
        .expect("atomically finish verified refresh");
    assert_eq!(removed, 1, "only one actually stale record is removed");
    let final_rows = repo.list_for_address(TEST_ADDRESS, 20).expect("final list");
    assert_eq!(final_rows.len(), 3);
    assert!(!final_rows.iter().any(|row| row.txid == stale.txid));
    assert!(
        final_rows
            .iter()
            .any(|row| row.txid == "op301-new-api-record")
    );
    assert!(
        final_rows
            .iter()
            .any(|row| row.txid == "op301-retained-old" && row.amount_sompi == 400_000_000)
    );
    assert!(
        final_rows
            .iter()
            .any(|row| row.txid == "op301-outside-window")
    );
    assert_eq!(
        repo.count_for_address(&another.address)
            .expect("other wallet"),
        1
    );
    drop(repo);
    std::fs::remove_dir_all(root).expect("cleanup local test DB");
}

// OP301: a mid-Fetch error/cancel rolls back changed amounts and new txids.
// No row and no other address may be lost even if one page was already written.
#[test]
fn op301_force_mid_page_rollback_restores_exact_original_records() {
    let _sync = op163_single_sync_guard();
    let (root, repo) = fixture("op301-midpage-rollback");
    let start = 1_650_000_000_i64;
    let end = start + 540 * 86_400;
    let old = kaspa_gateway_db::TransactionRecord {
        txid: "op301-original".to_owned(),
        address: TEST_ADDRESS.to_owned(),
        tx_type: "coinbase".to_owned(),
        direction: "incoming".to_owned(),
        amount_sompi: 200_000_000,
        from_address: None,
        to_address: Some(TEST_ADDRESS.to_owned()),
        counterparty: None,
        block_height: Some(55),
        timestamp_ms: start * 1000 + 1000,
        raw_json: Some("original".to_owned()),
        created_at_ms: start * 1000 + 1000,
        updated_at_ms: start * 1000 + 1000,
    };
    repo.upsert(&old).expect("seed");
    let mut changed = old.clone();
    changed.amount_sompi = 700_000_000;
    changed.raw_json = Some("not-committed".to_owned());
    let mut extra = old.clone();
    extra.txid = "op301-uncommitted".to_owned();
    repo.begin_force_revalidate_scope(TEST_ADDRESS, start * 1000, end * 1000)
        .expect("safe begin");
    repo.upsert_many(&[changed.clone(), extra.clone()])
        .expect("upsert partial page");
    repo.mark_force_revalidate_seen_many(TEST_ADDRESS, &[changed, extra])
        .expect("mark partial page");
    assert_eq!(repo.count_for_address(TEST_ADDRESS).expect("in flight"), 2);
    repo.rollback_force_rebuild_scope()
        .expect("simulate fail-closed API error");
    let rows = repo.list_for_address(TEST_ADDRESS, 10).expect("restored");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].txid, "op301-original");
    assert_eq!(rows[0].amount_sompi, 200_000_000);
    assert_eq!(rows[0].raw_json.as_deref(), Some("original"));
    drop(repo);
    std::fs::remove_dir_all(root).expect("cleanup local test DB");
}

async fn tied_page_round_trip(parallel: bool, duplicate: bool) {
    let _guard = op163_single_sync_guard();
    let (root, repo) = fixture("tie");
    let start = 1_700_000_000_i64;
    let end = start + (if parallel { 400 } else { 1 }) * 86_400;
    let oldest = end * 1000 - 2000;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let worker = thread::spawn(move || {
        let mut seen = std::collections::HashSet::new();
        let begin = Instant::now();
        let expected = 1 + usize::from(parallel) + usize::from(!duplicate);
        while seen.len() < expected && begin.elapsed() < Duration::from_secs(10) {
            let (mut stream, _) = match listener.accept() {
                Ok(s) => s,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                    continue;
                }
                Err(e) => panic!("{e}"),
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut head = String::new();
            std::io::BufRead::read_line(&mut std::io::BufReader::new(&stream), &mut head).unwrap();
            let before = head
                .split("before=")
                .nth(1)
                .unwrap()
                .split(['&', ' '])
                .next()
                .unwrap()
                .parse::<i64>()
                .unwrap();
            assert!(seen.insert(before));
            let (rows, more) = if before == (end + 1) * 1000 {
                let mut rows: Vec<_> = (0_i64..503)
                    .map(|i| raw_coinbase(&format!("{i:064x}"), oldest + (499 - i).max(0)))
                    .collect();
                if duplicate {
                    rows[502] = rows[501].clone();
                }
                (rows, format!("X-Next-Page-Before: {oldest}\r\n"))
            } else if before == oldest {
                (
                    vec![raw_coinbase(&format!("{:064x}", 9999), oldest - 10)],
                    String::new(),
                )
            } else {
                assert!(parallel);
                assert_eq!(before, (end - 180 * 86400 + 1) * 1000);
                (vec![], String::new())
            };
            let body = serde_json::to_string(&rows).unwrap();
            let reply = response(200, &body).replacen(
                "Content-Length:",
                &format!("X-Page-Count: {}\r\n{more}Content-Length:", rows.len()),
                1,
            );
            stream.write_all(reply.as_bytes()).unwrap();
        }
        assert_eq!(seen.len(), expected);
    });
    let result = sync_transactions_with_test_config(
        &repo,
        request(start, end, "tie-expansion"),
        config(url),
    )
    .await;
    worker.join().unwrap();
    if duplicate {
        assert!(result.is_err());
    } else {
        assert_eq!(result.unwrap().stored, 504);
    }
    assert_eq!(
        repo.count_for_address(TEST_ADDRESS).unwrap(),
        if duplicate { 0 } else { 504 }
    );
    assert_eq!(repo.force_refresh_staged_count(TEST_ADDRESS).unwrap(), 0);
    drop(repo);
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn serial_keeps_503_tied_rows_and_follows_exact_cursor() {
    tied_page_round_trip(false, false).await;
}
#[tokio::test(flavor = "current_thread")]
async fn parallel_keeps_503_tied_rows_and_follows_exact_cursor() {
    tied_page_round_trip(true, false).await;
}
#[tokio::test(flavor = "current_thread")]
async fn expanded_page_duplicate_is_never_promoted() {
    tied_page_round_trip(false, true).await;
}
