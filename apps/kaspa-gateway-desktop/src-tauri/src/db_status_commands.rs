use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

#[derive(Debug, Clone, Serialize)]
pub struct SettingsDatabaseStatusRow {
    pub file: String,
    pub path: String,
    pub exists: bool,
    pub size_kb: f64,
    pub last_modified: String,
    pub details: String,
}

fn unix_ms_to_text(ms: u128) -> String {
    // Keep this simple and stable for frontend display.
    // JS can format later if needed.
    format!("{ms}")
}

fn find_existing_file(root: &Path, candidates: &[&str]) -> PathBuf {
    if let Ok(entries) = fs::read_dir(root) {
        for entry in entries.flatten() {
            let path = entry.path();
            let name = path
                .file_name()
                .and_then(|value| value.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();

            for candidate in candidates {
                if name == candidate.to_ascii_lowercase() {
                    return path;
                }
            }
        }
    }

    root.join(candidates[0])
}

fn file_status(
    root: &Path,
    display_name: &str,
    candidates: &[&str],
    details: String,
) -> SettingsDatabaseStatusRow {
    let path = find_existing_file(root, candidates);

    match fs::metadata(&path) {
        Ok(metadata) => {
            let modified = metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|duration| unix_ms_to_text(duration.as_millis()))
                .unwrap_or_else(|| "unknown".to_string());

            SettingsDatabaseStatusRow {
                file: display_name.to_string(),
                path: path.display().to_string(),
                exists: true,
                size_kb: metadata.len() as f64 / 1024.0,
                last_modified: modified,
                details,
            }
        }
        Err(_) => SettingsDatabaseStatusRow {
            file: display_name.to_string(),
            path: path.display().to_string(),
            exists: false,
            size_kb: 0.0,
            last_modified: "missing".to_string(),
            details: "missing".to_string(),
        },
    }
}

fn database_status_blocking() -> Result<Vec<SettingsDatabaseStatusRow>, String> {
    crate::db_state::with_repository_manager("settings.db_status", database_status_for_manager)
}

#[tauri::command]
pub async fn kgw_settings_database_status() -> Result<Vec<SettingsDatabaseStatusRow>, String> {
    tauri::async_runtime::spawn_blocking(database_status_blocking)
        .await
        .map_err(|error| format!("database status worker join failed: {error}"))?
}

fn database_status_for_manager(
    manager: &kaspa_gateway_db::DatabaseManager,
) -> Result<Vec<SettingsDatabaseStatusRow>, String> {
    let root = &manager.paths().root;
    // Status is an observation, not an initialization or repair operation.
    // Count only the canonical existing address store; never manufacture a
    // missing database just to populate the maintenance screen.
    let address_details = if manager
        .paths()
        .addresses
        .try_exists()
        .map_err(|error| error.to_string())?
    {
        let count = manager
            .addresses_repository()
            .map_err(|error| error.to_string())?
            .count()
            .map_err(|error| error.to_string())?;
        format!("{count} addresses")
    } else {
        "address count unavailable: canonical database absent".to_string()
    };

    let rows = vec![
        file_status(
            root,
            "Addresses.duckdb",
            &["Addresses.duckdb", "addresses.duckdb"],
            address_details,
        ),
        file_status(
            root,
            "AppData.duckdb",
            &["AppData.duckdb", "appdata.duckdb", "app_data.duckdb"],
            "application settings / app data".to_string(),
        ),
        file_status(
            root,
            "Transactions.duckdb",
            &["Transactions.duckdb", "transactions.duckdb"],
            "DuckDB transaction store / indexes".to_string(),
        ),
        file_status(
            root,
            "Transactions.sqlite",
            &["Transactions.sqlite", "transactions.sqlite"],
            "historical transaction ledger (SQLite); included in backup / restore".to_string(),
        ),
    ];

    Ok(rows)
}

#[derive(Debug, Clone, Serialize)]
pub struct SettingsDatabaseOperationResult {
    pub ok: bool,
    pub message: String,
    pub backup_path: Option<String>,
    pub rows: Vec<SettingsDatabaseStatusRow>,
}

fn db_operation_result(
    message: impl Into<String>,
    backup_path: Option<PathBuf>,
) -> Result<SettingsDatabaseOperationResult, String> {
    Ok(SettingsDatabaseOperationResult {
        ok: true,
        message: message.into(),
        backup_path: backup_path.map(|p| p.display().to_string()),
        rows: database_status_blocking()?,
    })
}

