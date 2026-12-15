//! AUD-001: pinned backup selection and native, compensating database restore.
use crate::{DATABASE_SCHEMA_VERSION, DbError, Result};
use duckdb::Connection;
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

const DATABASES: [&str; 4] = [
    "AppData.duckdb",
    "Addresses.duckdb",
    "Transactions.duckdb",
    "Transactions.sqlite",
];
static ACTIVE_ROOTS: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
fn invalid(message: impl Into<String>) -> DbError {
    DbError::InvalidRecord(message.into())
}
fn sql_string(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}
fn identifier(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}
fn path_sql(path: &Path) -> Result<String> {
    let value = path
        .to_str()
        .ok_or_else(|| invalid("database path is not UTF-8"))?;
    if value.contains('\0') {
        return Err(invalid("database path contains NUL"));
    }
    Ok(sql_string(value))
}
struct RootGuard(PathBuf);
impl Drop for RootGuard {
    fn drop(&mut self) {
        if let Ok(mut roots) = ACTIVE_ROOTS.get_or_init(Default::default).lock() {
            roots.remove(&self.0);
        }
    }
}
fn enter(root: &Path) -> Result<RootGuard> {
    let root = root.canonicalize()?;
    let mut roots = ACTIVE_ROOTS
        .get_or_init(Default::default)
        .lock()
        .map_err(|_| invalid("database restore ownership lock poisoned"))?;
    if !roots.insert(root.clone()) {
        return Err(invalid("database backup/restore already in progress"));
    }
    Ok(RootGuard(root))
}
struct WorkCleanupGuard {
    path: PathBuf,
    keep_for_diagnostics: bool,
}
impl WorkCleanupGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, keep_for_diagnostics: false }
    }
    fn preserve(&mut self) {
        self.keep_for_diagnostics = true;
    }
}
impl Drop for WorkCleanupGuard {
    fn drop(&mut self) {
        if !self.keep_for_diagnostics {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

fn work_directory(root: &Path) -> Result<PathBuf> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| invalid(e.to_string()))?
        .as_nanos();
    let path = root.join(format!(".kgw-restore-work-{}-{stamp}", std::process::id()));
    fs::create_dir(&path)?;
    Ok(path)
}
fn database_names(root: &Path) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for (index, name) in DATABASES.iter().enumerate() {
        let path = root.join(name);
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.file_type().is_file() => names.push((*name).to_owned()),
            Ok(_) => {
                return Err(invalid(format!(
                    "not a regular database file: {}",
                    path.display()
                )));
            }
            Err(error) if index == 3 && error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(invalid(format!(
                    "required database {}: {error}",
                    path.display()
                )));
            }
        }
    }
    Ok(names)
}
fn tables(name: &str) -> &'static [&'static str] {
    match name {
        "AppData.duckdb" => &[
            "app_settings",
            "cache",
            "known_names",
            "schema_migrations",
            "user_state",
        ],
        "Addresses.duckdb" => &["addresses", "schema_migrations"],
        "Transactions.sqlite" => &["address_transactions", "schema_migrations", "transactions"],
        _ => &["schema_migrations", "transactions"],
    }
}

