//! Current-user DPAPI only. No IPC path returns plaintext or raw database errors.
//! The two legacy tables must always be updated in one DuckDB transaction.
use super::{SecureSettingReport, SecureSettingRequest, validate_safe_key, validate_secure_value};
use crate::{db_state, scoped_profile_enrollment as dpapi};
use duckdb::{Connection, OptionalExt, Transaction, params};
use kaspa_gateway_db::{SEALED_VALUE_PREFIX, SECURE_SETTING_PREFIX, initialize_app_data_schema};
use sha2::{Digest, Sha256};
use std::fmt::Write;
use zeroize::Zeroizing;

const UNAVAILABLE: &str = "Secure settings database unavailable.";
const INVALID: &str = "Secure setting could not be authenticated for this account.";
const LEGACY: &str = "Legacy secure settings could not be protected. Check this account or re-enter the affected values.";
const MAX_CIPHERTEXT: usize = 65_536;

fn scoped_key(key: &str) -> Result<String, String> {
    validate_safe_key(key)?;
    Ok(format!("{SECURE_SETTING_PREFIX}{key}"))
}

// Separate from enrollment and from every other key, including case variants.
fn purpose(key: &str) -> [u8; 32] {
    Sha256::new()
        .chain_update(b"KaspaGateway/secure-settings/v1\0")
        .chain_update(key.as_bytes())
        .finalize()
        .into()
}

fn decode_hex(input: &str, limit: usize) -> Result<Zeroizing<Vec<u8>>, String> {
    if input.len() > limit * 2
        || !input.len().is_multiple_of(2)
        || !input
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(INVALID.into());
    }
    let mut decoded = Zeroizing::new(Vec::with_capacity(input.len() / 2));
    for i in (0..input.len()).step_by(2) {
        decoded.push(u8::from_str_radix(&input[i..i + 2], 16).map_err(|_| INVALID)?);
    }
    Ok(decoded)
}

fn verify(key: &str, envelope: &str, expected: Option<&[u8]>) -> Result<(), String> {
    let hex = envelope.strip_prefix(SEALED_VALUE_PREFIX).ok_or(INVALID)?;
    let mut blob = decode_hex(hex, MAX_CIPHERTEXT)?;
    let plain = dpapi::unseal_for_entropy(&mut blob, &purpose(key)).map_err(|_| INVALID)?;
    let value = plain.as_bytes().strip_prefix(b"\x01").ok_or(INVALID)?;
    let text = std::str::from_utf8(value).map_err(|_| INVALID)?;
    validate_secure_value(text).map_err(|_| INVALID)?;
    if expected.is_some_and(|bytes| value != bytes) {
        return Err(INVALID.into());
    }
    Ok(())
}

pub(super) fn verify_backup_row(key: &str, envelope: &str) -> bool {
    verify(key, envelope, None).is_ok()
}

fn seal(key: &str, value: &str) -> Result<String, String> {
    validate_secure_value(value)?;
    // Frame the payload so even a legacy empty value produces a nonempty DPAPI input.
    let mut frame = Zeroizing::new(Vec::with_capacity(1 + value.len()));
    frame.push(1);
    frame.extend_from_slice(value.as_bytes());
    let bytes = dpapi::seal_for_entropy(&mut frame, &purpose(key)).map_err(|_| INVALID)?;
    let mut envelope = String::from(SEALED_VALUE_PREFIX);
    envelope.reserve(bytes.len() * 2);
    for byte in bytes {
        write!(envelope, "{byte:02x}").map_err(|_| INVALID)?;
    }
    verify(key, &envelope, Some(value.as_bytes()))?;
    Ok(envelope)
}

fn with_database<T>(
    action: impl FnOnce(&mut Connection) -> Result<T, String>,
) -> Result<T, String> {
    db_state::with_repository_manager("secure settings", |manager| {
        let mut db = manager.open_app_data().map_err(|_| UNAVAILABLE)?;
        initialize_app_data_schema(&db).map_err(|_| UNAVAILABLE)?;
        action(&mut db)
    })
}