fn database_paths_for_root(root: &Path) -> Result<kaspa_gateway_db::DatabasePaths, String> {
    kaspa_gateway_db::DatabasePaths::new(root).map_err(|error| error.to_string())
}

fn backup_manager_databases(
    manager: &kaspa_gateway_db::DatabaseManager,
    label: &str,
) -> Result<PathBuf, String> {
    // A fresh application can have the three DuckDB stores but no SQLite
    // transaction ledger yet. Establish the canonical four-store snapshot
    // before native backup validation. Drop the ledger connection before
    // snapshotting, while retaining the caller's database-operation lock.
    drop(manager.transactions_repository().map_err(|error| error.to_string())?);
    kaspa_gateway_db::backup_restore::backup_databases(&manager.paths().root, label)
        .map_err(|error| error.to_string())
}

fn backup_all_databases_with_label(label: &str) -> Result<PathBuf, String> {
    crate::db_state::with_database_manager("settings.db.backup", |manager| {
        backup_manager_databases(manager, label)
    })
}

fn parse_database_kind(value: &str) -> Result<kaspa_gateway_db::DatabaseKind, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "appdata" | "app_data" | "app-data" | "appdata.duckdb" => {
            Ok(kaspa_gateway_db::DatabaseKind::AppData)
        }
        "addresses" | "addresses.duckdb" => Ok(kaspa_gateway_db::DatabaseKind::Addresses),
        "transactions" | "transactions.duckdb" => Ok(kaspa_gateway_db::DatabaseKind::Transactions),
        other => Err(format!("unknown database kind: {other}")),
    }
}

#[tauri::command]
pub fn kgw_settings_database_compact() -> Result<SettingsDatabaseOperationResult, String> {
    crate::db_state::with_database_manager("settings.db.compact", |manager| {
        manager.compact_all().map_err(|error| error.to_string())
    })?;

    db_operation_result("Database compact completed.", None)
}

#[tauri::command]
pub fn kgw_settings_database_clear_caches() -> Result<SettingsDatabaseOperationResult, String> {
    let removed = crate::db_state::with_database_manager("settings.db.clear_caches", |manager| {
        let cache = manager
            .app_cache_repository()
            .map_err(|error| error.to_string())?;
        cache.clear().map_err(|error| error.to_string())
    })?;

    db_operation_result(format!("Cache rows cleared: {removed}."), None)
}

#[tauri::command]
pub fn kgw_settings_database_backup() -> Result<SettingsDatabaseOperationResult, String> {
    let backup = backup_all_databases_with_label("kgw-db-backup")?;
    db_operation_result("Database backup completed.", Some(backup))
}

#[tauri::command]
pub fn kgw_settings_database_restore_latest() -> Result<SettingsDatabaseOperationResult, String> {
    crate::db_state::try_with_database_root("settings.db.restore", |root| {
        let restored = kaspa_gateway_db::backup_restore::restore_latest(root)
            .map_err(|error| error.to_string())?;
        let manager = kaspa_gateway_db::DatabaseManager::new(database_paths_for_root(root)?);
        let rows = database_status_for_manager(&manager).map_err(|error| {
            format!(
                "Restore data verified, but status refresh failed: {error}; safety backup: {}",
                restored.safety_backup.display()
            )
        })?;
        let mut message = format!(
            "Database restored and verified from: {}. Safety backup: {}",
            restored.restored_from.display(),
            restored.safety_backup.display()
        );
        if let Some(warning) = restored.cleanup_warning {
            message.push_str(&format!(". {warning}"));
        }
        Ok(SettingsDatabaseOperationResult {
            ok: true,
            message,
            backup_path: Some(restored.restored_from.display().to_string()),
            rows,
        })
    })
}

#[tauri::command]
pub fn kgw_settings_database_delete(
    database: String,
) -> Result<SettingsDatabaseOperationResult, String> {
    let kind = parse_database_kind(&database)?;
    let backup = backup_all_databases_with_label("kgw-pre-delete-backup")?;

    crate::db_state::with_database_manager("settings.db.delete", |manager| {
        manager
            .delete_and_reinitialize_database(kind)
            .map_err(|error| error.to_string())
    })?;

    db_operation_result(
        format!("Database deleted and reinitialized: {database}."),
        Some(backup),
    )
}