fn sqlite_expected_tables() -> &'static [&'static str] {
    &[
        "address_transactions",
        "address_transactions_fts",
        "address_transactions_fts_config",
        "address_transactions_fts_content",
        "address_transactions_fts_data",
        "address_transactions_fts_docsize",
        "address_transactions_fts_idx",
        "schema_migrations",
        "transactions",
    ]
}
fn native_backup(source: &Path, destination: &Path, name: &str) -> Result<()> {
    if name.ends_with(".sqlite") {
        let connection = rusqlite::Connection::open_with_flags(
            source,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        connection.execute("VACUUM INTO ?1", [destination.to_string_lossy().as_ref()])?;
    } else {
        let connection = Connection::open_in_memory()?;
        connection.execute_batch(&format!("ATTACH {} AS aud_live (READ_ONLY);", path_sql(source)?))?;
        if name == "AppData.duckdb" {
            validate_protected_rows(&connection, "aud_live")?;
        }
        connection.execute_batch(&format!("ATTACH {} AS aud_snapshot; COPY FROM DATABASE aud_live TO aud_snapshot; DETACH aud_snapshot; DETACH aud_live;", path_sql(destination)?))?;
    }
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(destination)?
        .sync_all()?;
    Ok(())
}
type SecureSettingVerifier = fn(&str, &str) -> bool;
static SECURE_SETTING_VERIFIER: OnceLock<SecureSettingVerifier> = OnceLock::new();

/// Register the trusted account's native verifier before starting the desktop.
/// It receives only a scoped key and ciphertext, and must not call the database.
/// Without a verifier, backup/restore is available only for non-secret settings.
pub fn register_secure_setting_verifier(verify: SecureSettingVerifier) -> Result<()> {
    SECURE_SETTING_VERIFIER
        .set(verify)
        .map_err(|_| invalid("secure setting verifier already installed"))
}

fn validate_protected_rows(connection: &Connection, alias: &str) -> Result<()> {
    validate_protected_rows_with(connection, alias, SECURE_SETTING_VERIFIER.get().copied())
}

fn validate_protected_rows_with(
    connection: &Connection,
    alias: &str,
    verifier: Option<SecureSettingVerifier>,
) -> Result<()> {
    // Public settings can legitimately exist in just one table. Secure rows
    // require a one-to-one, case-sensitive match of key and ciphertext.
    let mut mirrors = std::collections::HashMap::new();
    let mismatch = || invalid("secure setting mirrors are missing or inconsistent");
    for table in ["app_settings", "user_state"] {
        let mut query = connection.prepare(&format!(
            "SELECT key, value FROM {alias}.main.{table}"
        ))?;
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            let key: String = row.get(0)?;
            if !super::reserved_setting_key(&key) {
                continue;
            }
            let value: String = row.get(1)?;
            let canonical = key.strip_prefix(super::SECURE_SETTING_PREFIX).is_some_and(|name| {
                !name.is_empty()
                    && name.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
            });
            let valid = value.strip_prefix(super::SEALED_VALUE_PREFIX).is_some_and(|hex| {
                (2..=131_072).contains(&hex.len()) && hex.len() % 2 == 0
                    && hex.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            });
            if !canonical || !valid {
                return Err(invalid("unprotected or invalid secure setting in database"));
            }
            if table == "app_settings" {
                if mirrors.insert(key, value).is_some() {
                    return Err(mismatch());
                }
            } else {
                if mirrors.remove(&key).as_deref() != Some(value.as_str()) {
                    return Err(mismatch());
                }
                if !verifier.is_some_and(|verify| verify(&key, &value)) {
                    return Err(invalid("secure setting could not be authenticated for this account"));
                }
            }
        }
    }
    if !mirrors.is_empty() {
        return Err(mismatch());
    }
    Ok(())
}