// Do not use the generic repository. The reserved namespace has no generic reader.
fn write_pair(tx: &Transaction<'_>, key: &str, sealed: &str) -> Result<(), String> {
    for table in ["app_settings", "user_state"] {
        tx.execute(&format!(
            "INSERT INTO {table} (key, value, updated_at_ms) VALUES (?1, ?2, epoch_ms(now()))
             ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at_ms = excluded.updated_at_ms"
        ), params![key, sealed]).map_err(|_| UNAVAILABLE)?;
    }
    Ok(())
}

// Only the migration can repair an interrupted legacy write with a missing mirror.
// A conflict is never resolved by silently choosing one of the values.
fn read_pair(
    tx: &Transaction<'_>,
    key: &str,
    repair: bool,
) -> Result<Option<Zeroizing<String>>, String> {
    let read = |table: &str| {
        tx.query_row(
            &format!("SELECT value FROM {table} WHERE key = ?1"),
            params![key],
            |row| row.get::<_, String>(0).map(Zeroizing::new),
        )
        .optional()
        .map_err(|_| UNAVAILABLE.to_string())
    };
    match (read("app_settings")?, read("user_state")?) {
        (None, None) => Ok(None),
        (Some(a), Some(b)) if *a == *b => Ok(Some(a)),
        (Some(a), None) | (None, Some(a)) if repair => Ok(Some(a)),
        _ => Err(INVALID.into()),
    }
}

fn masked_report(key: String, stored: bool) -> SecureSettingReport {
    SecureSettingReport {
        key,
        stored,
        masked_value: if stored { "********" } else { "" }.into(),
        message: if stored {
            "Secure setting protected for this Windows account."
        } else {
            "Secure setting not found."
        }
        .into(),
    }
}

pub(super) fn store(request: SecureSettingRequest) -> Result<SecureSettingReport, String> {
    let key = scoped_key(&request.key)?;
    let envelope = seal(&key, &request.value)?;
    let name = request.key.clone();
    drop(request);
    with_database(|db| {
        let tx = db.transaction().map_err(|_| UNAVAILABLE)?;
        write_pair(&tx, &key, &envelope)?;
        tx.commit().map_err(|_| UNAVAILABLE)?;
        Ok(masked_report(name, true))
    })
}

pub(super) fn get_masked(name: String) -> Result<SecureSettingReport, String> {
    with_database(|db| read_masked(db, name))
}

fn read_masked(db: &mut Connection, name: String) -> Result<SecureSettingReport, String> {
    let key = scoped_key(&name)?;
    let tx = db.transaction().map_err(|_| UNAVAILABLE)?;
    let entry = read_pair(&tx, &key, false)?;
    if let Some(envelope) = &entry {
        verify(&key, envelope, None)?;
    }
    tx.commit().map_err(|_| UNAVAILABLE)?;
    Ok(masked_report(name, entry.is_some()))
}

pub(super) fn migrate_existing() -> Result<(), String> {
    db_state::with_repository_manager("secure settings migration", |manager| {
        if !manager
            .paths()
            .app_data
            .try_exists()
            .map_err(|_| UNAVAILABLE)?
        {
            return Ok(());
        }
        let mut db = manager.open_app_data().map_err(|_| UNAVAILABLE)?;
        initialize_app_data_schema(&db).map_err(|_| UNAVAILABLE)?;
        migrate(&mut db)
    })
}

