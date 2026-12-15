//! QA6.1 manual-only historical backend E2E. Never targets live user data.
//! Invoke explicitly with --ignored and a path fenced to QA6_1_HISTORICAL_BACKEND_E2E.
use std::{env,fs,path::{Path,PathBuf},time::Instant};
use rusqlite::{Connection,OpenFlags};
use kaspa_gateway_db::backup_restore::{backup_databases,restore_latest};

fn read_count(root: &Path) -> i64 {
    let db = root.join("Transactions.sqlite");
    let con = Connection::open_with_flags(&db,OpenFlags::SQLITE_OPEN_READ_ONLY)
        .expect("read-only historical ledger");
    let count: i64 = con.query_row("SELECT COUNT(*) FROM transactions",[],|row|row.get(0)).expect("transactions count");
    let check: String = con.query_row("PRAGMA quick_check",[],|row|row.get(0)).expect("quick_check");
    assert_eq!(check,"ok","SQLite integrity must be good");
    count
}

#[test]
#[ignore = "manual QA6.1 only: operates on fully fenced third-clone of 1.7GB historical data"]
fn qa6_1_historical_backup_restore_on_third_clone() {
    let root = PathBuf::from(env::var_os("KGW_QA6_HISTORICAL_BACKEND_ROOT")
        .expect("explicit QA6 clone root required"));
    let canonical = root.canonicalize().expect("clone root must exist");
    let canonical_s = canonical.to_string_lossy().replace('\\',"/").to_ascii_lowercase();
    assert!(
        canonical_s.ends_with("/qa6_1_historical_backend_e2e/databases"),
        "FAIL_CLOSED: refusing unsafe root: {canonical_s}"
    );
    assert!(canonical.join(".qa6_third_clone_only_marker").is_file(),"must have verified clone ownership marker");
    assert!(!canonical.join("backups").exists(),"no previous backups allowed");
    for name in ["AppData.duckdb","Addresses.duckdb","Transactions.duckdb","Transactions.sqlite"] {
        assert!(canonical.join(name).is_file(),"missing {name}");
    }
    assert_eq!(fs::metadata(canonical.join("Transactions.sqlite")).unwrap().len(),1_767_165_952);
    let start = Instant::now();
    let count = read_count(&canonical);
    assert_eq!(count,114_707,"unexpected prior transaction count");
    println!("QA6_1_LARGE_SQLITE_PRECHECK_PASS count={count} elapsed={:?}",start.elapsed());
    let backup=backup_databases(&canonical,"kgw-db-backup").expect("native actual Rust backup must succeed");
    assert!(backup.starts_with(canonical.join("backups")));
    for name in ["AppData.duckdb","Addresses.duckdb","Transactions.duckdb","Transactions.sqlite"] {
        assert!(backup.join(name).is_file(),"backup missing {name}");
    }
    assert_eq!(read_count(&backup),count,"backup must preserve historical ledger");
    println!("QA6_1_LARGE_NATIVE_BACKUP_PASS count={count} elapsed={:?}",start.elapsed());
    let outcome=restore_latest(&canonical).expect("native actual Rust restore must succeed");
    assert_eq!(outcome.restored_from,backup.canonicalize().unwrap());
    assert!(outcome.safety_backup.starts_with(canonical.join("backups")));
    assert_eq!(read_count(&outcome.safety_backup),count,"safety must preserve count");
    assert_eq!(read_count(&canonical),count,"restored historical ledger count must remain stable");
    println!("QA6_1_LARGE_NATIVE_RESTORE_PASS count={count} elapsed={:?}",start.elapsed());
}