fn duck_signature(connection: &Connection, alias: &str, name: &str) -> Result<Vec<String>> {
    let mut statement = connection.prepare(&format!("SELECT table_name FROM information_schema.tables WHERE table_catalog={} AND table_schema='main' AND table_type='BASE TABLE' ORDER BY table_name", sql_string(alias)))?;
    let actual = statement
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    if actual != tables(name) {
        return Err(invalid(format!("incompatible table set in {name}")));
    }
    if name == "AppData.duckdb" {
        validate_protected_rows(connection, alias)?;
    }
    let version: i64 = connection.query_row(
        &format!("SELECT COALESCE(MAX(version),0) FROM {alias}.main.schema_migrations"),
        [],
        |row| row.get(0),
    )?;
    if version != DATABASE_SCHEMA_VERSION {
        return Err(invalid(format!(
            "incompatible schema version in {name}: {version}"
        )));
    }
    let mut statement = connection.prepare(&format!("SELECT table_name || ':' || column_name || ':' || data_type || ':' || is_nullable FROM information_schema.columns WHERE table_catalog={} AND table_schema='main' ORDER BY table_name, ordinal_position", sql_string(alias)))?;
    Ok(statement
        .query_map([], |row| row.get(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?)
}
fn duck_pair(live: &Path, snapshot: &Path) -> Result<Connection> {
    let connection = Connection::open_in_memory()?;
    connection.execute_batch(&format!(
        "ATTACH {} AS aud_live; ATTACH {} AS aud_snapshot (READ_ONLY);",
        path_sql(live)?,
        path_sql(snapshot)?
    ))?;
    Ok(connection)
}
fn sqlite_pair(live: &Path, snapshot: &Path) -> Result<rusqlite::Connection> {
    let connection =
        rusqlite::Connection::open_with_flags(live, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    connection.busy_timeout(std::time::Duration::from_secs(5))?;
    connection.execute(
        "ATTACH DATABASE ?1 AS aud_snapshot",
        [snapshot.to_string_lossy().as_ref()],
    )?;
    Ok(connection)
}
fn sqlite_signature(connection: &rusqlite::Connection, alias: &str) -> Result<Vec<String>> {
    let integrity: String =
        connection.query_row(&format!("PRAGMA {alias}.integrity_check"), [], |row| {
            row.get(0)
        })?;
    if integrity != "ok" {
        return Err(invalid(format!(
            "SQLite integrity check failed: {integrity}"
        )));
    }
    let version: i64 = connection.query_row(
        &format!("SELECT COALESCE(MAX(version),0) FROM {alias}.schema_migrations"),
        [],
        |row| row.get(0),
    )?;
    if version != DATABASE_SCHEMA_VERSION {
        return Err(invalid("incompatible SQLite schema version"));
    }
    let mut statement = connection.prepare(&format!("SELECT name FROM {alias}.sqlite_schema WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name"))?;
    let actual = statement
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    if actual != sqlite_expected_tables() {
        return Err(invalid(format!(
            "incompatible SQLite table set: expected {:?}, found {actual:?}",
            sqlite_expected_tables()
        )));
    }
    let mut signature = Vec::new();
    for table in tables("Transactions.sqlite") {
        let mut statement =
            connection.prepare(&format!("PRAGMA {alias}.table_info({})", identifier(table)))?;
        for row in statement.query_map([], |row| {
            Ok(format!(
                "{}:{}:{}:{}:{:?}",
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(5)?,
                row.get::<_, Option<String>>(4)?
            ))
        })? {
            signature.push(format!("{table}:{}", row?));
        }
    }
    Ok(signature)
}
fn difference_sql(alias: &str, table: &str, all: bool) -> String {
    let table = identifier(table);
    let op = if all { "EXCEPT ALL" } else { "EXCEPT" };
    format!(
        "SELECT COUNT(*) FROM (SELECT * FROM (SELECT * FROM {alias}.{table} {op} SELECT * FROM aud_snapshot.{table}) UNION ALL SELECT * FROM (SELECT * FROM aud_snapshot.{table} {op} SELECT * FROM {alias}.{table}))"
    )
}
#[derive(Clone, Copy, PartialEq)]
enum Action {
    Validate,
    Replace,
    Verify,
}
fn operate(live: &Path, snapshot: &Path, name: &str, action: Action) -> Result<()> {
    if name.ends_with(".sqlite") {
        let connection = sqlite_pair(live, snapshot)?;
        if sqlite_signature(&connection, "main")? != sqlite_signature(&connection, "aud_snapshot")?
        {
            return Err(invalid("incompatible SQLite columns"));
        }
        if action == Action::Validate {
            return Ok(());
        }
        if action == Action::Replace {
            connection.execute_batch("BEGIN IMMEDIATE;")?;
        }
        let result = (|| -> Result<()> {
            if action == Action::Replace {
                // Delete dependent relations before canonical transactions so
                // ON DELETE CASCADE cannot remove rows restored later.
                for table in ["address_transactions", "transactions", "schema_migrations"] {
                    connection
                        .execute_batch(&format!("DELETE FROM main.{};", identifier(table)))?;
                }

                // Restore canonical/independent rows before dependent relations.
                for table in ["schema_migrations", "transactions", "address_transactions"] {
                    connection.execute_batch(&format!(
                        "INSERT INTO main.{0} SELECT * FROM aud_snapshot.{0};",
                        identifier(table)
                    ))?;
                }
            }

            for table in tables(name) {
                let count: i64 =
                    connection
                        .query_row(&difference_sql("main", table, false), [], |row| row.get(0))?;
                if count != 0 {
                    return Err(invalid(format!("restored data mismatch: {name}/{table}")));
                }
            }
            if action == Action::Replace {
                connection.execute_batch("COMMIT;")?;
            }
            Ok(())
        })();
        if result.is_err() && action == Action::Replace {
            let _ = connection.execute_batch("ROLLBACK;");
        }
        result
    } else {
        let connection = duck_pair(live, snapshot)?;
        if duck_signature(&connection, "aud_live", name)?
            != duck_signature(&connection, "aud_snapshot", name)?
        {
            return Err(invalid(format!("incompatible columns in {name}")));
        }
        if action == Action::Replace {
            connection.execute_batch("BEGIN TRANSACTION;")?;
        }
        let result = (|| -> Result<()> {
            for table in tables(name) {
                if action == Action::Validate {
                    let _: i64 = connection.query_row(
                        &format!(
                            "SELECT COUNT(*) FROM (SELECT DISTINCT * FROM aud_snapshot.{})",
                            identifier(table)
                        ),
                        [],
                        |row| row.get(0),
                    )?;
                    continue;
                }
                if action == Action::Replace {
                    connection.execute_batch(&format!("DELETE FROM aud_live.{0}; INSERT INTO aud_live.{0} SELECT * FROM aud_snapshot.{0};", identifier(table)))?;
                }
                let count: i64 =
                    connection.query_row(&difference_sql("aud_live", table, true), [], |row| {
                        row.get(0)
                    })?;
                if count != 0 {
                    return Err(invalid(format!("restored data mismatch: {name}/{table}")));
                }
            }
            if action == Action::Replace {
                connection.execute_batch("COMMIT;")?;
            }
            Ok(())
        })();
        if result.is_err() && action == Action::Replace {
            let _ = connection.execute_batch("ROLLBACK;");
        }
        result
    }
}
fn backup_inner(root: &Path, label: &str) -> Result<PathBuf> {
    let names = database_names(root)?;
    let temporary = work_directory(root)?;
    let _work_cleanup = WorkCleanupGuard::new(temporary.clone());
    let snapshot = temporary.join("snapshot");
    fs::create_dir(&snapshot)?;
    for name in &names {
        native_backup(&root.join(name), &snapshot.join(name), name)?;
        operate(&root.join(name), &snapshot.join(name), name, Action::Verify)?;
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| invalid(e.to_string()))?
        .as_millis();
    let backup_root = root.join("backups");
    fs::create_dir_all(&backup_root)?;
    let destination = backup_root.join(format!("{label}-{stamp}"));
    if destination.exists() {
        return Err(invalid(
            "backup destination already exists; nothing overwritten",
        ));
    }
    fs::rename(&snapshot, &destination)?;
    fs::remove_dir(&temporary)?;
    Ok(destination)
}
/// Call under the application's database-operation ownership boundary.
pub fn backup_databases(root: &Path, label: &str) -> Result<PathBuf> {
    if !matches!(label, "kgw-db-backup" | "kgw-pre-delete-backup") {
        return Err(invalid("unsupported backup label"));
    }
    let _guard = enter(root)?;
    backup_inner(root, label)
}
fn latest_backup(root: &Path) -> Result<PathBuf> {
    let mut directories = Vec::new();
    for entry in fs::read_dir(root.join("backups"))? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            directories.push(entry.path());
        }
    }
    // Preserve the established ordering and historical safety-backup eligibility.
    directories.sort();
    directories
        .pop()
        .ok_or_else(|| invalid("no database backup directories found"))
}
fn same_bytes(left: &Path, right: &Path) -> Result<bool> {
    let mut left = File::open(left)?;
    let mut right = File::open(right)?;
    let mut remaining = left.metadata()?.len();
    if remaining != right.metadata()?.len() {
        return Ok(false);
    }
    let (mut a, mut b) = ([0_u8; 65536], [0_u8; 65536]);
    while remaining > 0 {
        let size = remaining.min(a.len() as u64) as usize;
        left.read_exact(&mut a[..size])?;
        right.read_exact(&mut b[..size])?;
        if a[..size] != b[..size] {
            return Ok(false);
        }
        remaining -= size as u64;
    }
    Ok(true)
}
fn inventory(directory: &Path) -> Result<Vec<(String, u64, SystemTime)>> {
    if !fs::symlink_metadata(directory)?.file_type().is_dir() {
        return Err(invalid("backup directory identity changed"));
    }
    let mut entries = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry
            .file_name()
            .to_str()
            .ok_or_else(|| invalid("invalid backup filename"))?
            .to_owned();
        let allowed = DATABASES.iter().any(|db| {
            name == *db
                || name == format!("{db}.wal")
                || (db.ends_with(".sqlite")
                    && (name == format!("{db}-wal") || name == format!("{db}-shm")))
        });
        let metadata = fs::symlink_metadata(entry.path())?;
        if !allowed || !metadata.file_type().is_file() {
            return Err(invalid(format!("unexpected backup member: {name}")));
        }
        entries.push((name, metadata.len(), metadata.modified()?));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(entries)
}
struct PinnedBackup {
    path: PathBuf,
    work: PathBuf,
    original_bytes: PathBuf,
    source: PathBuf,
    inventory: Vec<(String, u64, SystemTime)>,
    cleanup: WorkCleanupGuard,
}
impl PinnedBackup {
    fn unchanged(&self) -> Result<()> {
        if self.path.canonicalize()? != self.path || inventory(&self.path)? != self.inventory {
            return Err(invalid(
                "selected backup changed; restore aborted without reselection",
            ));
        }
        for (name, _, _) in &self.inventory {
            if !same_bytes(&self.path.join(name), &self.original_bytes.join(name))? {
                return Err(invalid(
                    "selected backup content changed; restore aborted without reselection",
                ));
            }
        }
        Ok(())
    }
    fn capture(root: &Path, selected: PathBuf) -> Result<Self> {
        let path = selected.canonicalize()?;
        let before = inventory(&path)?;
        let work = work_directory(root)?;
        let cleanup = WorkCleanupGuard::new(work.clone());
        let original_bytes = work.join("pinned-bytes");
        let source = work.join("restore-source");
        fs::create_dir(&original_bytes)?;
        fs::create_dir(&source)?;
        // These are closed backup files, never files from an open live database.
        for (name, _, _) in &before {
            fs::copy(path.join(name), original_bytes.join(name))?;
            fs::copy(original_bytes.join(name), source.join(name))?;
        }
        let pinned = Self {
            path,
            work,
            original_bytes,
            source,
            inventory: before,
            cleanup,
        };
        pinned.unchanged()?;
        Ok(pinned)
    }
}
#[derive(Debug)]
pub struct RestoreOutcome {
    pub restored_from: PathBuf,
    pub safety_backup: PathBuf,
    pub cleanup_warning: Option<String>,
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    Pinned,
    BeforeSafety,
    SafetyCreated,
    Applied(usize),
}
/// Restores one pinned pre-attempt snapshot. No fallback selection is performed.
pub fn restore_latest(root: &Path) -> Result<RestoreOutcome> {
    restore_with_hook(root, |_| Ok(()))
}
fn restore_with_hook(
    root: &Path,
    mut hook: impl FnMut(Phase) -> Result<()>,
) -> Result<RestoreOutcome> {
    let _guard = enter(root)?;
    let selected = latest_backup(root)?;
    let mut pinned = PinnedBackup::capture(root, selected)?;
    let names = database_names(root)?;
    if database_names(&pinned.source)? != names {
        return Err(invalid(
            "backup database set is incompatible with the current database set",
        ));
    }
    hook(Phase::Pinned)?;
    pinned.unchanged()?;
    for name in &names {
        operate(
            &root.join(name),
            &pinned.source.join(name),
            name,
            Action::Validate,
        )?;
    }
    hook(Phase::BeforeSafety)?;
    let safety = backup_inner(root, "kgw-pre-restore-backup")?;
    hook(Phase::SafetyCreated)?;
    pinned.unchanged()?;
    let mut attempted = Vec::new();
    let result = (|| -> Result<()> {
        for (index, name) in names.iter().enumerate() {
            attempted.push(name);
            operate(
                &root.join(name),
                &pinned.source.join(name),
                name,
                Action::Replace,
            )?;
            hook(Phase::Applied(index))?;
        }
        for name in &names {
            operate(
                &root.join(name),
                &pinned.source.join(name),
                name,
                Action::Verify,
            )?;
        }
        pinned.unchanged()?;
        Ok(())
    })();
    if let Err(error) = result {
        let mut recovery_errors = Vec::new();
        for name in attempted.into_iter().rev() {
            if let Err(recovery) =
                operate(&root.join(name), &safety.join(name), name, Action::Replace)
            {
                recovery_errors.push(format!("{name}: {recovery}"));
            }
        }
        for name in &names {
            if let Err(recovery) =
                operate(&root.join(name), &safety.join(name), name, Action::Verify)
            {
                recovery_errors.push(format!("verification {name}: {recovery}"));
            }
        }
        let recovery = if recovery_errors.is_empty() {
            "current data recovered and verified".to_owned()
        } else {
            format!("RECOVERY FAILED: {}", recovery_errors.join("; "))
        };
        // A partial restore needs its evidence retained for investigation.
        pinned.cleanup.preserve();
        return Err(invalid(format!(
            "Restore failed: {error}; {recovery}; retained safety backup: {}; diagnostic workspace: {}",
            safety.display(),
            pinned.work.display()
        )));
    }
    let cleanup_warning = fs::remove_dir_all(&pinned.work).err().map(|error| {
        format!("restored and verified, but temporary workspace cleanup failed: {error}")
    });
    if cleanup_warning.is_some() {
        pinned.cleanup.preserve();
    }
    Ok(RestoreOutcome {
        restored_from: pinned.path,
        safety_backup: safety,
        cleanup_warning,
    })
}

#[cfg(test)]
#[path = "backup_restore_tests.rs"]
mod tests;

#[cfg(test)]
#[test]
fn backup_rejects_legacy_values_in_either_settings_table() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("ATTACH ':memory:' AS test_store; USE test_store;").unwrap();
    super::initialize_app_data_schema(&db).unwrap();
    for table in ["app_settings", "user_state"] {
        for invalid_value in ["plain", "kgw.dpapi.v1:", "kgw.dpapi.v1:abc", "kgw.dpapi.v1:zz"] {
            db.execute(&format!("INSERT INTO {table} VALUES (' SECURE.setting.token', ?1, 1)"), [invalid_value]).unwrap();
            assert!(validate_protected_rows(&db, "test_store").is_err());
            db.execute(&format!("DELETE FROM {table}"), []).unwrap();
        }
    }
    validate_protected_rows(&db, "test_store").unwrap();
}