// Only this startup migration recognizes canonical old hex. Never accept it in
// the metadata reader. If validation or sealing fails, rollback preserves both
// original copies. No legacy value, SQL error or affected key goes into logs.
fn migrate(db: &mut Connection) -> Result<(), String> {
    let tx = db.transaction().map_err(|_| UNAVAILABLE)?;
    let keys = {
        let mut stmt = tx.prepare(
            "SELECT key FROM app_settings WHERE starts_with(key, ?1) AND NOT starts_with(value, ?2)
             UNION
             SELECT key FROM user_state WHERE starts_with(key, ?1) AND NOT starts_with(value, ?2)"
        ).map_err(|_| UNAVAILABLE)?;
        stmt.query_map(params![SECURE_SETTING_PREFIX, SEALED_VALUE_PREFIX], |row| {
            row.get::<_, String>(0)
        })
        .map_err(|_| UNAVAILABLE)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| UNAVAILABLE)?
    };
    for key in keys {
        validate_safe_key(key.strip_prefix(SECURE_SETTING_PREFIX).ok_or(LEGACY)?)
            .map_err(|_| LEGACY)?;
        let legacy = read_pair(&tx, &key, true)
            .map_err(|_| LEGACY)?
            .ok_or(LEGACY)?;
        let plain = decode_hex(&legacy, 16_384).map_err(|_| LEGACY)?;
        let text = std::str::from_utf8(&plain).map_err(|_| LEGACY)?;
        let envelope = seal(&key, text).map_err(|_| LEGACY)?;
        write_pair(&tx, &key, &envelope)?;
    }
    tx.commit().map_err(|_| UNAVAILABLE.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        initialize_app_data_schema(&db).unwrap();
        db
    }

    fn row(db: &Connection, table: &str, key: &str) -> String {
        db.query_row(
            &format!("SELECT value FROM {table} WHERE key = ?1"),
            params![key],
            |row| row.get(0),
        )
        .unwrap()
    }

    #[test]
    fn protection_is_randomized_bound_to_the_key_and_detects_tampering() {
        let key = scoped_key("synthetic").unwrap();
        let other = scoped_key("another").unwrap();
        let value = "synthetic-only-مثال";
        let sealed = seal(&key, value).unwrap();
        assert!(sealed.starts_with(SEALED_VALUE_PREFIX));
        assert!(!sealed.contains(value));
        assert_ne!(sealed, seal(&key, value).unwrap());
        verify(&key, &sealed, Some(value.as_bytes())).unwrap();
        assert!(verify(&other, &sealed, None).is_err());
        let mut altered = sealed;
        let ch = altered.pop().unwrap();
        altered.push(if ch == '0' { '1' } else { '0' });
        assert!(verify(&key, &altered, None).is_err());
        assert!(verify(&key, "616263", None).is_err());
        assert!(verify(&key, "kgw.dpapi.v2:00", None).is_err());
        assert!(seal(&key, &"v".repeat(16_385)).is_err());
        verify(&key, &seal(&key, "").unwrap(), Some(b"")).unwrap();
    }

    #[test]
    fn migration_seals_both_tables_repairs_missing_copy_and_is_idempotent() {
        let mut db = scratch();
        let key = scoped_key("one").unwrap();
        let second = scoped_key("two").unwrap();
        assert!(!read_masked(&mut db, "one".into()).unwrap().stored);
        db.execute_batch(
            "INSERT INTO app_settings VALUES ('secure.setting.one', '616263', 1), ('other', 'abcd', 1);
             INSERT INTO user_state VALUES ('secure.setting.one', '616263', 1), ('secure.setting.two', '646566', 1);"
        ).unwrap();
        assert!(read_masked(&mut db, "one".into()).is_err());
        migrate(&mut db).unwrap();
        let envelope = row(&db, "app_settings", &key);
        assert_eq!(envelope, row(&db, "user_state", &key));
        verify(&key, &envelope, Some(b"abc")).unwrap();
        verify(&second, &row(&db, "app_settings", &second), Some(b"def")).unwrap();
        assert_eq!(row(&db, "app_settings", "other"), "abcd");
        let report = read_masked(&mut db, "one".into()).unwrap();
        assert!(report.stored);
        assert_eq!(report.masked_value, "********");
        let body = serde_json::to_string(&report).unwrap();
        for secret in ["abc", "616263", SEALED_VALUE_PREFIX] {
            assert!(!body.contains(secret));
        }
        migrate(&mut db).unwrap();
        assert_eq!(envelope, row(&db, "app_settings", &key));
    }

    #[test]
    fn malformed_values_and_conflicts_are_never_overwritten_or_reported_valid() {
        for invalid in ["7", "XX", "ff", "0a", "kgw.dpapi.v2:00", "626364"] {
            let mut db = scratch();
            let key = scoped_key("one").unwrap();
            db.execute(
                "INSERT INTO app_settings VALUES (?1, '616263', 1)",
                params![&key],
            )
            .unwrap();
            db.execute(
                "INSERT INTO user_state VALUES (?1, ?2, 1)",
                params![&key, invalid],
            )
            .unwrap();
            assert_eq!(migrate(&mut db).unwrap_err(), LEGACY);
            assert_eq!(row(&db, "app_settings", &key), "616263");
            assert_eq!(row(&db, "user_state", &key), invalid);
            assert!(read_masked(&mut db, "one".into()).is_err());
            if invalid != "626364" {
                db.execute("DELETE FROM app_settings", []).unwrap();
                assert!(migrate(&mut db).is_err());
                assert_eq!(row(&db, "user_state", &key), invalid);
            }
        }
    }

    #[test]
    fn native_backup_and_restore_refuse_tampered_or_rebound_secure_pairs() {
        use kaspa_gateway_db::{DatabaseManager, DatabasePaths, backup_restore};
        use std::{
            fs,
            time::{SystemTime, UNIX_EPOCH},
        };
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("kgw-secure-backup-{}-{stamp}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let _cleanup = Cleanup(root.clone());
        let manager = DatabaseManager::new(DatabasePaths::new(&root).unwrap());
        manager.initialize_all().unwrap();
        super::super::register_secure_settings_verifier().unwrap();
        let key = scoped_key("fixture").unwrap();
        let set = |db: &mut Connection, envelope: &str| {
            let tx = db.transaction().unwrap();
            write_pair(&tx, &key, envelope).unwrap();
            tx.commit().unwrap();
        };
        let different_key = seal(&scoped_key("other").unwrap(), "synthetic").unwrap();
        set(&mut manager.open_app_data().unwrap(), &different_key);
        assert!(backup_restore::backup_databases(&root, "kgw-db-backup").is_err());
        let old = seal(&key, "synthetic-old").unwrap();
        set(&mut manager.open_app_data().unwrap(), &old);
        let snapshot = backup_restore::backup_databases(&root, "kgw-db-backup").unwrap();
        let current = seal(&key, "synthetic-current").unwrap();
        set(&mut manager.open_app_data().unwrap(), &current);

        // Even two identical, syntactically valid envelopes must authenticate
        // before a safety snapshot is created or the live database is modified.
        let backup_path = snapshot.join("AppData.duckdb");
        set(
            &mut Connection::open(&backup_path).unwrap(),
            "kgw.dpapi.v1:00",
        );
        assert!(backup_restore::restore_latest(&root).is_err());
        assert_eq!(fs::read_dir(root.join("backups")).unwrap().count(), 1);
        assert_eq!(
            row(&manager.open_app_data().unwrap(), "app_settings", &key),
            current
        );
        set(&mut Connection::open(&backup_path).unwrap(), &old);
        backup_restore::restore_latest(&root).unwrap();
        let restored = manager.open_app_data().unwrap();
        for table in ["app_settings", "user_state"] {
            verify(&key, &row(&restored, table, &key), Some(b"synthetic-old")).unwrap();
        }
    }

    #[test]
    fn failed_mirror_write_rolls_back_first_write() {
        let mut db = scratch();
        let key = scoped_key("one").unwrap();
        let envelope = seal(&key, "synthetic").unwrap();
        db.execute_batch("DROP TABLE user_state").unwrap();
        {
            let tx = db.transaction().unwrap();
            assert!(write_pair(&tx, &key, &envelope).is_err());
        }
        let count: i64 = db
            .query_row("SELECT count(*) FROM app_settings", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }
}
