use kaspa_gateway_db::{DatabaseManager, DatabasePaths, TransactionFilter, TransactionRecord};
use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

const ADDRESS: &str =
    "kaspa:qz0yqq8z3twwgg7lq2mjzg6w4edqys45w2wslz7tym2tc6s84580vvx9zr44g";

#[test]
fn r300_equal_timestamp_520_rows_have_stable_unique_pages_and_day_sums() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock")
        .as_nanos();
    let test_root = std::env::temp_dir().join(format!(
        "kgw-r300-exclusive-page-test-{}-{nonce}",
        std::process::id()
    ));
    assert!(!test_root.exists(), "never reuse a test DB");
    let paths = DatabasePaths::new(&test_root).expect("new isolated DB paths");
    let manager = DatabaseManager::new(paths);
    manager.initialize_all().expect("isolated DB schema");
    let repo = manager.transactions_repository().expect("isolated repository");

    // All 520 txs have the same timestamp, so without a deterministic
    // (timestamp DESC, txid DESC) contract page boundaries are ambiguous.
    let timestamp_ms = 1_700_000_000_000_i64;
    let incoming_sompi = 123_i64;
    let outgoing_sompi = 55_i64;
    let seed = (0..520)
        .map(|i| {
            let mut record = TransactionRecord::new(
                format!("r300-tied-{i:05}"),
                ADDRESS,
                "transfer",
                if i < 500 { "incoming" } else { "outgoing" },
                if i < 500 { incoming_sompi } else { outgoing_sompi },
            )
            .expect("fixture record");
            record.timestamp_ms = timestamp_ms;
            record.raw_json = Some("{}".to_owned());
            record
        })
        .collect::<Vec<_>>();
    assert_eq!(repo.upsert_many(&seed).expect("atomic seed fixture"), 520);

    let mut all_ids = Vec::new();
    for (index, expected_size) in [(0, 250), (1, 250), (2, 20)] {
        let filter = TransactionFilter {
            address: ADDRESS,
            start_ms: Some(timestamp_ms - 1000),
            end_ms: Some(timestamp_ms + 1000),
            tx_type: Some("ALL"),
            direction: Some("ALL"),
            search: Some(""),
            limit: Some(250),
            offset: Some(index * 250),
        };
        let page = repo.filter_for_address(filter).expect("read-only page");
        assert_eq!(page.len(), expected_size, "page {}", index);
        all_ids.extend(page.iter().map(|record| record.txid.clone()));
    }
    assert_eq!(all_ids.len(), 520);
    assert_eq!(all_ids.iter().collect::<HashSet<_>>().len(), 520);
    let expected = (0..520)
        .rev()
        .map(|index| format!("r300-tied-{index:05}"))
        .collect::<Vec<_>>();
    assert_eq!(all_ids, expected, "stable tie-break across 250-row pages");

    let summaries = repo
        .day_summaries_for_address(TransactionFilter {
            address: ADDRESS,
            start_ms: Some(timestamp_ms - 1000),
            end_ms: Some(timestamp_ms + 1000),
            tx_type: Some("ALL"),
            direction: Some("ALL"),
            search: Some(""),
            limit: None,
            offset: None,
        })
        .expect("source-consistent day summaries");
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].count, 520);
    assert_eq!(summaries[0].incoming_sompi, 500 * incoming_sompi);
    assert_eq!(summaries[0].outgoing_sompi, 20 * outgoing_sompi);

    drop(repo);
    drop(manager);
    // Cleanup only this exact newly-created test fixture, never owner data.
    std::fs::remove_dir_all(&test_root).expect("safe exclusive fixture cleanup");
}