#[cfg(test)]
#[test]
fn secure_backups_require_matching_canonical_mirrors_and_native_verification() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("ATTACH ':memory:' AS test_store; USE test_store;").unwrap();
    super::initialize_app_data_schema(&db).unwrap();
    let check = |verifier| validate_protected_rows_with(&db, "test_store", verifier);
    let approve: SecureSettingVerifier = |_, _| true;
    let deny: SecureSettingVerifier = |_, _| false;
    db.execute_batch("INSERT INTO app_settings VALUES ('ordinary', 'unpaired', 1)").unwrap();
    check(None).unwrap();
    db.execute_batch("INSERT INTO app_settings VALUES ('secure.setting.token', 'kgw.dpapi.v1:aa', 1)").unwrap();
    assert!(check(Some(approve)).is_err());
    db.execute_batch("INSERT INTO user_state VALUES ('secure.setting.token', 'kgw.dpapi.v1:bb', 1)").unwrap();
    assert!(check(Some(approve)).is_err());
    db.execute_batch("UPDATE user_state SET value = 'kgw.dpapi.v1:aa'").unwrap();
    assert!(check(None).is_err());
    assert!(check(Some(deny)).is_err());
    check(Some(approve)).unwrap();
    db.execute_batch("DELETE FROM app_settings").unwrap();
    assert!(check(Some(approve)).is_err());
    db.execute_batch("INSERT INTO app_settings SELECT * FROM user_state").unwrap();
    for value in ["plain", "616263", "kgw.dpapi.v1:", "kgw.dpapi.v1:a", "kgw.dpapi.v1:AA", "kgw.dpapi.v2:00"] {
        for table in ["app_settings", "user_state"] {
            db.execute(&format!("UPDATE {table} SET value = ?1"), [value]).unwrap();
        }
        assert!(check(Some(approve)).is_err());
    }
    for key in ["secure.setting.", " SECURE.setting.token", "secure.setting.one two", "secure.setting./"] {
        db.execute_batch("DELETE FROM app_settings; DELETE FROM user_state;").unwrap();
        for table in ["app_settings", "user_state"] {
            db.execute(&format!("INSERT INTO {table} VALUES (?1, 'kgw.dpapi.v1:aa', 1)"), [key]).unwrap();
        }
        assert!(check(Some(approve)).is_err());
    }
}
