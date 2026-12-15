// ============================================================================
// KGW_OWNERSHIP_DB_REPOSITORY_ONLY
// Database layer owns schema, repository APIs, and persistence primitives.
// Forbidden: HTTP API fetch orchestration, Tauri IPC ownership, and frontend/UI behavior.
// ============================================================================

pub mod backup_restore;

use duckdb::{Connection, OptionalExt, params};
use kaspa_gateway_core::KaspaAddress;
use rusqlite as sqlite;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

pub const DATABASE_SCHEMA_VERSION: i64 = 3;
pub const SECURE_SETTING_PREFIX: &str = "secure.setting.";
pub const SEALED_VALUE_PREFIX: &str = "kgw.dpapi.v1:";

fn reserved_setting_key(key: &str) -> bool {
    key.trim().get(..SECURE_SETTING_PREFIX.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(SECURE_SETTING_PREFIX))
}

fn validate_public_key(key: &str) -> Result<()> {
    validate_non_empty("key", key)?;
    if reserved_setting_key(key) {
        return Err(DbError::InvalidRecord("reserved setting key".into()));
    }
    Ok(())
}

#[derive(Debug, Error)]
pub enum DbError {
    #[error("database path is invalid")]
    InvalidPath,

    #[error("invalid record: {0}")]
    InvalidRecord(String),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("duckdb error: {0}")]
    DuckDb(#[from] duckdb::Error),

    #[error("sqlite error: {0}")]
    SQLite(#[from] rusqlite::Error),
}

pub type Result<T> = std::result::Result<T, DbError>;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DatabasePaths {
    pub root: PathBuf,
    pub transactions: PathBuf,
    pub transactions_sqlite: PathBuf,
    pub addresses: PathBuf,
    pub app_data: PathBuf,
}

impl DatabasePaths {
    pub fn new(root: impl AsRef<Path>) -> Result<Self> {
        let root = root.as_ref().to_path_buf();

        if root.as_os_str().is_empty() {
            return Err(DbError::InvalidPath);
        }

        let root_text = root.to_string_lossy();

        if root_text.trim().is_empty()
            || root_text.contains('\0')
            || root_text.contains('"')
            || root_text.contains('\n')
            || root_text.contains('\r')
        {
            return Err(DbError::InvalidPath);
        }

        Ok(Self {
            transactions: root.join("Transactions.duckdb"),
            transactions_sqlite: root.join("Transactions.sqlite"),
            addresses: root.join("Addresses.duckdb"),
            app_data: root.join("AppData.duckdb"),
            root,
        })
    }

    pub fn ensure_root(&self) -> Result<()> {
        fs::create_dir_all(&self.root)?;
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct DatabaseManager {
    paths: DatabasePaths,
}

impl DatabaseManager {
    pub fn new(paths: DatabasePaths) -> Self {
        Self { paths }
    }

    pub fn paths(&self) -> &DatabasePaths {
        &self.paths
    }

    pub fn initialize_all(&self) -> Result<()> {
        self.paths.ensure_root()?;

        let app_data = self.open_app_data()?;
        initialize_app_data_schema(&app_data)?;

        let addresses = self.open_addresses()?;
        initialize_addresses_schema(&addresses)?;

        let transactions = self.open_transactions()?;
        initialize_transactions_schema(&transactions)?;

        Ok(())
    }

    pub fn open_app_data(&self) -> Result<Connection> {
        self.paths.ensure_root()?;
        Ok(Connection::open(&self.paths.app_data)?)
    }

    pub fn open_addresses(&self) -> Result<Connection> {
        self.paths.ensure_root()?;
        Ok(Connection::open(&self.paths.addresses)?)
    }

    pub fn open_transactions(&self) -> Result<Connection> {
        self.paths.ensure_root()?;
        Ok(Connection::open(&self.paths.transactions)?)
    }

    pub fn addresses_repository(&self) -> Result<AddressesRepository> {
        let connection = self.open_addresses()?;
        initialize_addresses_schema(&connection)?;
        Ok(AddressesRepository::new(connection))
    }

    pub fn transactions_repository(&self) -> Result<TransactionsRepository> {
        self.paths.ensure_root()?;
        let connection = sqlite::Connection::open(&self.paths.transactions_sqlite)?;
        initialize_sqlite_transactions_schema(&connection)?;
        Ok(TransactionsRepository::new(connection))
    }

    pub fn app_settings_repository(&self) -> Result<AppSettingsRepository> {
        let connection = self.open_app_data()?;
        initialize_app_data_schema(&connection)?;
        Ok(AppSettingsRepository::new(connection))
    }

    pub fn app_cache_repository(&self) -> Result<AppCacheRepository> {
        let connection = self.open_app_data()?;
        initialize_app_data_schema(&connection)?;
        Ok(AppCacheRepository::new(connection))
    }

    pub fn known_names_repository(&self) -> Result<KnownNamesRepository> {
        let connection = self.open_app_data()?;
        initialize_app_data_schema(&connection)?;
        Ok(KnownNamesRepository::new(connection))
    }

    pub fn compact_all(&self) -> Result<()> {
        for path in [
            &self.paths.app_data,
            &self.paths.addresses,
            &self.paths.transactions,
        ] {
            if path.exists() {
                let connection = Connection::open(path)?;
                connection.execute_batch("VACUUM; CHECKPOINT;")?;
            }
        }

        Ok(())
    }

    pub fn delete_and_reinitialize_database(&self, database: DatabaseKind) -> Result<()> {
        let path = match database {
            DatabaseKind::AppData => &self.paths.app_data,
            DatabaseKind::Addresses => &self.paths.addresses,
            DatabaseKind::Transactions => &self.paths.transactions,
        };

        let wal_path = PathBuf::from(format!("{}.wal", path.display()));

        if path.exists() {
            fs::remove_file(path)?;
        }

        if wal_path.exists() {
            fs::remove_file(wal_path)?;
        }

        match database {
            DatabaseKind::AppData => {
                let connection = self.open_app_data()?;
                initialize_app_data_schema(&connection)?;
            }
            DatabaseKind::Addresses => {
                let connection = self.open_addresses()?;
                initialize_addresses_schema(&connection)?;
            }
            DatabaseKind::Transactions => {
                let connection = self.open_transactions()?;
                initialize_transactions_schema(&connection)?;
            }
        }

        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DatabaseKind {
    AppData,
    Addresses,
    Transactions,
}

pub fn schema_version() -> i64 {
    DATABASE_SCHEMA_VERSION
}

pub fn initialize_app_data_schema(connection: &Connection) -> Result<()> {
    connection.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS schema_migrations(
            version BIGINT PRIMARY KEY,
            name VARCHAR NOT NULL,
            applied_at_ms BIGINT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS app_settings(
            key VARCHAR PRIMARY KEY,
            value VARCHAR NOT NULL,
            updated_at_ms BIGINT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS cache(
            key VARCHAR PRIMARY KEY,
            prices_json VARCHAR,
            value VARCHAR,
            expires_at_ms BIGINT,
            last_updated TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
            updated_at_ms BIGINT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS known_names(
            address VARCHAR PRIMARY KEY,
            name VARCHAR NOT NULL,
            updated_at_ms BIGINT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS user_state(
            key VARCHAR PRIMARY KEY,
            value VARCHAR NOT NULL,
            updated_at_ms BIGINT NOT NULL
        );
        "#,
    )?;

    record_migration(connection, "app_data_schema")?;
    Ok(())
}

pub fn initialize_addresses_schema(connection: &Connection) -> Result<()> {
    connection.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS schema_migrations(
            version BIGINT PRIMARY KEY,
            name VARCHAR NOT NULL,
            applied_at_ms BIGINT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS addresses(
            address VARCHAR PRIMARY KEY,
            name VARCHAR NOT NULL,
            network VARCHAR NOT NULL DEFAULT 'mainnet',
            created_at_ms BIGINT NOT NULL,
            updated_at_ms BIGINT NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_addresses_name ON addresses(name);
        CREATE INDEX IF NOT EXISTS idx_addresses_network ON addresses(network);
        "#,
    )?;

    record_migration(connection, "addresses_schema")?;
    Ok(())
}

fn sqlite_existing_schema_version(connection: &sqlite::Connection) -> Result<Option<i64>> {
    let migration_table_count: i64 = connection.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='schema_migrations'",
        [],
        |row| row.get(0),
    )?;

    if migration_table_count == 0 {
        return Ok(None);
    }

    let version: Option<i64> =
        connection.query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })?;

    Ok(version)
}

fn sqlite_address_relations_have_timestamp(connection: &sqlite::Connection) -> Result<bool> {
    let mut statement = connection.prepare("PRAGMA table_info(address_transactions)")?;
    let columns = statement.query_map([], |row| row.get::<_, String>(1))?;

    for column in columns {
        if column?.eq_ignore_ascii_case("timestamp_ms") {
            return Ok(true);
        }
    }

    Ok(false)
}

fn initialize_sqlite_transaction_search(connection: &sqlite::Connection) -> Result<()> {
    let fts5_enabled: i64 = connection.query_row(
        "SELECT sqlite_compileoption_used('ENABLE_FTS5')",
        [],
        |row| row.get(0),
    )?;

    if fts5_enabled != 1 {
        return Err(DbError::InvalidRecord(
            "bundled SQLite is missing required ENABLE_FTS5 support".to_string(),
        ));
    }

    connection.execute_batch(
        r#"
        CREATE VIRTUAL TABLE IF NOT EXISTS address_transactions_fts USING fts5(
            address UNINDEXED,
            txid UNINDEXED,
            search_text,
            tokenize = 'trigram'
        );

        CREATE TRIGGER IF NOT EXISTS address_transactions_fts_ai
        AFTER INSERT ON address_transactions
        BEGIN
            INSERT INTO address_transactions_fts(rowid, address, txid, search_text)
            VALUES(
                new.rowid,
                new.address,
                new.txid,
                COALESCE(new.txid, '') || ' ' ||
                COALESCE(new.from_address, '') || ' ' ||
                COALESCE(new.to_address, '') || ' ' ||
                COALESCE(new.counterparty, '')
            );
        END;

        CREATE TRIGGER IF NOT EXISTS address_transactions_fts_ad
        AFTER DELETE ON address_transactions
        BEGIN
            DELETE FROM address_transactions_fts WHERE rowid = old.rowid;
        END;

        CREATE TRIGGER IF NOT EXISTS address_transactions_fts_au
        AFTER UPDATE ON address_transactions
        BEGIN
            UPDATE address_transactions_fts
            SET
                address = new.address,
                txid = new.txid,
                search_text =
                    COALESCE(new.txid, '') || ' ' ||
                    COALESCE(new.from_address, '') || ' ' ||
                    COALESCE(new.to_address, '') || ' ' ||
                    COALESCE(new.counterparty, '')
            WHERE rowid = old.rowid;
        END;
        "#,
    )?;

    let relation_count: i64 =
        connection.query_row("SELECT COUNT(*) FROM address_transactions", [], |row| {
            row.get(0)
        })?;
    let search_count: i64 =
        connection.query_row("SELECT COUNT(*) FROM address_transactions_fts", [], |row| {
            row.get(0)
        })?;

    if relation_count != search_count {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute("DELETE FROM address_transactions_fts", [])?;
        transaction.execute(
            r#"
            INSERT INTO address_transactions_fts(rowid, address, txid, search_text)
            SELECT
                rowid,
                address,
                txid,
                COALESCE(txid, '') || ' ' ||
                COALESCE(from_address, '') || ' ' ||
                COALESCE(to_address, '') || ' ' ||
                COALESCE(counterparty, '')
            FROM address_transactions
            "#,
            [],
        )?;
        transaction.commit()?;
    }

    Ok(())
}

fn sqlite_current_transaction_schema_ready(connection: &sqlite::Connection) -> Result<bool> {
    let fts5_enabled: i64 = connection.query_row(
        "SELECT sqlite_compileoption_used('ENABLE_FTS5')",
        [],
        |row| row.get(0),
    )?;
    if fts5_enabled != 1 {
        return Err(DbError::InvalidRecord(
            "bundled SQLite is missing required ENABLE_FTS5 support".to_string(),
        ));
    }

    if !sqlite_address_relations_have_timestamp(connection)? {
        return Ok(false);
    }

    let required_objects: i64 = connection.query_row(
        r#"
        SELECT COUNT(*)
        FROM sqlite_master
        WHERE
            (type = 'table' AND name IN (
                'transactions',
                'address_transactions',
                'address_transactions_fts'
            ))
            OR (type = 'trigger' AND name IN (
                'address_transactions_fts_ai',
                'address_transactions_fts_ad',
                'address_transactions_fts_au'
            ))
            OR (type = 'index' AND name IN (
                'idx_transactions_address_time',
                'idx_transactions_address_type',
                'idx_transactions_address_direction',
                'idx_transactions_address_txid',
                'idx_address_transactions_address',
                'idx_address_transactions_address_txid',
                'idx_address_transactions_address_type',
                'idx_address_transactions_address_direction',
                'idx_address_transactions_address_time',
                'idx_address_transactions_address_counterparty',
                'idx_address_transactions_address_from',
                'idx_address_transactions_address_to'
            ))
        "#,
        [],
        |row| row.get(0),
    )?;

    Ok(required_objects == 18)
}

fn initialize_sqlite_transactions_schema(connection: &sqlite::Connection) -> Result<()> {
    let existing_version = sqlite_existing_schema_version(connection)?;

    if let Some(existing_version) = existing_version
        && existing_version > DATABASE_SCHEMA_VERSION
    {
        return Err(DbError::InvalidRecord(format!(
            "transactions database schema version {existing_version} is newer than supported version {DATABASE_SCHEMA_VERSION}"
        )));
    }

    connection.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA foreign_keys = ON;
         PRAGMA busy_timeout = 5000;",
    )?;

    if existing_version == Some(DATABASE_SCHEMA_VERSION)
        && sqlite_current_transaction_schema_ready(connection)?
    {
        // Performance-only migration for already-current databases. A
        // relation's txid was previously unindexed as the leading column,
        // causing a correlated full scan for EVERY canonical transaction.
        connection.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_address_transactions_txid
             ON address_transactions(txid);",
        )?;
        return Ok(());
    }

    connection.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS schema_migrations(
            version INTEGER PRIMARY KEY,
            name TEXT NOT NULL,
            applied_at_ms INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS transactions(
            txid TEXT PRIMARY KEY,
            address TEXT NOT NULL,
            tx_type TEXT NOT NULL,
            direction TEXT NOT NULL,
            amount_sompi INTEGER NOT NULL,
            from_address TEXT,
            to_address TEXT,
            counterparty TEXT,
            block_height INTEGER,
            timestamp_ms INTEGER NOT NULL,
            raw_json TEXT NOT NULL,
            created_at_ms INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_transactions_address_time
            ON transactions(address, timestamp_ms DESC);

        CREATE INDEX IF NOT EXISTS idx_transactions_address_type
            ON transactions(address, tx_type);

        CREATE INDEX IF NOT EXISTS idx_transactions_address_direction
            ON transactions(address, direction);

        CREATE INDEX IF NOT EXISTS idx_transactions_address_txid
            ON transactions(address, txid);

        CREATE TABLE IF NOT EXISTS address_transactions(
            address TEXT NOT NULL,
            txid TEXT NOT NULL,
            tx_type TEXT NOT NULL,
            direction TEXT NOT NULL,
            amount_sompi INTEGER NOT NULL,
            from_address TEXT,
            to_address TEXT,
            counterparty TEXT,
            created_at_ms INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL,
            PRIMARY KEY(address, txid),
            FOREIGN KEY(txid) REFERENCES transactions(txid) ON DELETE CASCADE
        );

        CREATE INDEX IF NOT EXISTS idx_address_transactions_address
            ON address_transactions(address);

        CREATE INDEX IF NOT EXISTS idx_address_transactions_address_txid
            ON address_transactions(address, txid);

        -- Independent txid leading index is necessary for efficient orphan
        -- canonical cleanup after a scoped Force Fetch replacement.
        CREATE INDEX IF NOT EXISTS idx_address_transactions_txid
            ON address_transactions(txid);

        CREATE INDEX IF NOT EXISTS idx_address_transactions_address_type
            ON address_transactions(address, tx_type);

        CREATE INDEX IF NOT EXISTS idx_address_transactions_address_direction
            ON address_transactions(address, direction);

        "#,
    )?;

    if !sqlite_address_relations_have_timestamp(connection)? {
        connection.execute_batch(
            "ALTER TABLE address_transactions
             ADD COLUMN timestamp_ms INTEGER NOT NULL DEFAULT 0;",
        )?;

        connection.execute(
            r#"
            UPDATE address_transactions
            SET timestamp_ms = COALESCE(
                (SELECT t.timestamp_ms FROM transactions t WHERE t.txid = address_transactions.txid),
                0
            )
            "#,
            [],
        )?;
    }

    connection.execute_batch(
        r#"
        CREATE INDEX IF NOT EXISTS idx_address_transactions_address_time
            ON address_transactions(address, timestamp_ms DESC, txid);

        CREATE INDEX IF NOT EXISTS idx_address_transactions_address_counterparty
            ON address_transactions(address, counterparty);

        CREATE INDEX IF NOT EXISTS idx_address_transactions_address_from
            ON address_transactions(address, from_address);

        CREATE INDEX IF NOT EXISTS idx_address_transactions_address_to
            ON address_transactions(address, to_address);
        "#,
    )?;

    connection.execute(
        r#"
        INSERT OR IGNORE INTO address_transactions(
            address, txid, tx_type, direction, amount_sompi,
            from_address, to_address, counterparty, created_at_ms, updated_at_ms,
            timestamp_ms
        )
        SELECT
            address, txid, tx_type, direction, amount_sompi,
            from_address, to_address, counterparty, created_at_ms, updated_at_ms,
            timestamp_ms
        FROM transactions
        "#,
        [],
    )?;

    initialize_sqlite_transaction_search(connection)?;

    connection.execute(
        r#"
        INSERT INTO schema_migrations(version, name, applied_at_ms)
        VALUES (?1, ?2, ?3)
        ON CONFLICT(version) DO UPDATE SET
            name = excluded.name,
            applied_at_ms = excluded.applied_at_ms
        "#,
        rusqlite::params![
            DATABASE_SCHEMA_VERSION,
            "transactions_sqlite_schema_v3_address_search_index",
            now_ms()
        ],
    )?;

    Ok(())
}
pub fn initialize_transactions_schema(connection: &Connection) -> Result<()> {
    connection.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS schema_migrations(
            version BIGINT PRIMARY KEY,
            name VARCHAR NOT NULL,
            applied_at_ms BIGINT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS transactions(
            txid VARCHAR PRIMARY KEY,
            address VARCHAR NOT NULL,
            tx_type VARCHAR NOT NULL,
            direction VARCHAR NOT NULL,
            amount_sompi BIGINT NOT NULL,
            from_address VARCHAR,
            to_address VARCHAR,
            counterparty VARCHAR,
            block_height BIGINT,
            timestamp_ms BIGINT NOT NULL,
            raw_json VARCHAR,
            created_at_ms BIGINT NOT NULL,
            updated_at_ms BIGINT NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_transactions_address ON transactions(address);
        CREATE INDEX IF NOT EXISTS idx_transactions_address_timestamp ON transactions(address, timestamp_ms);
        CREATE INDEX IF NOT EXISTS idx_transactions_direction ON transactions(direction);
        CREATE INDEX IF NOT EXISTS idx_transactions_type ON transactions(tx_type);
        "#,
    )?;

    record_migration(connection, "transactions_schema")?;
    Ok(())
}

pub fn initialize_addr_schema(connection: &Connection) -> Result<()> {
    initialize_addresses_schema(connection)
}

pub fn initialize_tx_schema(connection: &Connection) -> Result<()> {
    initialize_transactions_schema(connection)
}

fn record_migration(connection: &Connection, name: &str) -> Result<()> {
    connection.execute(
        r#"
        INSERT OR REPLACE INTO schema_migrations(version, name, applied_at_ms)
        VALUES (?1, ?2, ?3)
        "#,
        params![DATABASE_SCHEMA_VERSION, name, now_ms()],
    )?;

    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AddressRecord {
    pub address: String,
    pub name: String,
    pub network: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl AddressRecord {
    pub fn new(
        address: impl Into<String>,
        name: impl Into<String>,
        network: impl Into<String>,
    ) -> Result<Self> {
        let address = address.into().trim().to_string();
        let name = name.into().trim().to_string();
        let network = network.into().trim().to_ascii_lowercase();

        validate_non_empty("address", &address)?;
        validate_optional_text("name", &name)?;
        validate_network(&network)?;

        let parsed = KaspaAddress::parse(&address).map_err(|_| {
            DbError::InvalidRecord("address must be a valid Kaspa address".to_string())
        })?;
        let address_network = parsed.network().to_string();
        if address_network != network {
            return Err(DbError::InvalidRecord(format!(
                "address network {address_network} does not match record network {network}"
            )));
        }

        let now = now_ms();

        Ok(Self {
            address: parsed.into_string(),
            name,
            network,
            created_at_ms: now,
            updated_at_ms: now,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TransactionRecord {
    pub txid: String,
    pub address: String,
    pub tx_type: String,
    pub direction: String,
    pub amount_sompi: i64,
    pub from_address: Option<String>,
    pub to_address: Option<String>,
    pub counterparty: Option<String>,
    pub block_height: Option<i64>,
    pub timestamp_ms: i64,
    pub raw_json: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl TransactionRecord {
    pub fn new(
        txid: impl Into<String>,
        address: impl Into<String>,
        tx_type: impl Into<String>,
        direction: impl Into<String>,
        amount_sompi: i64,
    ) -> Result<Self> {
        let txid = txid.into().trim().to_string();
        let address = address.into().trim().to_string();
        let tx_type = normalize_tx_type(&tx_type.into());
        let direction = normalize_direction(&direction.into());

        validate_non_empty("txid", &txid)?;

        if !is_kaspa_address_like(&address) {
            return Err(DbError::InvalidRecord(
                "transaction address must be a Kaspa address".to_string(),
            ));
        }

        if amount_sompi < 0 {
            return Err(DbError::InvalidRecord(
                "amount_sompi must be non-negative".to_string(),
            ));
        }

        if !matches!(tx_type.as_str(), "transfer" | "coinbase" | "unknown") {
            return Err(DbError::InvalidRecord(format!(
                "unsupported tx_type: {tx_type}"
            )));
        }

        if !matches!(
            direction.as_str(),
            "incoming" | "outgoing" | "self" | "unknown"
        ) {
            return Err(DbError::InvalidRecord(format!(
                "unsupported direction: {direction}"
            )));
        }

        let now = now_ms();

        Ok(Self {
            txid,
            address,
            tx_type,
            direction,
            amount_sompi,
            from_address: None,
            to_address: None,
            counterparty: None,
            block_height: None,
            timestamp_ms: now,
            raw_json: None,
            created_at_ms: now,
            updated_at_ms: now,
        })
    }

    pub fn with_counterparty(mut self, counterparty: impl Into<String>) -> Self {
        let value = counterparty.into().trim().to_string();

        if !value.is_empty() {
            self.counterparty = Some(value);
        }

        self
    }

    pub fn with_parties(
        mut self,
        from_address: Option<String>,
        to_address: Option<String>,
    ) -> Self {
        self.from_address = from_address;
        self.to_address = to_address;
        self
    }

    pub fn with_block_height(mut self, block_height: i64) -> Self {
        if block_height >= 0 {
            self.block_height = Some(block_height);
        }

        self
    }

    pub fn with_timestamp_ms(mut self, timestamp_ms: i64) -> Self {
        if timestamp_ms >= 0 {
            self.timestamp_ms = timestamp_ms;
        }

        self
    }

    pub fn amount_kas(&self) -> f64 {
        self.amount_sompi as f64 / 100_000_000.0
    }
}

#[derive(Debug)]
pub struct AddressesRepository {
    connection: Connection,
}

impl AddressesRepository {
    pub fn new(connection: Connection) -> Self {
        Self { connection }
    }

    pub fn upsert(&self, record: &AddressRecord) -> Result<()> {
        validate_non_empty("address", &record.address)?;
        validate_optional_text("name", &record.name)?;
        validate_network(&record.network)?;

        let existing_created_at = self
            .connection
            .query_row(
                "SELECT created_at_ms FROM addresses WHERE address = ?1",
                params![record.address],
                |row| row.get::<_, i64>(0),
            )
            .optional()?
            .unwrap_or(record.created_at_ms);

        self.connection.execute(
            r#"
            INSERT INTO addresses(address, name, network, created_at_ms, updated_at_ms)
            VALUES (?1, ?2, ?3, ?4, ?5)
            ON CONFLICT(address) DO UPDATE SET
                name = excluded.name,
                network = excluded.network,
                updated_at_ms = excluded.updated_at_ms
            "#,
            params![
                record.address,
                record.name,
                record.network,
                existing_created_at,
                now_ms()
            ],
        )?;

        Ok(())
    }

    pub fn get(&self, address: &str) -> Result<Option<AddressRecord>> {
        validate_non_empty("address", address)?;

        self.connection
            .query_row(
                r#"
                SELECT address, name, network, created_at_ms, updated_at_ms
                FROM addresses
                WHERE address = ?1
                "#,
                params![address],
                address_record_from_row,
            )
            .optional()
            .map_err(DbError::from)
    }

    pub fn list(&self) -> Result<Vec<AddressRecord>> {
        let mut statement = self.connection.prepare(
            r#"
            SELECT address, name, network, created_at_ms, updated_at_ms
            FROM addresses
            ORDER BY name ASC, address ASC
            "#,
        )?;

        let rows = statement.query_map([], address_record_from_row)?;

        let mut records = Vec::new();

        for row in rows {
            records.push(row?);
        }

        Ok(records)
    }

    pub fn delete(&self, address: &str) -> Result<bool> {
        validate_non_empty("address", address)?;

        let affected = self
            .connection
            .execute("DELETE FROM addresses WHERE address = ?1", params![address])?;

        Ok(affected > 0)
    }

    pub fn count(&self) -> Result<i64> {
        self.connection
            .query_row("SELECT COUNT(*) FROM addresses", [], |row| row.get(0))
            .map_err(DbError::from)
    }
}

#[derive(Debug, Clone)]
pub struct TransactionDaySummaryRecord {
    pub day: String,
    pub count: usize,
    pub incoming_sompi: i64,
    pub outgoing_sompi: i64,
}
pub struct TransactionsRepository {
    connection: sqlite::Connection,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TransactionSearch {
    ExactTxid(String),
    TxidPrefix(String),
    ExactAddress(String),
    Substring(String),
}

fn classify_transaction_search(search: Option<&str>) -> Option<TransactionSearch> {
    let trimmed = search?.trim();

    if trimmed.is_empty() {
        return None;
    }

    let is_hex = trimmed.bytes().all(|byte| byte.is_ascii_hexdigit());

    if trimmed.len() == 64 && is_hex {
        return Some(TransactionSearch::ExactTxid(trimmed.to_ascii_lowercase()));
    }

    if (8..64).contains(&trimmed.len()) && is_hex {
        return Some(TransactionSearch::TxidPrefix(trimmed.to_ascii_lowercase()));
    }

    if (trimmed.starts_with("kaspa:") || trimmed.starts_with("kaspatest:"))
        && !trimmed.contains(char::is_whitespace)
    {
        return Some(TransactionSearch::ExactAddress(trimmed.to_string()));
    }

    Some(TransactionSearch::Substring(trimmed.to_string()))
}

fn escape_like_literal(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());

    for character in value.chars() {
        match character {
            '\\' | '%' | '_' => {
                escaped.push('\\');
                escaped.push(character);
            }
            _ => escaped.push(character),
        }
    }

    escaped
}

fn fts5_literal_phrase(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}

fn append_transaction_search_filter(
    query: &mut String,
    params: &mut Vec<Box<dyn rusqlite::ToSql>>,
    address: &str,
    search: Option<&str>,
    broad_match: bool,
) {
    match classify_transaction_search(search) {
        None => {}
        Some(TransactionSearch::ExactTxid(txid)) => {
            query.push_str(" AND r.txid = ?");
            params.push(Box::new(txid));
        }
        Some(TransactionSearch::TxidPrefix(prefix)) => {
            query.push_str(" AND r.txid GLOB ?");
            params.push(Box::new(format!("{prefix}*")));
        }
        Some(TransactionSearch::ExactAddress(address)) => {
            query.push_str(" AND (r.counterparty = ? OR r.from_address = ? OR r.to_address = ?)");
            params.push(Box::new(address.clone()));
            params.push(Box::new(address.clone()));
            params.push(Box::new(address));
        }
        Some(TransactionSearch::Substring(value)) => {
            params.push(Box::new(address.to_string()));

            if value.chars().count() >= 3 {
                // Rare phrases benefit from materializing a small FTS result;
                // broad phrases must follow the indexed newest-first page
                // and probe FTS per row, instead of allocating a huge IN set.
                if broad_match {
                    query.push_str(
                        " AND EXISTS (
                            SELECT 1 FROM address_transactions_fts
                            WHERE address_transactions_fts.rowid = r.rowid
                              AND address = ? AND address_transactions_fts MATCH ?
                        )",
                    );
                } else {
                    query.push_str(
                        " AND r.rowid IN (
                            SELECT rowid FROM address_transactions_fts
                            WHERE address = ? AND address_transactions_fts MATCH ?
                        )",
                    );
                }
                params.push(Box::new(fts5_literal_phrase(&value)));
            } else {
                query.push_str(
                    " AND r.rowid IN (
                        SELECT rowid
                        FROM address_transactions_fts
                        WHERE address = ? AND search_text LIKE ? ESCAPE '\\'
                    )",
                );
                params.push(Box::new(format!("%{}%", escape_like_literal(&value))));
            }
        }
    }
}

impl TransactionsRepository {
    pub fn new(connection: sqlite::Connection) -> Self {
        Self { connection }
    }

    fn has_broad_fts_match(&self, address: &str, search: Option<&str>) -> Result<bool> {
        use sqlite::OptionalExtension as _;
        let Some(TransactionSearch::Substring(value)) = classify_transaction_search(search) else {
            return Ok(false);
        };
        if value.chars().count() < 3 {
            return Ok(false);
        }

        // Bound FTS sampling to 10,000 candidate rows. This detects common
        // phrases without scanning the full history or COUNT(*) over FTS.
        // Rare/nonexistent terms retain the indexed FTS rowid-list plan.
        let broad = self
            .connection
            .query_row(
                "SELECT 1 FROM address_transactions_fts
             WHERE address = ?1 AND address_transactions_fts MATCH ?2
             LIMIT 1 OFFSET 9999",
                rusqlite::params![address, fts5_literal_phrase(&value)],
                |row| row.get::<_, i64>(0),
            )
            .optional()?;
        Ok(broad.is_some())
    }

    pub fn upsert(&self, record: &TransactionRecord) -> Result<()> {
        self.upsert_many(std::slice::from_ref(record)).map(|_| ())
    }

    pub fn list_for_address(&self, address: &str, limit: usize) -> Result<Vec<TransactionRecord>> {
        validate_non_empty("address", address)?;

        let limit = limit.try_into().unwrap_or(500).max(1);

        let mut statement = self.connection.prepare(
            r#"
            SELECT
                t.txid, r.address, r.tx_type, r.direction, r.amount_sompi,
                r.from_address, r.to_address, r.counterparty, t.block_height,
                t.timestamp_ms, t.raw_json, r.created_at_ms, r.updated_at_ms
            FROM address_transactions r INDEXED BY idx_address_transactions_address_time
            JOIN transactions t ON t.txid = r.txid
            WHERE r.address = ?1
            ORDER BY r.timestamp_ms DESC
            LIMIT ?2
            "#,
        )?;

        let rows = statement.query_map(
            rusqlite::params![address, limit],
            sqlite_transaction_record_from_row,
        )?;

        let mut records = Vec::new();

        for row in rows {
            records.push(row?);
        }

        Ok(records)
    }

    pub fn count_for_address(&self, address: &str) -> Result<i64> {
        validate_non_empty("address", address)?;

        self.connection
            .query_row(
                "SELECT COUNT(*) FROM address_transactions WHERE address = ?1",
                rusqlite::params![address],
                |row| row.get(0),
            )
            .map_err(DbError::from)
    }

    pub fn total_count(&self) -> Result<i64> {
        self.connection
            .query_row("SELECT COUNT(*) FROM transactions", [], |row| row.get(0))
            .map_err(DbError::from)
    }

    pub fn upsert_many(&self, records: &[TransactionRecord]) -> Result<usize> {
        let started = std::time::Instant::now();

        if records.is_empty() {
            return Ok(0);
        }

        for record in records {
            validate_non_empty("txid", &record.txid)?;
            validate_non_empty("address", &record.address)?;

            if record.amount_sompi < 0 {
                return Err(DbError::InvalidRecord(
                    "amount_sompi must be non-negative".to_string(),
                ));
            }
        }

        // One API page is one SQLite transaction. A failure cannot leave a
        // partially written page or a canonical tx without its address relation.
        // Page writes use their own SQLite transaction for normal Fetch.
        // In Force Fetch, an outer SAVEPOINT already owns the atomic delete +
        // complete rebuild: avoid a nested BEGIN while preserving rollback.
        let transaction = if self.connection.is_autocommit() {
            Some(self.connection.unchecked_transaction()?)
        } else {
            None
        };
        let connection = transaction.as_deref().unwrap_or(&self.connection);

        {
            let mut canonical = connection.prepare(
                r#"
                INSERT INTO transactions(
                    txid, address, tx_type, direction, amount_sompi,
                    from_address, to_address, counterparty, block_height,
                    timestamp_ms, raw_json, created_at_ms, updated_at_ms
                )
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
                ON CONFLICT(txid) DO UPDATE SET
                    block_height = excluded.block_height,
                    timestamp_ms = excluded.timestamp_ms,
                    raw_json = excluded.raw_json,
                    updated_at_ms = excluded.updated_at_ms
                "#,
            )?;

            let mut relation = connection.prepare(
                r#"
                INSERT INTO address_transactions(
                    address, txid, tx_type, direction, amount_sompi,
                    from_address, to_address, counterparty, created_at_ms, updated_at_ms,
                    timestamp_ms
                )
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                ON CONFLICT(address, txid) DO UPDATE SET
                    tx_type = excluded.tx_type,
                    direction = excluded.direction,
                    amount_sompi = excluded.amount_sompi,
                    from_address = excluded.from_address,
                    to_address = excluded.to_address,
                    counterparty = excluded.counterparty,
                    updated_at_ms = excluded.updated_at_ms,
                    timestamp_ms = excluded.timestamp_ms
                "#,
            )?;

            for record in records {
                canonical.execute(rusqlite::params![
                    &record.txid,
                    &record.address,
                    &record.tx_type,
                    &record.direction,
                    record.amount_sompi,
                    &record.from_address,
                    &record.to_address,
                    &record.counterparty,
                    &record.block_height,
                    record.timestamp_ms,
                    &record.raw_json,
                    record.created_at_ms,
                    record.updated_at_ms,
                ])?;

                relation.execute(rusqlite::params![
                    &record.address,
                    &record.txid,
                    &record.tx_type,
                    &record.direction,
                    record.amount_sompi,
                    &record.from_address,
                    &record.to_address,
                    &record.counterparty,
                    record.created_at_ms,
                    record.updated_at_ms,
                    record.timestamp_ms,
                ])?;
            }
        }

        if let Some(transaction) = transaction {
            transaction.commit()?;
        }

        eprintln!(
            "[KGW][transactions][SQLITE-WRITER] upsert_many committed records={} elapsed_ms={}",
            records.len(),
            started.elapsed().as_millis()
        );

        Ok(records.len())
    }

    /// No costly deletion before Force Fetch's first API page. Only one Fetch
    /// worker/writer is used, as for ordinary Fetch. A SAVEPOINT provides
    /// rollback on API error, cancellation, or process crash.
    ///
    /// The tiny TEMP seen-id set lets the final commit delete ONLY stale
    /// transactions. The existing trusted history is never erased merely
    /// because an upstream provider is slow or unavailable.
    pub fn begin_force_revalidate_scope(
        &self,
        address: &str,
        start_ms: i64,
        end_ms: i64,
    ) -> Result<i64> {
        validate_non_empty("address", address)?;
        if start_ms > end_ms {
            return Err(DbError::InvalidRecord(
                "invalid force date scope".to_string(),
            ));
        }
        if !self.connection.is_autocommit() {
            return Err(DbError::InvalidRecord(
                "force revalidate requires an unowned database transaction".to_string(),
            ));
        }
        self.connection
            .execute_batch("SAVEPOINT kgw_force_rebuild")?;
        let result = (|| -> Result<i64> {
            self.connection.execute_batch(
                "CREATE TEMP TABLE IF NOT EXISTS kgw_force_seen (
                    address TEXT NOT NULL,
                    txid TEXT NOT NULL,
                    PRIMARY KEY(address, txid)
                ) WITHOUT ROWID",
            )?;
            self.connection.execute(
                "DELETE FROM temp.kgw_force_seen WHERE address=?1",
                rusqlite::params![address],
            )?;
            let count = self.connection.query_row(
                "SELECT COUNT(*) FROM address_transactions WHERE address=?1
                 AND timestamp_ms>=?2 AND timestamp_ms<=?3",
                rusqlite::params![address, start_ms, end_ms],
                |row| row.get::<_, i64>(0),
            )?;
            Ok(count)
        })();
        if result.is_err() {
            let _ = self.rollback_force_rebuild_scope();
        }
        result
    }

    /// Mark exactly the accepted records written by the shared Fetch writer.
    /// This must occur before each page_stored UI event. A failure aborts
    /// the enclosing savepoint and cannot partially update the owner's DB.
    pub fn mark_force_revalidate_seen_many(
        &self,
        address: &str,
        records: &[TransactionRecord],
    ) -> Result<()> {
        if self.connection.is_autocommit() {
            return Err(DbError::InvalidRecord(
                "force mark outside savepoint".to_string(),
            ));
        }
        let mut statement = self
            .connection
            .prepare("INSERT OR IGNORE INTO temp.kgw_force_seen(address, txid) VALUES (?1, ?2)")?;
        for record in records {
            if record.address != address {
                return Err(DbError::InvalidRecord(
                    "force page address mismatch".to_string(),
                ));
            }
            statement.execute(rusqlite::params![address, &record.txid])?;
        }
        Ok(())
    }

    pub fn force_revalidate_seen_count(&self, address: &str) -> Result<i64> {
        validate_non_empty("address", address)?;
        let count: i64 = self.connection.query_row(
            "SELECT COUNT(*) FROM temp.kgw_force_seen WHERE address=?1",
            rusqlite::params![address],
            |row| row.get(0),
        )?;
        Ok(count)
    }

    /// Commit the exact fetched scope, removing stale rows only at the end.
    /// Never delete a record belonging to another address or date interval.
    /// A failure before RELEASE rolls all changes back, including page writes.
    pub fn complete_force_revalidate_scope(
        &self,
        address: &str,
        start_ms: i64,
        end_ms: i64,
    ) -> Result<i64> {
        validate_non_empty("address", address)?;
        if start_ms > end_ms || self.connection.is_autocommit() {
            return Err(DbError::InvalidRecord(
                "force finalize guard failed".to_string(),
            ));
        }
        let deleted = self.connection.execute(
            "DELETE FROM address_transactions
             WHERE address=?1 AND timestamp_ms>=?2 AND timestamp_ms<=?3
             AND NOT EXISTS (
                 SELECT 1 FROM temp.kgw_force_seen AS s
                 WHERE s.address=address_transactions.address
                   AND s.txid=address_transactions.txid
             )",
            rusqlite::params![address, start_ms, end_ms],
        )?;
        self.connection.execute(
            "DELETE FROM transactions WHERE NOT EXISTS
             (SELECT 1 FROM address_transactions r INDEXED BY idx_address_transactions_txid
              WHERE r.txid=transactions.txid)",
            [],
        )?;
        self.connection.execute(
            "DELETE FROM temp.kgw_force_seen WHERE address=?1",
            rusqlite::params![address],
        )?;
        self.connection
            .execute_batch("RELEASE SAVEPOINT kgw_force_rebuild")?;
        Ok(i64::try_from(deleted).unwrap_or(i64::MAX))
    }

    /// Force Fetch begins with actual scoped deletion, inside ONE SQLite
    /// savepoint. Pages can be written progressively, but neither deletion
    /// nor the pages become durable until the full external scan succeeds.
    /// A crash rolls the SAVEPOINT back automatically on SQLite connection
    /// close. No other address or out-of-window relation is deleted.
    pub fn begin_force_rebuild_scope(
        &self,
        address: &str,
        start_ms: i64,
        end_ms: i64,
    ) -> Result<i64> {
        validate_non_empty("address", address)?;
        if start_ms > end_ms {
            return Err(DbError::InvalidRecord(
                "force rebuild start must be <= end".to_string(),
            ));
        }
        if !self.connection.is_autocommit() {
            return Err(DbError::InvalidRecord(
                "force rebuild cannot start inside another SQL transaction".to_string(),
            ));
        }
        self.connection
            .execute_batch("SAVEPOINT kgw_force_rebuild")?;
        let result = (|| -> Result<i64> {
            let deleted = self.connection.execute(
                "DELETE FROM address_transactions
                 WHERE address = ?1 AND timestamp_ms >= ?2 AND timestamp_ms <= ?3",
                rusqlite::params![address, start_ms, end_ms],
            )?;
            self.connection.execute(
                "DELETE FROM transactions WHERE NOT EXISTS
                  (SELECT 1 FROM address_transactions r INDEXED BY idx_address_transactions_txid WHERE r.txid = transactions.txid)",
                [],
            )?;
            Ok(i64::try_from(deleted).unwrap_or(i64::MAX))
        })();
        if result.is_err() {
            let _ = self.rollback_force_rebuild_scope();
        }
        result
    }

    pub fn complete_force_rebuild_scope(&self) -> Result<()> {
        self.connection
            .execute_batch("RELEASE SAVEPOINT kgw_force_rebuild")?;
        Ok(())
    }

    pub fn rollback_force_rebuild_scope(&self) -> Result<()> {
        self.connection.execute_batch(
            "ROLLBACK TO SAVEPOINT kgw_force_rebuild;
             RELEASE SAVEPOINT kgw_force_rebuild;",
        )?;
        Ok(())
    }

    fn ensure_force_refresh_stage(&self) -> Result<()> {
        self.connection.execute_batch(
            r#"
            CREATE TEMP TABLE IF NOT EXISTS kgw_force_refresh_stage(
                address TEXT NOT NULL,
                txid TEXT NOT NULL,
                tx_type TEXT NOT NULL,
                direction TEXT NOT NULL,
                amount_sompi INTEGER NOT NULL,
                from_address TEXT,
                to_address TEXT,
                counterparty TEXT,
                block_height INTEGER,
                timestamp_ms INTEGER NOT NULL,
                raw_json TEXT,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                PRIMARY KEY(address, txid)
            );
            "#,
        )?;
        Ok(())
    }

    pub fn begin_force_refresh_stage(&self, address: &str) -> Result<()> {
        validate_non_empty("address", address)?;
        self.ensure_force_refresh_stage()?;
        self.connection.execute(
            "DELETE FROM temp.kgw_force_refresh_stage WHERE address = ?1",
            rusqlite::params![address],
        )?;
        Ok(())
    }

    pub fn stage_force_refresh_many(&self, records: &[TransactionRecord]) -> Result<usize> {
        if records.is_empty() {
            return Ok(0);
        }

        for record in records {
            validate_non_empty("txid", &record.txid)?;
            validate_non_empty("address", &record.address)?;

            if record.amount_sompi < 0 {
                return Err(DbError::InvalidRecord(
                    "amount_sompi must be non-negative".to_string(),
                ));
            }
        }

        self.ensure_force_refresh_stage()?;
        let transaction = self.connection.unchecked_transaction()?;

        {
            let mut statement = transaction.prepare(
                r#"
                INSERT INTO temp.kgw_force_refresh_stage(
                    address, txid, tx_type, direction, amount_sompi,
                    from_address, to_address, counterparty, block_height,
                    timestamp_ms, raw_json, created_at_ms, updated_at_ms
                )
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
                ON CONFLICT(address, txid) DO UPDATE SET
                    tx_type = excluded.tx_type,
                    direction = excluded.direction,
                    amount_sompi = excluded.amount_sompi,
                    from_address = excluded.from_address,
                    to_address = excluded.to_address,
                    counterparty = excluded.counterparty,
                    block_height = excluded.block_height,
                    timestamp_ms = excluded.timestamp_ms,
                    raw_json = excluded.raw_json,
                    updated_at_ms = excluded.updated_at_ms
                "#,
            )?;

            for record in records {
                statement.execute(rusqlite::params![
                    &record.address,
                    &record.txid,
                    &record.tx_type,
                    &record.direction,
                    record.amount_sompi,
                    &record.from_address,
                    &record.to_address,
                    &record.counterparty,
                    &record.block_height,
                    record.timestamp_ms,
                    &record.raw_json,
                    record.created_at_ms,
                    record.updated_at_ms,
                ])?;
            }
        }

        transaction.commit()?;
        Ok(records.len())
    }

    pub fn force_refresh_staged_count(&self, address: &str) -> Result<usize> {
        validate_non_empty("address", address)?;
        self.ensure_force_refresh_stage()?;
        let count: i64 = self.connection.query_row(
            "SELECT COUNT(*) FROM temp.kgw_force_refresh_stage WHERE address = ?1",
            rusqlite::params![address],
            |row| row.get(0),
        )?;
        Ok(usize::try_from(count.max(0)).unwrap_or(usize::MAX))
    }

    pub fn discard_force_refresh_stage(&self, address: &str) -> Result<()> {
        validate_non_empty("address", address)?;
        self.ensure_force_refresh_stage()?;
        self.connection.execute(
            "DELETE FROM temp.kgw_force_refresh_stage WHERE address = ?1",
            rusqlite::params![address],
        )?;
        Ok(())
    }

    pub fn promote_force_refresh(&self, address: &str) -> Result<usize> {
        self.promote_force_refresh_scoped(address, None, None)
    }

    /// Atomically replace only the fetched time window. Rows outside that
    /// window are never deleted, even when force-fetch encounters an error.
    pub fn promote_force_refresh_scoped(
        &self,
        address: &str,
        start_ms: Option<i64>,
        end_ms: Option<i64>,
    ) -> Result<usize> {
        validate_non_empty("address", address)?;
        if let (Some(start), Some(end)) = (start_ms, end_ms)
            && start > end
        {
            return Err(DbError::InvalidRecord(
                "force refresh start must not exceed end".to_string(),
            ));
        }
        self.ensure_force_refresh_stage()?;

        let transaction = self.connection.unchecked_transaction()?;
        let staged: i64 = transaction.query_row(
            "SELECT COUNT(*) FROM temp.kgw_force_refresh_stage WHERE address = ?1",
            rusqlite::params![address],
            |row| row.get(0),
        )?;
        let out_of_scope: i64 = transaction.query_row(
            "SELECT COUNT(*) FROM temp.kgw_force_refresh_stage WHERE address = ?1 AND ((?2 IS NOT NULL AND timestamp_ms < ?2) OR (?3 IS NOT NULL AND timestamp_ms > ?3))",
            rusqlite::params![address, start_ms, end_ms],
            |row| row.get(0),
        )?;
        if out_of_scope != 0 {
            return Err(DbError::InvalidRecord(
                "force refresh staging included records outside selected date interval".to_string(),
            ));
        }

        transaction.execute(
            r#"
            INSERT INTO transactions(
                txid, address, tx_type, direction, amount_sompi,
                from_address, to_address, counterparty, block_height,
                timestamp_ms, raw_json, created_at_ms, updated_at_ms
            )
            SELECT
                txid, address, tx_type, direction, amount_sompi,
                from_address, to_address, counterparty, block_height,
                timestamp_ms, raw_json, created_at_ms, updated_at_ms
            FROM temp.kgw_force_refresh_stage
            WHERE address = ?1
            ON CONFLICT(txid) DO UPDATE SET
                block_height = excluded.block_height,
                timestamp_ms = excluded.timestamp_ms,
                raw_json = excluded.raw_json,
                updated_at_ms = excluded.updated_at_ms
            "#,
            rusqlite::params![address],
        )?;

        transaction.execute(
            "DELETE FROM address_transactions WHERE address = ?1 AND (?2 IS NULL OR timestamp_ms >= ?2) AND (?3 IS NULL OR timestamp_ms <= ?3)",
            rusqlite::params![address, start_ms, end_ms],
        )?;

        transaction.execute(
            r#"
            INSERT INTO address_transactions(
                address, txid, tx_type, direction, amount_sompi,
                from_address, to_address, counterparty, created_at_ms, updated_at_ms,
                timestamp_ms
            )
            SELECT
                address, txid, tx_type, direction, amount_sompi,
                from_address, to_address, counterparty, created_at_ms, updated_at_ms,
                timestamp_ms
            FROM temp.kgw_force_refresh_stage
            WHERE address = ?1
            ON CONFLICT(address, txid) DO UPDATE SET
                tx_type = excluded.tx_type,
                direction = excluded.direction,
                amount_sompi = excluded.amount_sompi,
                from_address = excluded.from_address,
                to_address = excluded.to_address,
                counterparty = excluded.counterparty,
                updated_at_ms = excluded.updated_at_ms,
                timestamp_ms = excluded.timestamp_ms
            "#,
            rusqlite::params![address],
        )?;

        transaction.execute(
            r#"
            DELETE FROM transactions
            WHERE NOT EXISTS (
                SELECT 1
                FROM address_transactions r INDEXED BY idx_address_transactions_txid
                WHERE r.txid = transactions.txid
            )
            "#,
            [],
        )?;

        transaction.execute(
            "DELETE FROM temp.kgw_force_refresh_stage WHERE address = ?1",
            rusqlite::params![address],
        )?;

        transaction.commit()?;
        Ok(usize::try_from(staged.max(0)).unwrap_or(usize::MAX))
    }

    pub fn existing_txids_for_address(&self, address: &str) -> Result<Vec<String>> {
        validate_non_empty("address", address)?;

        let mut statement = self
            .connection
            .prepare("SELECT txid FROM address_transactions WHERE address = ?1")?;

        let rows =
            statement.query_map(rusqlite::params![address], |row| row.get::<_, String>(0))?;

        let mut txids = Vec::new();

        for row in rows {
            txids.push(row?);
        }

        Ok(txids)
    }

    pub fn existing_txids_for_candidates(
        &self,
        address: &str,
        candidates: &[String],
    ) -> Result<Vec<String>> {
        validate_non_empty("address", address)?;

        if candidates.is_empty() {
            return Ok(Vec::new());
        }

        let mut found = Vec::new();

        for chunk in candidates.chunks(500) {
            let placeholders = std::iter::repeat_n("?", chunk.len())
                .collect::<Vec<_>>()
                .join(",");

            let query = format!(
                "SELECT txid FROM address_transactions INDEXED BY idx_address_transactions_address_txid WHERE address = ? AND txid IN ({})",
                placeholders
            );

            let mut params: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(chunk.len() + 1);
            params.push(&address);

            for txid in chunk {
                params.push(txid);
            }

            let mut statement = self.connection.prepare(&query)?;
            let rows = statement.query_map(params.as_slice(), |row| row.get::<_, String>(0))?;

            for row in rows {
                found.push(row?);
            }
        }

        Ok(found)
    }
    pub fn delete_for_address(&self, address: &str) -> Result<i64> {
        validate_non_empty("address", address)?;

        let transaction = self.connection.unchecked_transaction()?;
        let affected = transaction.execute(
            "DELETE FROM address_transactions WHERE address = ?1",
            rusqlite::params![address],
        )?;

        transaction.execute(
            r#"
            DELETE FROM transactions
            WHERE NOT EXISTS (
                SELECT 1
                FROM address_transactions r INDEXED BY idx_address_transactions_txid
                WHERE r.txid = transactions.txid
            )
            "#,
            [],
        )?;
        transaction.commit()?;

        Ok(i64::try_from(affected).unwrap_or(i64::MAX))
    }

    pub fn delete_txid(&self, txid: &str) -> Result<bool> {
        validate_non_empty("txid", txid)?;

        let affected = self.connection.execute(
            "DELETE FROM transactions WHERE txid = ?1",
            rusqlite::params![txid],
        )?;

        Ok(affected > 0)
    }

    pub fn count_filtered_for_address(&self, filter: TransactionFilter<'_>) -> Result<usize> {
        validate_non_empty("address", filter.address)?;

        let mut query = String::from(
            r#"
            SELECT COUNT(*)
            FROM address_transactions r
            WHERE r.address = ?
            "#,
        );

        let mut params: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
        params.push(Box::new(filter.address.to_string()));

        if let Some(start_ms) = filter.start_ms {
            query.push_str(" AND r.timestamp_ms >= ?");
            params.push(Box::new(start_ms));
        }

        if let Some(end_ms) = filter.end_ms {
            query.push_str(" AND r.timestamp_ms <= ?");
            params.push(Box::new(end_ms));
        }

        if let Some(tx_type) = filter.tx_type
            && !tx_type.eq_ignore_ascii_case("ALL")
        {
            query.push_str(" AND r.tx_type = ?");
            params.push(Box::new(tx_type.to_string()));
        }

        if let Some(direction) = filter.direction
            && !direction.eq_ignore_ascii_case("ALL")
        {
            query.push_str(" AND r.direction = ?");
            params.push(Box::new(direction.to_string()));
        }

        append_transaction_search_filter(
            &mut query,
            &mut params,
            filter.address,
            filter.search,
            false,
        );

        let borrowed = params
            .iter()
            .map(|value| value.as_ref() as &dyn rusqlite::ToSql)
            .collect::<Vec<_>>();

        let count: i64 = self
            .connection
            .query_row(&query, borrowed.as_slice(), |row| row.get(0))?;

        Ok(usize::try_from(count.max(0)).unwrap_or(usize::MAX))
    }

    /// Approximate the two parallel Force Fetch workloads by the median
    /// timestamp of *existing* records in the exact requested interval.
    /// Read-only; uses the address/time index, never mutates the owner DB.
    pub fn median_timestamp_for_address_range(
        &self,
        address: &str,
        start_ms: i64,
        end_ms: i64,
        median_offset: usize,
    ) -> Result<Option<i64>> {
        use sqlite::OptionalExtension as _;
        validate_non_empty("address", address)?;
        let offset = i64::try_from(median_offset).unwrap_or(i64::MAX);
        self.connection
            .query_row(
                "SELECT timestamp_ms FROM address_transactions
             WHERE address = ?1 AND timestamp_ms >= ?2 AND timestamp_ms <= ?3
             ORDER BY timestamp_ms ASC LIMIT 1 OFFSET ?4",
                rusqlite::params![address, start_ms, end_ms, offset],
                |row| row.get(0),
            )
            .optional()
            .map_err(DbError::from)
    }

    pub fn day_summaries_for_address(
        &self,
        filter: TransactionFilter<'_>,
    ) -> Result<Vec<TransactionDaySummaryRecord>> {
        validate_non_empty("address", filter.address)?;

        let mut query = String::from(
            r#"
            SELECT
                strftime('%Y-%m-%d', r.timestamp_ms / 1000, 'unixepoch') AS day,
                COUNT(*) AS tx_count,
                COALESCE(SUM(CASE WHEN lower(r.direction) = 'incoming' THEN ABS(r.amount_sompi) ELSE 0 END), 0) AS incoming_sompi,
                COALESCE(SUM(CASE WHEN lower(r.direction) = 'outgoing' THEN ABS(r.amount_sompi) ELSE 0 END), 0) AS outgoing_sompi
            FROM address_transactions r
            WHERE r.address = ?
            "#,
        );

        let mut params: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
        params.push(Box::new(filter.address.to_string()));

        if let Some(start_ms) = filter.start_ms {
            query.push_str(" AND r.timestamp_ms >= ?");
            params.push(Box::new(start_ms));
        }

        if let Some(end_ms) = filter.end_ms {
            query.push_str(" AND r.timestamp_ms <= ?");
            params.push(Box::new(end_ms));
        }

        if let Some(tx_type) = filter.tx_type
            && !tx_type.eq_ignore_ascii_case("ALL")
        {
            query.push_str(" AND r.tx_type = ?");
            params.push(Box::new(tx_type.to_string()));
        }

        if let Some(direction) = filter.direction
            && !direction.eq_ignore_ascii_case("ALL")
        {
            query.push_str(" AND r.direction = ?");
            params.push(Box::new(direction.to_string()));
        }

        append_transaction_search_filter(
            &mut query,
            &mut params,
            filter.address,
            filter.search,
            false,
        );

        query.push_str(
            r#"
            GROUP BY day
            ORDER BY day DESC
            "#,
        );

        if let Some(limit) = filter.limit {
            query.push_str(" LIMIT ?");
            let limit = i64::try_from(limit.clamp(1, 1_000_000)).unwrap_or(1_000_000);
            params.push(Box::new(limit));
        }

        let borrowed = params
            .iter()
            .map(|value| value.as_ref() as &dyn rusqlite::ToSql)
            .collect::<Vec<_>>();

        let mut statement = self.connection.prepare(&query)?;
        let rows = statement.query_map(borrowed.as_slice(), |row| {
            let count: i64 = row.get(1)?;

            Ok(TransactionDaySummaryRecord {
                day: row.get(0)?,
                count: usize::try_from(count.max(0)).unwrap_or(usize::MAX),
                incoming_sompi: row.get(2)?,
                outgoing_sompi: row.get(3)?,
            })
        })?;

        let mut summaries = Vec::new();

        for row in rows {
            summaries.push(row?);
        }

        Ok(summaries)
    }
    pub fn filter_for_address(
        &self,
        filter: TransactionFilter<'_>,
    ) -> Result<Vec<TransactionRecord>> {
        validate_non_empty("address", filter.address)?;

        let mut query = String::from(
            r#"
            SELECT
                t.txid, r.address, r.tx_type, r.direction, r.amount_sompi,
                r.from_address, r.to_address, r.counterparty, t.block_height,
                t.timestamp_ms, t.raw_json, r.created_at_ms, r.updated_at_ms
            FROM address_transactions r
            JOIN transactions t ON t.txid = r.txid
            WHERE r.address = ?
            "#,
        );

        let mut params: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
        params.push(Box::new(filter.address.to_string()));

        if let Some(start_ms) = filter.start_ms {
            query.push_str(" AND r.timestamp_ms >= ?");
            params.push(Box::new(start_ms));
        }

        if let Some(end_ms) = filter.end_ms {
            query.push_str(" AND r.timestamp_ms <= ?");
            params.push(Box::new(end_ms));
        }

        if let Some(tx_type) = filter.tx_type
            && !tx_type.eq_ignore_ascii_case("ALL")
        {
            query.push_str(" AND r.tx_type = ?");
            params.push(Box::new(tx_type.to_string()));
        }

        if let Some(direction) = filter.direction
            && !direction.eq_ignore_ascii_case("ALL")
        {
            query.push_str(" AND r.direction = ?");
            params.push(Box::new(direction.to_string()));
        }

        let broad_match =
            filter.limit.is_some() && self.has_broad_fts_match(filter.address, filter.search)?;
        append_transaction_search_filter(
            &mut query,
            &mut params,
            filter.address,
            filter.search,
            broad_match,
        );

        // Deterministic ordering is required for LIMIT/OFFSET paging:
        // Kaspa transactions can share the same block timestamp. Without
        // a tie-breaker, crossing the 250-row boundary can duplicate/omit
        // transactions in different pages.
        query.push_str(" ORDER BY r.timestamp_ms DESC, r.txid DESC");

        if let Some(limit) = filter.limit {
            query.push_str(" LIMIT ?");
            let limit = i64::try_from(limit.clamp(1, 1_000_000)).unwrap_or(1_000_000);
            params.push(Box::new(limit));
            if let Some(offset) = filter.offset {
                query.push_str(" OFFSET ?");
                let offset = i64::try_from(offset).unwrap_or(i64::MAX);
                params.push(Box::new(offset));
            }
        } else if let Some(offset) = filter.offset {
            query.push_str(" LIMIT -1 OFFSET ?");
            let offset = i64::try_from(offset).unwrap_or(i64::MAX);
            params.push(Box::new(offset));
        }

        let borrowed = params
            .iter()
            .map(|value| value.as_ref() as &dyn rusqlite::ToSql)
            .collect::<Vec<_>>();

        let mut statement = self.connection.prepare(&query)?;
        let rows = statement.query_map(borrowed.as_slice(), sqlite_transaction_record_from_row)?;

        let mut records = Vec::new();

        for row in rows {
            records.push(row?);
        }

        Ok(records)
    }
}

fn sqlite_transaction_record_from_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<TransactionRecord> {
    Ok(TransactionRecord {
        txid: row.get(0)?,
        address: row.get(1)?,
        tx_type: row.get(2)?,
        direction: row.get(3)?,
        amount_sompi: row.get(4)?,
        from_address: row.get(5)?,
        to_address: row.get(6)?,
        counterparty: row.get(7)?,
        block_height: row.get(8)?,
        timestamp_ms: row.get(9)?,
        raw_json: row.get(10)?,
        created_at_ms: row.get(11)?,
        updated_at_ms: row.get(12)?,
    })
}
#[derive(Debug, Clone, Copy)]
pub struct TransactionFilter<'a> {
    pub address: &'a str,
    pub start_ms: Option<i64>,
    pub end_ms: Option<i64>,
    pub tx_type: Option<&'a str>,
    pub direction: Option<&'a str>,
    pub search: Option<&'a str>,
    pub limit: Option<usize>,
    pub offset: Option<usize>,
}
#[derive(Debug)]
pub struct AppSettingsRepository {
    connection: Connection,
}

impl AppSettingsRepository {
    pub fn new(connection: Connection) -> Self {
        Self { connection }
    }

    pub fn set(&self, key: &str, value: &str) -> Result<()> {
        validate_public_key(key)?;

        self.connection.execute(
            r#"
            INSERT INTO app_settings(key, value, updated_at_ms)
            VALUES (?1, ?2, ?3)
            ON CONFLICT(key) DO UPDATE SET
                value = excluded.value,
                updated_at_ms = excluded.updated_at_ms
            "#,
            params![key, value, now_ms()],
        )?;

        self.connection.execute(
            r#"
            INSERT INTO user_state(key, value, updated_at_ms)
            VALUES (?1, ?2, ?3)
            ON CONFLICT(key) DO UPDATE SET
                value = excluded.value,
                updated_at_ms = excluded.updated_at_ms
            "#,
            params![key, value, now_ms()],
        )?;

        Ok(())
    }

    pub fn get(&self, key: &str) -> Result<Option<String>> {
        validate_public_key(key)?;

        self.connection
            .query_row(
                "SELECT value FROM app_settings WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()
            .map_err(DbError::from)
    }

    pub fn delete(&self, key: &str) -> Result<bool> {
        validate_public_key(key)?;

        let affected = self
            .connection
            .execute("DELETE FROM app_settings WHERE key = ?1", params![key])?;

        self.connection
            .execute("DELETE FROM user_state WHERE key = ?1", params![key])?;

        Ok(affected > 0)
    }
}

#[derive(Debug)]
pub struct AppCacheRepository {
    connection: Connection,
}

impl AppCacheRepository {
    pub fn new(connection: Connection) -> Self {
        Self { connection }
    }

    pub fn set(&self, key: &str, value: &str, ttl_seconds: Option<i64>) -> Result<()> {
        validate_non_empty("key", key)?;

        let now = now_ms();

        // None persists. Zero and negative lifetimes expire immediately.
        let expires_at_ms = ttl_seconds.map(|ttl| {
            now.saturating_add(ttl.max(0).saturating_mul(1_000))
        });

        self.connection.execute(
            r#"
            INSERT INTO cache(key, prices_json, value, expires_at_ms, last_updated, updated_at_ms)
            VALUES (?1, ?2, ?2, ?3, to_timestamp(?4 / 1000.0), ?4)
            ON CONFLICT(key) DO UPDATE SET
                prices_json = excluded.prices_json,
                value = excluded.value,
                expires_at_ms = excluded.expires_at_ms,
                last_updated = excluded.last_updated,
                updated_at_ms = excluded.updated_at_ms
            "#,
            params![key, value, expires_at_ms, now],
        )?;

        Ok(())
    }

    pub fn get(&self, key: &str) -> Result<Option<String>> {
        validate_non_empty("key", key)?;

        let now = now_ms();

        self.connection
            .query_row(
                r#"
                SELECT COALESCE(value, prices_json)
                FROM cache
                WHERE key = ?1
                  AND (expires_at_ms IS NULL OR expires_at_ms > ?2)
                "#,
                params![key, now],
                |row| row.get(0),
            )
            .optional()
            .map_err(DbError::from)
    }

    pub fn delete(&self, key: &str) -> Result<bool> {
        validate_non_empty("key", key)?;

        let affected = self
            .connection
            .execute("DELETE FROM cache WHERE key = ?1", params![key])?;

        Ok(affected > 0)
    }

    pub fn delete_expired(&self) -> Result<i64> {
        let affected = self.connection.execute(
            "DELETE FROM cache WHERE expires_at_ms IS NOT NULL AND expires_at_ms <= ?1",
            params![now_ms()],
        )?;

        Ok(i64::try_from(affected).unwrap_or(i64::MAX))
    }

    pub fn clear(&self) -> Result<i64> {
        let affected = self.connection.execute("DELETE FROM cache", [])?;

        Ok(i64::try_from(affected).unwrap_or(i64::MAX))
    }
}

#[derive(Debug)]
pub struct KnownNamesRepository {
    connection: Connection,
}

impl KnownNamesRepository {
    pub fn new(connection: Connection) -> Self {
        Self { connection }
    }

    pub fn replace_all(&self, names: &[KnownNameRecord]) -> Result<()> {
        self.connection.execute("DELETE FROM known_names", [])?;

        for item in names {
            self.upsert(item)?;
        }

        Ok(())
    }

    pub fn upsert(&self, record: &KnownNameRecord) -> Result<()> {
        validate_non_empty("address", &record.address)?;
        validate_non_empty("name", &record.name)?;

        self.connection.execute(
            r#"
            INSERT INTO known_names(address, name, updated_at_ms)
            VALUES (?1, ?2, ?3)
            ON CONFLICT(address) DO UPDATE SET
                name = excluded.name,
                updated_at_ms = excluded.updated_at_ms
            "#,
            params![record.address, record.name, now_ms()],
        )?;

        Ok(())
    }

    pub fn map(&self) -> Result<Vec<KnownNameRecord>> {
        let mut statement = self
            .connection
            .prepare("SELECT address, name FROM known_names ORDER BY name ASC")?;

        let rows = statement.query_map([], |row| {
            Ok(KnownNameRecord {
                address: row.get(0)?,
                name: row.get(1)?,
            })
        })?;

        let mut records = Vec::new();

        for row in rows {
            records.push(row?);
        }

        Ok(records)
    }

    pub fn count(&self) -> Result<i64> {
        self.connection
            .query_row("SELECT COUNT(*) FROM known_names", [], |row| row.get(0))
            .map_err(DbError::from)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KnownNameRecord {
    pub address: String,
    pub name: String,
}

impl KnownNameRecord {
    pub fn new(address: impl Into<String>, name: impl Into<String>) -> Result<Self> {
        let address = address.into().trim().to_string();
        let name = name.into().trim().to_string();

        validate_non_empty("address", &address)?;
        validate_non_empty("name", &name)?;

        Ok(Self { address, name })
    }
}

fn address_record_from_row(row: &duckdb::Row<'_>) -> duckdb::Result<AddressRecord> {
    Ok(AddressRecord {
        address: row.get(0)?,
        name: row.get(1)?,
        network: row.get(2)?,
        created_at_ms: row.get(3)?,
        updated_at_ms: row.get(4)?,
    })
}

fn validate_optional_text(name: &str, value: &str) -> Result<()> {
    if value.contains('\0') || value.contains('\n') || value.contains('\r') {
        return Err(DbError::InvalidRecord(format!(
            "{name} contains unsafe characters"
        )));
    }

    Ok(())
}
fn validate_non_empty(name: &str, value: &str) -> Result<()> {
    if value.trim().is_empty() {
        return Err(DbError::InvalidRecord(format!("{name} cannot be empty")));
    }

    if value.contains('\0') || value.contains('\n') || value.contains('\r') {
        return Err(DbError::InvalidRecord(format!(
            "{name} contains unsafe characters"
        )));
    }

    Ok(())
}

fn validate_network(value: &str) -> Result<()> {
    match value {
        "mainnet" | "testnet" | "devnet" | "simnet" => Ok(()),
        _ => Err(DbError::InvalidRecord(format!(
            "unsupported network: {value}"
        ))),
    }
}

fn is_kaspa_address_like(value: &str) -> bool {
    let value = value.trim().to_ascii_lowercase();

    value.starts_with("kaspa:")
        || value.starts_with("kaspatest:")
        || value.starts_with("kaspadev:")
        || value.starts_with("kaspasim:")
}

fn normalize_tx_type(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "coinbase" => "coinbase".to_string(),
        "transfer" => "transfer".to_string(),
        "" => "unknown".to_string(),
        _ => "unknown".to_string(),
    }
}

fn normalize_direction(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "incoming" => "incoming".to_string(),
        "outgoing" => "outgoing".to_string(),
        "self" => "self".to_string(),
        "" => "unknown".to_string(),
        _ => "unknown".to_string(),
    }
}

fn now_ms() -> i64 {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();

    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_test_dir(name: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time valid")
            .as_nanos();

        std::env::temp_dir().join(format!("kaspa_gateway_db_internal_{name}_{stamp}"))
    }

    #[test]
    fn internal_manager_initializes_all() {
        let root = unique_test_dir("manager");
        let paths = DatabasePaths::new(root).expect("paths");
        let manager = DatabaseManager::new(paths.clone());

        manager.initialize_all().expect("init");

        assert!(paths.app_data.exists());
        assert!(paths.addresses.exists());
        assert!(paths.transactions.exists());
    }

    #[test]
    fn adaptive_fts_preserves_sparse_and_common_address_results() {
        let root = unique_test_dir("adaptive_fts");
        let manager = DatabaseManager::new(DatabasePaths::new(&root).expect("paths"));
        let repo = manager.transactions_repository().expect("repo");
        let address = "kaspa:qqtestfts";
        let make = |txid: &str, counterparty: &str| {
            let mut record = TransactionRecord::new(txid, address, "transfer", "incoming", 10)
                .expect("record")
                .with_counterparty(counterparty);
            record.raw_json = Some("{}".to_owned());
            record
        };
        repo.upsert_many(&[
            make("tx-one", "kaspa:qpsender"),
            make("tx-two", "kaspa:qprarephrase"),
            make("tx-three", "kaspa:qpsender"),
        ])
        .expect("seed FTS");
        assert!(!repo.has_broad_fts_match(address, Some("qpsender")).unwrap());
        let search = |phrase: &str| {
            repo.filter_for_address(TransactionFilter {
                address,
                start_ms: None,
                end_ms: None,
                tx_type: None,
                direction: None,
                search: Some(phrase),
                limit: Some(100),
                offset: Some(0),
            })
            .expect("FTS search")
        };
        assert_eq!(search("qpsender").len(), 2);
        assert_eq!(search("qprarephrase").len(), 1);
        assert!(search("zznotpresent").is_empty());
        drop(repo);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn force_refresh_scoped_preserves_outside_rows_and_rollback_on_invalid_stage() {
        let root = unique_test_dir("scoped_force");
        let paths = DatabasePaths::new(&root).expect("db paths");
        let manager = DatabaseManager::new(paths);
        let repo = manager.transactions_repository().expect("repo");
        let address = "kaspa:qqtestonly";
        let record = |txid: &str, amount: i64, timestamp: i64| {
            let mut record = TransactionRecord::new(txid, address, "coinbase", "incoming", amount)
                .expect("valid record")
                .with_timestamp_ms(timestamp);
            record.raw_json = Some("{}".to_owned());
            record
        };
        repo.upsert_many(&[
            record("before-window", 11, 1_000),
            record("within-old", 22, 2_000),
            record("after-window", 33, 4_000),
        ])
        .expect("seed 3 records");
        repo.begin_force_refresh_stage(address).expect("stage");
        repo.stage_force_refresh_many(&[record("out-of-window", 99, 9_000)])
            .expect("stage untrusted record");
        assert!(
            repo.promote_force_refresh_scoped(address, Some(1_500), Some(3_000))
                .is_err()
        );
        assert_eq!(repo.count_for_address(address).expect("still intact"), 3);

        repo.begin_force_refresh_stage(address)
            .expect("reset stage");
        repo.stage_force_refresh_many(&[record("within-new", 44, 2_500)])
            .expect("stage verified interval");
        assert_eq!(
            repo.promote_force_refresh_scoped(address, Some(1_500), Some(3_000))
                .expect("promote exact interval"),
            1
        );
        assert_eq!(repo.count_for_address(address).expect("after replace"), 3);
        let rows = repo
            .filter_for_address(TransactionFilter {
                address,
                start_ms: None,
                end_ms: None,
                tx_type: None,
                direction: None,
                search: None,
                limit: None,
                offset: None,
            })
            .expect("fetch all retained rows");
        let ids = rows.iter().map(|row| row.txid.as_str()).collect::<Vec<_>>();
        assert!(ids.contains(&"before-window"));
        assert!(ids.contains(&"within-new"));
        assert!(ids.contains(&"after-window"));
        assert!(!ids.contains(&"within-old"));
        drop(repo);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn internal_cache_expires() {
        let root = unique_test_dir("cache");
        let paths = DatabasePaths::new(root).expect("paths");
        let manager = DatabaseManager::new(paths);

        manager.initialize_all().expect("init");

        let cache = manager.app_cache_repository().expect("cache");

        cache.set("short", "value", Some(0)).expect("set");
        assert_eq!(cache.get("short").expect("get"), None);
        cache.set("short", "new", Some(3600)).unwrap();
        cache.set("negative", "old", Some(i64::MIN)).unwrap();
        cache.set("long", "long", Some(i64::MAX)).unwrap();
        cache.set("permanent", "ok", None).unwrap();
        assert_eq!(cache.get("negative").unwrap(), None);
        assert_eq!(cache.delete_expired().unwrap(), 1);
        assert_eq!(cache.get("short").unwrap().as_deref(), Some("new"));
        assert_eq!(cache.get("permanent").unwrap().as_deref(), Some("ok"));
        assert_eq!(cache.get("long").unwrap().as_deref(), Some("long"));
        let duration: i64 = cache.connection.query_row(
            "SELECT expires_at_ms - updated_at_ms FROM cache WHERE key = 'short'",
            [], |r| r.get(0),
        ).unwrap();
        assert_eq!(duration, 3_600_000);
        cache.set("short", "out", Some(0)).unwrap();
        assert_eq!(cache.delete_expired().unwrap(), 1);
        assert_eq!(cache.delete_expired().unwrap(), 0);
    }

    #[test]
    fn generic_settings_cannot_access_protected_namespace() {
        let db = Connection::open_in_memory().unwrap();
        initialize_app_data_schema(&db).unwrap();
        let repo = AppSettingsRepository::new(db);
        for key in ["secure.setting.token", " SECURE.Setting.key ", "secure.setting."] {
            assert!(repo.set(key, "bad").is_err());
            assert!(repo.get(key).is_err());
            assert!(repo.delete(key).is_err());
        }
        repo.set("settings.language", "ar").unwrap();
        assert_eq!(repo.get("settings.language").unwrap().as_deref(), Some("ar"));
    }
}
