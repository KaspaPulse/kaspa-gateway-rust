use kaspa_gateway_config::default_user_data_dir;
use kaspa_gateway_db::{DatabaseManager, DatabasePaths, TransactionsRepository};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

static DB_OPERATION_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn lock() -> &'static Mutex<()> {
    DB_OPERATION_LOCK.get_or_init(|| Mutex::new(()))
}

pub fn database_root() -> Result<PathBuf, String> {
    Ok(default_user_data_dir()
        .map_err(|error| error.to_string())?
        .join("databases"))
}

// Repository accessors initialize their own schema. Do not open unrelated
// databases for a read of one repository.
fn repository_manager_for_root(root: &Path) -> Result<DatabaseManager, String> {
    let paths = DatabasePaths::new(root).map_err(|error| error.to_string())?;
    Ok(DatabaseManager::new(paths))
}

fn build_manager_unlocked() -> Result<DatabaseManager, String> {
    let manager = repository_manager_for_root(&database_root()?)?;
    manager
        .initialize_all()
        .map_err(|error| error.to_string())?;

    Ok(manager)
}

/// Preserve the same maintenance/restore operation lock, but initialize only
/// the schema requested by a repository accessor. Call only on a blocking
/// worker when servicing asynchronous UI commands.
pub(crate) fn with_repository_manager<T, F>(target: &str, operation: F) -> Result<T, String>
where
    F: FnOnce(&DatabaseManager) -> Result<T, String>,
{
    let _guard = lock()
        .lock()
        .map_err(|_| format!("{target}: database operation lock is poisoned"))?;
    let manager = repository_manager_for_root(&database_root()?)
        .map_err(|error| format!("{target}: repository manager failed: {error}"))?;
    operation(&manager)
}

pub fn with_database_manager<T, F>(target: &str, operation: F) -> Result<T, String>
where
    F: FnOnce(&DatabaseManager) -> Result<T, String>,
{
    let _guard = lock()
        .lock()
        .map_err(|_| format!("{target}: database operation lock is poisoned"))?;

    let manager = build_manager_unlocked()
        .map_err(|error| format!("{target}: database manager failed: {error}"))?;

    operation(&manager)
}

pub fn transactions_repository_unlocked() -> Result<TransactionsRepository, String> {
    let root = database_root()?;
    let paths = DatabasePaths::new(root).map_err(|error| error.to_string())?;
    let manager = DatabaseManager::new(paths);

    manager
        .transactions_repository()
        .map_err(|error| error.to_string())
}

/// Non-queuing entry for restore: an overlapping request must not become a new restore.
pub fn try_with_database_root<T>(
    target: &str,
    operation: impl FnOnce(&Path) -> Result<T, String>,
) -> Result<T, String> {
    let _guard = lock()
        .try_lock()
        .map_err(|error| format!("{target}: database operation is busy or unavailable: {error}"))?;
    let root = database_root()?;
    operation(&root)
}


#[cfg(test)]
mod repository_scope_tests {
    use super::*;

    fn private_test_root(label: &str) -> PathBuf {
        let base = std::env::temp_dir();
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        base.join(format!("kgw-qa11-rc5-{label}-{}-{nonce}", std::process::id()))
    }

    #[test]
    fn known_names_repository_does_not_initialize_unrelated_databases() {
        let root = private_test_root("names");
        let manager = repository_manager_for_root(&root).expect("repository manager");
        assert!(!root.exists());
        {
            let repo = manager.app_settings_repository().expect("app data");
            assert!(repo.get("top_addresses.known_names.json").unwrap().is_none());
            repo.set("qa11.scope.test", "retained").expect("write fixture");
            assert_eq!(repo.get("qa11.scope.test").unwrap().as_deref(), Some("retained"));
        }
        assert!(manager.paths().app_data.is_file());
        assert!(!manager.paths().addresses.exists());
        assert!(!manager.paths().transactions.exists());
        assert!(!manager.paths().transactions_sqlite.exists());
        std::fs::remove_dir_all(&root).expect("remove private test root");
    }

    #[test]
    fn saved_addresses_repository_does_not_initialize_unrelated_databases() {
        let root = private_test_root("addresses");
        let manager = repository_manager_for_root(&root).expect("repository manager");
        assert!(!root.exists());
        {
            let repo = manager.addresses_repository().expect("addresses");
            assert!(repo.list().expect("read addresses").is_empty());
        }
        assert!(manager.paths().addresses.is_file());
        assert!(!manager.paths().app_data.exists());
        assert!(!manager.paths().transactions.exists());
        assert!(!manager.paths().transactions_sqlite.exists());
        std::fs::remove_dir_all(&root).expect("remove private test root");
    }
}