#[cfg(test)]
mod scoped_status_tests {
    use super::*;

    fn private_manager(label: &str) -> kaspa_gateway_db::DatabaseManager {
        let nonce = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "kgw-qa11-rc6-{label}-{}-{nonce}",
            std::process::id()
        ));
        assert!(!root.exists());
        let paths = database_paths_for_root(&root).expect("private paths");
        kaspa_gateway_db::DatabaseManager::new(paths)
    }

    #[test]
    fn backup_includes_lazy_sqlite_before_address_deletion_and_restores_records() {
        use kaspa_gateway_db::AddressRecord;
        let manager = private_manager("backup-before-ledger");
        manager.initialize_all().expect("initial DuckDB schema");
        assert!(!manager.paths().transactions_sqlite.exists());
        let address = "kaspa:qz0yqq8z3twwgg7lq2mjzg6w4edqys45w2wslz7tym2tc6s84580vvx9zr44g";
        {
            let repo = manager.addresses_repository().expect("addresses");
            let record = AddressRecord::new(address, "backup fixture".to_owned(), "mainnet")
                .expect("record");
            repo.upsert(&record).expect("save fixture");
        }
        {
            let settings = manager.app_settings_repository().expect("settings");
            settings.set("qa11.backup.fixture", "before").expect("save setting");
        }
        let backup = backup_manager_databases(&manager, "kgw-db-backup").expect("four-store backup");
        for name in ["Addresses.duckdb", "AppData.duckdb", "Transactions.duckdb", "Transactions.sqlite"] {
            assert!(backup.join(name).is_file(), "missing snapshot {name}");
        }
        assert!(manager.paths().transactions_sqlite.is_file());
        {
            let repo = manager.addresses_repository().expect("addresses");
            repo.delete(address).expect("delete fixture");
            assert_eq!(repo.count().expect("after delete"), 0);
            let tx = manager.transactions_repository().expect("existing ledger");
            tx.delete_for_address(address).expect("delete cached transactions");
        }
        {
            let settings = manager.app_settings_repository().expect("settings");
            settings.set("qa11.backup.fixture", "after").expect("mutate setting");
        }
        let restored = kaspa_gateway_db::backup_restore::restore_latest(&manager.paths().root)
            .expect("strict compatible restore");
        assert_eq!(
            restored.restored_from.canonicalize().expect("canonical restored path"),
            backup.canonicalize().expect("canonical pinned backup path"),
            "restoration must target the exact original snapshot"
        );
        assert!(restored.safety_backup.join("Transactions.sqlite").is_file());
        {
            let repo = manager.addresses_repository().expect("restored address store");
            let rows = repo.list().expect("restored records");
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].address, address);
            assert_eq!(rows[0].name, "backup fixture");
        }
        {
            let settings = manager.app_settings_repository().expect("restored settings");
            assert_eq!(settings.get("qa11.backup.fixture").unwrap().as_deref(), Some("before"));
        }
        std::fs::remove_dir_all(&manager.paths().root).expect("remove private test root");
    }

    #[test]
    fn status_of_missing_databases_does_not_create_them() {
        let manager = private_manager("missing");
        let rows = database_status_for_manager(&manager).expect("status");
        assert_eq!(rows.len(), 4);
        assert!(rows.iter().all(|row| !row.exists && row.details == "missing"));
        assert!(!manager.paths().root.exists());
    }

    #[test]
    fn status_counts_existing_addresses_without_opening_unrelated_stores() {
        let manager = private_manager("existing");
        {
            let repo = manager.addresses_repository().expect("address store");
            assert_eq!(repo.count().expect("count"), 0);
        }
        let rows = database_status_for_manager(&manager).expect("status");
        assert_eq!(rows.len(), 4);
        let addresses = rows.iter().find(|row| row.file == "Addresses.duckdb").expect("addresses");
        assert!(addresses.exists);
        assert_eq!(addresses.details, "0 addresses");
        assert_eq!(rows.iter().filter(|row| row.exists).count(), 1);
        assert!(!manager.paths().app_data.exists());
        assert!(!manager.paths().transactions.exists());
        assert!(!manager.paths().transactions_sqlite.exists());
        std::fs::remove_dir_all(&manager.paths().root).expect("remove private test root");
    }
}
