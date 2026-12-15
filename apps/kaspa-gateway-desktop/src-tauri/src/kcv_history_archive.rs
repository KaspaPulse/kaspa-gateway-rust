//! Explicit, resumable, source-reconciled covenant output history.
//!
//! No RPC, local node, mining controls, wallet reads, timers, or scheduled jobs.
//! The only network requests are owner-triggered HTTPS GETs to a pinned public
//! index. A positive report is *indexer consistency*, never covenant safety or
//! independent chain consensus verification.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    sync::OnceLock,
    time::Duration,
};
use tauri::{AppHandle, Manager};

const BASE: &str = "https://kascov.io";
const VERSION: u32 = 1;
const MAX_EVENTS: usize = 15_000;
const MAX_OUTPUTS: usize = 30_000;
const STEP_EVENTS: usize = 30;
const PARALLEL: usize = 6;
const MAX_JSON_BYTES: usize = 1_500_000;
const MAX_CACHE_BYTES: usize = 20_000_000;
const EVENT_PAGE: usize = 500;
const OUTPUT_PAGE: usize = 50;

static OPERATION_LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
fn lock() -> &'static tokio::sync::Mutex<()> {
    OPERATION_LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}
fn hex64(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}
fn checked_id(text: &str) -> Result<String, String> {
    if !hex64(text) {
        return Err("KCV_ARCHIVE_INVALID_COVENANT_ID".into());
    }
    Ok(text.to_ascii_lowercase())
}
fn checked_outpoint(value: &str) -> bool {
    let Some((txid, index)) = value.split_once(':') else {
        return false;
    };
    hex64(txid)
        && !index.is_empty()
        && index.len() <= 10
        && index.bytes().all(|b| b.is_ascii_digit())
        && index.parse::<u32>().is_ok()
}
fn sha_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct TimelineEvent {
    seq: u64,
    txid: String,
    #[serde(default)]
    accepting_daa: Option<u64>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Output {
    outpoint: String,
    value: u64,
    live: bool,
    #[serde(default)]
    spent_by: Option<String>,
    #[serde(default)]
    template: Option<String>,
    created_seq: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct SampleOutput {
    outpoint: String,
    value: u64,
    live: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Expected {
    event_count: u64,
    utxo_count: u64,
    live_utxos: u64,
    live_value: u64,
    last_activity_daa: Option<u64>,
    genesis_txid: String,
    sample: Vec<SampleOutput>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Archive {
    version: u32,
    id: String,
    expected: Expected,
    events: Vec<TimelineEvent>,
    cursor: usize,
    outputs: BTreeMap<String, Output>,
    complete: bool,
}
#[derive(Debug, Serialize, Deserialize)]
struct Envelope {
    digest: String,
    data: Archive,
}
#[derive(Debug, Deserialize)]
pub struct ArchiveRequest {
    pub covenant_id: String,
    #[serde(default)]
    pub use_public_indexer: bool,
}
#[derive(Debug, Deserialize)]
pub struct ArchivePageRequest {
    pub covenant_id: String,
    #[serde(default)]
    pub offset: usize,
    #[serde(default)]
    pub filter: String,
}
#[derive(Debug, Serialize)]
pub struct ArchiveProgress {
    pub state: &'static str,
    pub covenant_id: String,
    pub indexed_events: usize,
    pub processed_events: usize,
    pub reconstructed_outputs: usize,
    pub expected_outputs: u64,
    pub live_outputs: usize,
    pub expected_live_outputs: u64,
    pub snapshot_last_activity_daa: Option<u64>,
    pub coverage: &'static str,
}
#[derive(Debug, Clone)]
struct TxCells {
    seq: u64,
    txid: String,
    created: Vec<Output>,
    spent: Vec<(String, Option<u64>)>,
}
fn progress(archive: &Archive) -> ArchiveProgress {
    ArchiveProgress {
        state: if archive.complete {
            "SOURCE_RECONCILED"
        } else {
            "IN_PROGRESS"
        },
        covenant_id: archive.id.clone(),
        indexed_events: archive.events.len(),
        processed_events: archive.cursor,
        reconstructed_outputs: archive.outputs.len(),
        expected_outputs: archive.expected.utxo_count,
        live_outputs: archive.outputs.values().filter(|out| out.live).count(),
        expected_live_outputs: archive.expected.live_utxos,
        snapshot_last_activity_daa: archive.expected.last_activity_daa,
        coverage: "KASCOV_INDEXER_REPLAY_NOT_INDEPENDENT_CONSENSUS_VERIFICATION",
    }
}
fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(14))
        .user_agent("KaspaGateway/1.0 KCV-owner-readonly-history")
        .build()
        .map_err(|_| "KCV_ARCHIVE_HTTP_CLIENT_ERROR".into())
}
async fn get_json(client: &reqwest::Client, path: &str) -> Result<Value, String> {
    // No URL comes from a user: caller builds only fixed routes from a checked id,
    // a bounded sequence cursor, and a predetermined page size.
    let mut response = client
        .get(format!("{BASE}{path}"))
        .send()
        .await
        .map_err(|_| "KCV_ARCHIVE_SOURCE_UNREACHABLE".to_owned())?;
    if response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return Err("KCV_ARCHIVE_SOURCE_RATE_LIMITED".into());
    }
    if response.status() != reqwest::StatusCode::OK {
        return Err("KCV_ARCHIVE_SOURCE_HTTP_ERROR".into());
    }
    if !response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|h| h.to_str().ok())
        .is_some_and(|s| s.starts_with("application/json"))
    {
        return Err("KCV_ARCHIVE_NON_JSON_RESPONSE".into());
    }
    if response
        .content_length()
        .is_some_and(|n| n > MAX_JSON_BYTES as u64)
    {
        return Err("KCV_ARCHIVE_RESPONSE_OVER_LIMIT".into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "KCV_ARCHIVE_RESPONSE_READ_ERROR".to_owned())?
    {
        if chunk.len() > MAX_JSON_BYTES.saturating_sub(bytes.len()) {
            return Err("KCV_ARCHIVE_RESPONSE_OVER_LIMIT".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| "KCV_ARCHIVE_MALFORMED_JSON".into())
}

fn value_u64(doc: &Value, key: &str) -> Result<u64, String> {
    doc.get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("KCV_ARCHIVE_MISSING_{key}"))
}
fn expected_from_coin(id: &str, doc: &Value) -> Result<Expected, String> {
    if doc.get("covenant_id").and_then(Value::as_str) != Some(id) {
        return Err("KCV_ARCHIVE_COVENANT_ID_MISMATCH".into());
    }
    if doc.get("lineage_complete").and_then(Value::as_bool) != Some(true) {
        return Err("KCV_ARCHIVE_LINEAGE_NOT_CLAIMED_COMPLETE".into());
    }
    let event_count = value_u64(doc, "event_count")?;
    let utxo_count = value_u64(doc, "utxo_count")?;
    if event_count == 0 || event_count > MAX_EVENTS as u64 || utxo_count > MAX_OUTPUTS as u64 {
        return Err("KCV_ARCHIVE_UNSUPPORTED_HISTORY_SIZE".into());
    }
    let live_utxos = value_u64(doc, "live_utxos")?;
    let live_value = value_u64(doc, "live_value")?;
    let genesis_txid = doc
        .get("genesis_txid")
        .and_then(Value::as_str)
        .filter(|s| hex64(s))
        .ok_or("KCV_ARCHIVE_GENESIS_ID_MISSING")?
        .to_ascii_lowercase();
    let list = doc
        .get("utxos")
        .and_then(Value::as_array)
        .ok_or("KCV_ARCHIVE_SAMPLE_MISSING")?;
    if list.len() > 500 {
        return Err("KCV_ARCHIVE_SAMPLE_OVERSIZED".into());
    }
    let mut sample = Vec::with_capacity(list.len());
    let mut seen = HashSet::new();
    for raw in list {
        let op = raw
            .get("outpoint")
            .and_then(Value::as_str)
            .filter(|text| checked_outpoint(text))
            .ok_or("KCV_ARCHIVE_SAMPLE_OUTPOINT_BAD")?;
        if !seen.insert(op.to_ascii_lowercase()) {
            return Err("KCV_ARCHIVE_SAMPLE_DUPLICATE".into());
        }
        sample.push(SampleOutput {
            outpoint: op.to_ascii_lowercase(),
            value: value_u64(raw, "value")?,
            live: raw
                .get("live")
                .and_then(Value::as_bool)
                .ok_or("KCV_ARCHIVE_SAMPLE_LIVE_MISSING")?,
        });
    }
    Ok(Expected {
        event_count,
        utxo_count,
        live_utxos,
        live_value,
        last_activity_daa: doc.get("last_activity_daa").and_then(Value::as_u64),
        genesis_txid,
        sample,
    })
}
async fn fetch_events(
    client: &reqwest::Client,
    id: &str,
    expected: &Expected,
) -> Result<Vec<TimelineEvent>, String> {
    let mut events = Vec::with_capacity(expected.event_count as usize);
    let mut after: Option<u64> = None;
    loop {
        let route = match after {
            Some(seq) => format!("/data/mainnet/c/{id}/events?limit={EVENT_PAGE}&after_seq={seq}"),
            None => format!("/data/mainnet/c/{id}/events?limit={EVENT_PAGE}"),
        };
        let doc = get_json(client, &route).await?;
        if doc.get("network").and_then(Value::as_str) != Some("mainnet")
            || doc.get("covenant_id").and_then(Value::as_str) != Some(id)
        {
            return Err("KCV_ARCHIVE_EVENT_PAGE_ID_OR_NETWORK_WRONG".into());
        }
        if value_u64(&doc, "event_count")? != expected.event_count {
            return Err("KCV_ARCHIVE_EVENT_SOURCE_CHANGED".into());
        }
        let page = doc
            .get("events")
            .and_then(Value::as_array)
            .ok_or("KCV_ARCHIVE_EVENT_PAGE_MISSING")?;
        if page.is_empty() || page.len() > EVENT_PAGE {
            return Err("KCV_ARCHIVE_EVENT_PAGE_INVALID_LENGTH".into());
        }
        for raw in page {
            let seq = value_u64(raw, "seq")?;
            if seq != events.len() as u64 {
                return Err("KCV_ARCHIVE_EVENT_SEQUENCE_GAP".into());
            }
            let txid = raw
                .get("txid")
                .and_then(Value::as_str)
                .filter(|s| hex64(s))
                .ok_or("KCV_ARCHIVE_EVENT_TXID_INVALID")?
                .to_ascii_lowercase();
            events.push(TimelineEvent {
                seq,
                txid,
                accepting_daa: raw.get("accepting_daa").and_then(Value::as_u64),
            });
        }
        if events.len() > MAX_EVENTS || events.len() > expected.event_count as usize {
            return Err("KCV_ARCHIVE_EVENT_OVERFLOW".into());
        }
        let cursor = doc.get("next_after_seq").and_then(Value::as_u64);
        match cursor {
            Some(next) => {
                if after == Some(next) || events.last().map(|e| e.seq) != Some(next) {
                    return Err("KCV_ARCHIVE_CURSOR_INCONSISTENT".into());
                }
                after = Some(next);
            }
            None => break,
        }
    }
    if events.len() != expected.event_count as usize
        || events.first().map(|e| e.txid.as_str()) != Some(expected.genesis_txid.as_str())
    {
        return Err("KCV_ARCHIVE_EVENT_HISTORY_INCOMPLETE".into());
    }
    if events.iter().map(|e| &e.txid).collect::<HashSet<_>>().len() != events.len() {
        return Err("KCV_ARCHIVE_REPEATED_EVENT_TX".into());
    }
    Ok(events)
}
fn parse_tx_cells(id: &str, event: &TimelineEvent, doc: &Value) -> Result<TxCells, String> {
    if doc.get("txid").and_then(Value::as_str) != Some(event.txid.as_str()) {
        return Err("KCV_ARCHIVE_TXID_MISMATCH".into());
    }
    let ids = doc.get("covenant_ids").and_then(Value::as_array);
    if doc.get("covenant_id").and_then(Value::as_str) != Some(id)
        && !ids.is_some_and(|arr| arr.iter().any(|x| x.as_str() == Some(id)))
    {
        return Err("KCV_ARCHIVE_TRANSACTION_COVENANT_MISMATCH".into());
    }
    if let (Some(actual), Some(expected)) = (
        doc.get("accepting_daa").and_then(Value::as_u64),
        event.accepting_daa,
    ) {
        if actual != expected {
            return Err("KCV_ARCHIVE_ACCEPTING_DAA_DRIFT".into());
        }
    }
    if let Some(rows) = doc.get("events").and_then(Value::as_array) {
        if !rows.iter().any(|r| {
            r.get("seq").and_then(Value::as_u64) == Some(event.seq)
                && r.get("covenant_id").and_then(Value::as_str) == Some(id)
        }) {
            return Err("KCV_ARCHIVE_TRANSACTION_EVENT_NOT_MATCHING".into());
        }
    }
    let cells = doc.get("cells").ok_or("KCV_ARCHIVE_TX_CELLS_MISSING")?;
    let created = cells
        .get("created")
        .and_then(Value::as_array)
        .ok_or("KCV_ARCHIVE_CREATED_CELLS_MISSING")?;
    let spent = cells
        .get("spent")
        .and_then(Value::as_array)
        .ok_or("KCV_ARCHIVE_SPENT_CELLS_MISSING")?;
    if created.len() > 5000 || spent.len() > 5000 {
        return Err("KCV_ARCHIVE_TX_TOO_MANY_CELLS".into());
    }
    let mut created_cells = Vec::new();
    let mut spent_cells = Vec::new();
    for item in created {
        if item.get("covenant_id").and_then(Value::as_str) != Some(id) {
            continue;
        }
        let index = value_u64(item, "index")?;
        if index > u32::MAX as u64 {
            return Err("KCV_ARCHIVE_OUTPUT_INDEX_OVERFLOW".into());
        }
        created_cells.push(Output {
            outpoint: format!("{}:{index}", event.txid),
            value: value_u64(item, "value")?,
            live: true,
            spent_by: None,
            template: item
                .get("template")
                .and_then(Value::as_str)
                .map(str::to_owned),
            created_seq: event.seq,
        });
    }
    for item in spent {
        if item.get("covenant_id").and_then(Value::as_str) != Some(id) {
            continue;
        }
        let txid = item
            .get("txid")
            .and_then(Value::as_str)
            .filter(|s| hex64(s))
            .ok_or("KCV_ARCHIVE_SPENT_TXID_INVALID")?;
        let index = value_u64(item, "index")?;
        if index > u32::MAX as u64 {
            return Err("KCV_ARCHIVE_SPENT_INDEX_OVERFLOW".into());
        }
        let value = item.get("value").and_then(Value::as_u64);
        spent_cells.push((format!("{txid}:{index}").to_ascii_lowercase(), value));
    }
    Ok(TxCells {
        seq: event.seq,
        txid: event.txid.clone(),
        created: created_cells,
        spent: spent_cells,
    })
}
fn apply_tx(archive: &mut Archive, tx: &TxCells) -> Result<(), String> {
    if archive.cursor as u64 != tx.seq || archive.events[archive.cursor].txid != tx.txid {
        return Err("KCV_ARCHIVE_OUT_OF_ORDER_TRANSACTION".into());
    }
    for (outpoint, value) in &tx.spent {
        let Some(existing) = archive.outputs.get_mut(outpoint) else {
            return Err("KCV_ARCHIVE_SPENT_OUTPOINT_NOT_SEEN".into());
        };
        if !existing.live {
            return Err("KCV_ARCHIVE_DOUBLE_SPEND_IN_INDEX".into());
        }
        if value.is_some_and(|v| v != existing.value) {
            return Err("KCV_ARCHIVE_SPENT_AMOUNT_CHANGED".into());
        }
        existing.live = false;
        existing.spent_by = Some(tx.txid.clone());
    }
    for output in &tx.created {
        if archive.outputs.contains_key(&output.outpoint) {
            return Err("KCV_ARCHIVE_DUPLICATE_CREATED_OUTPOINT".into());
        }
        if archive.outputs.len() >= MAX_OUTPUTS {
            return Err("KCV_ARCHIVE_OUTPOINTS_OVER_LIMIT".into());
        }
        archive
            .outputs
            .insert(output.outpoint.clone(), output.clone());
    }
    archive.cursor += 1;
    Ok(())
}

fn finalize(mut archive: Archive) -> Result<Archive, String> {
    if archive.cursor != archive.events.len() {
        return Err("KCV_ARCHIVE_NOT_ALL_EVENTS_REPLAYED".into());
    }
    if archive.outputs.len() as u64 != archive.expected.utxo_count {
        return Err("KCV_ARCHIVE_OUTPUT_TOTAL_MISMATCH".into());
    }
    let live: Vec<_> = archive.outputs.values().filter(|o| o.live).collect();
    if live.len() as u64 != archive.expected.live_utxos {
        return Err("KCV_ARCHIVE_LIVE_OUTPUT_COUNT_MISMATCH".into());
    }
    let total = live
        .iter()
        .try_fold(0u64, |sum, o| sum.checked_add(o.value))
        .ok_or("KCV_ARCHIVE_LIVE_VALUE_OVERFLOW")?;
    if total != archive.expected.live_value {
        return Err("KCV_ARCHIVE_LIVE_VALUE_MISMATCH".into());
    }
    for reference in &archive.expected.sample {
        let Some(actual) = archive.outputs.get(&reference.outpoint) else {
            return Err("KCV_ARCHIVE_SOURCE_SAMPLE_OUTPOINT_MISSING".into());
        };
        if actual.value != reference.value || actual.live != reference.live {
            return Err("KCV_ARCHIVE_SOURCE_SAMPLE_DIVERGENCE".into());
        }
    }
    archive.complete = true;
    Ok(archive)
}
// Keep existing production archives in their original Tauri path when
// KASPA_GATEWAY_DATA_DIR is absent. Honor the same explicit isolated
// data root as the rest of KaspaGateway whenever that setting is present.
fn cache_parent_with_override(
    legacy_app_local: &Path,
    explicit: Option<&std::ffi::OsStr>,
) -> Result<PathBuf, String> {
    match explicit {
        None => Ok(legacy_app_local.to_path_buf()),
        Some(value) if value.is_empty() => Err("KCV_ARCHIVE_EMPTY_EXPLICIT_DATA_ROOT".into()),
        Some(value) => {
            let root = PathBuf::from(value);
            if !root.is_absolute() {
                return Err("KCV_ARCHIVE_EXPLICIT_DATA_ROOT_NOT_ABSOLUTE".into());
            }
            kaspa_gateway_config::validate_user_path(&root)
                .map_err(|_| "KCV_ARCHIVE_UNSAFE_EXPLICIT_DATA_ROOT".to_owned())?;
            Ok(root)
        }
    }
}
fn cache_root(app: &AppHandle) -> Result<PathBuf, String> {
    let configured = std::env::var_os("KASPA_GATEWAY_DATA_DIR");
    // Never even resolve the Windows global profile when an explicit root is set.
    let legacy = if configured.is_none() {
        app.path()
            .app_local_data_dir()
            .map_err(|_| "KCV_ARCHIVE_APP_DATA_NOT_AVAILABLE".to_owned())?
    } else {
        PathBuf::new()
    };
    let root = cache_parent_with_override(&legacy, configured.as_deref())?
        .join("kcv-history-v1");
    fs::create_dir_all(&root).map_err(|_| "KCV_ARCHIVE_CACHE_CREATE_FAILED".to_owned())?;
    Ok(root)
}
fn cache_path(root: &Path, id: &str) -> PathBuf {
    root.join(format!("{id}.json"))
}
fn encode_archive(archive: &Archive) -> Result<Vec<u8>, String> {
    let payload =
        serde_json::to_vec(archive).map_err(|_| "KCV_ARCHIVE_SERIALIZE_FAILED".to_owned())?;
    let env = Envelope {
        digest: sha_hex(&payload),
        data: archive.clone(),
    };
    let bytes = serde_json::to_vec(&env).map_err(|_| "KCV_ARCHIVE_ENVELOPE_FAILED".to_owned())?;
    if bytes.len() > MAX_CACHE_BYTES {
        return Err("KCV_ARCHIVE_CACHE_TOO_LARGE".into());
    }
    Ok(bytes)
}
fn decode_archive(bytes: &[u8], id: &str) -> Result<Archive, String> {
    if bytes.len() > MAX_CACHE_BYTES {
        return Err("KCV_ARCHIVE_CACHE_TOO_LARGE".into());
    }
    let env: Envelope =
        serde_json::from_slice(bytes).map_err(|_| "KCV_ARCHIVE_CACHE_CORRUPT_JSON".to_owned())?;
    let data = serde_json::to_vec(&env.data)
        .map_err(|_| "KCV_ARCHIVE_CACHE_SERIALIZE_FAILED".to_owned())?;
    if env.digest != sha_hex(&data) || env.data.version != VERSION || env.data.id != id {
        return Err("KCV_ARCHIVE_CACHE_CHECKSUM_OR_ID_MISMATCH".into());
    }
    let ar = env.data;
    if ar.events.len() != ar.expected.event_count as usize
        || ar.cursor > ar.events.len()
        || ar.outputs.len() > MAX_OUTPUTS
        || ar.events.first().map(|e| e.txid.as_str()) != Some(ar.expected.genesis_txid.as_str())
    {
        return Err("KCV_ARCHIVE_CACHE_METADATA_INVALID".into());
    }
    if ar
        .events
        .iter()
        .enumerate()
        .any(|(i, e)| e.seq != i as u64 || !hex64(&e.txid))
    {
        return Err("KCV_ARCHIVE_CACHE_EVENT_SEQUENCE_INVALID".into());
    }
    if ar.complete {
        let _ = finalize(ar.clone())?; // validate totals and sample before exposing complete pages.
    }
    Ok(ar)
}
fn read_file_checked(path: &Path, id: &str) -> Result<Archive, String> {
    let bytes = fs::read(path).map_err(|_| "KCV_ARCHIVE_CACHE_UNREADABLE".to_owned())?;
    decode_archive(&bytes, id)
}
fn read_archive(root: &Path, id: &str) -> Result<Option<Archive>, String> {
    let path = cache_path(root, id);
    let backup = path.with_extension("bak");
    let temp = path.with_extension("tmp");
    // Recover only this disposable history cache; never touch the owner's transaction DB.
    if !path.exists() {
        if backup.exists() {
            let _ = read_file_checked(&backup, id)?;
            fs::rename(&backup, &path).map_err(|_| "KCV_ARCHIVE_CACHE_RECOVERY_FAILED")?;
        } else if temp.exists() {
            let _ = read_file_checked(&temp, id)?;
            fs::rename(&temp, &path).map_err(|_| "KCV_ARCHIVE_CACHE_TMP_RECOVERY_FAILED")?;
        }
    }
    if !path.exists() {
        return Ok(None);
    }
    let candidate = read_file_checked(&path, id);
    if candidate.is_err() && backup.exists() {
        let saved = read_file_checked(&backup, id)?;
        // Fail closed: corrupt front file is quarantined in this cache folder, not discarded.
        let corrupt = path.with_extension("corrupt");
        if corrupt.exists() {
            return Err("KCV_ARCHIVE_CACHE_CORRUPT_NEEDS_MANUAL_REVIEW".into());
        }
        fs::rename(&path, &corrupt).map_err(|_| "KCV_ARCHIVE_CACHE_QUARANTINE_FAILED")?;
        fs::rename(&backup, &path).map_err(|_| "KCV_ARCHIVE_BACKUP_RESTORE_FAILED")?;
        return Ok(Some(saved));
    }
    let data = candidate?;
    if backup.exists() {
        let _ = fs::remove_file(backup);
    }
    if temp.exists() {
        let _ = fs::remove_file(temp);
    }
    Ok(Some(data))
}
/// Load an already-reconciled snapshot without network or external consent.
/// Never downgrade corrupt/partial cache to an apparent complete result.
pub(crate) fn offline_lookup(app: &AppHandle, id: &str) -> Result<Option<Value>, String> {
    let id = checked_id(id)?;
    let root = cache_root(app)?;
    let Some(archive) = read_archive(&root, &id)? else {
        return Ok(None);
    };
    if !archive.complete {
        return Ok(None);
    }
    let mut history = archive
        .events
        .iter()
        .take(50)
        .map(|item| {
            json!({
                "seq":item.seq,"txid":item.txid,"accepting_daa":item.accepting_daa,
                "source":"LOCAL_RECONCILED_SNAPSHOT"
            })
        })
        .collect::<Vec<_>>();
    let mut outputs = archive.outputs.values().collect::<Vec<_>>();
    outputs.sort_by(|a, b| (a.created_seq, &a.outpoint).cmp(&(b.created_seq, &b.outpoint)));
    let preview = outputs
        .into_iter()
        .take(50)
        .map(|item| {
            json!({
                "outpoint":item.outpoint,"value":item.value,"live":item.live,
                "covenant_id":id,"spent_by_txid":item.spent_by,"created_seq":item.created_seq
            })
        })
        .collect::<Vec<_>>();
    let timestamp = archive.expected.last_activity_daa;
    Ok(Some(json!({
        "covenant_id":id,
        "status":"LOCAL_HISTORICAL_SNAPSHOT",
        "source":"LOCAL_DISK_KASCOV_REPLAY",
        "snapshot_last_activity_daa":timestamp,
        "name":null,
        "lineage_complete":false,
        "archive_source_reconciled":true,
        "genesis_txid":archive.expected.genesis_txid,
        "event_count":archive.expected.event_count,
        "utxo_count":archive.expected.utxo_count,
        "live_utxos":archive.expected.live_utxos,
        "live_value":archive.expected.live_value,
        "events_truncated":archive.events.len()>history.len(),
        "utxos_truncated":archive.outputs.len()>preview.len(),
        "events":std::mem::take(&mut history),
        "utxos":preview,
        "coverage":"COMPLETE_AT_SAVED_INDEXER_SNAPSHOT_NOT_LIVE_OR_INDEPENDENT_CONSENSUS",
    })))
}
/// Read chronological events from an entirely local snapshot, using the same
/// schema and cursor bounds as the remote event-paging endpoint.
pub(crate) fn offline_events_page(
    app: &AppHandle,
    id: &str,
    after: Option<u64>,
) -> Result<Option<Value>, String> {
    let id = checked_id(id)?;
    let root = cache_root(app)?;
    let Some(archive) = read_archive(&root, &id)? else {
        return Ok(None);
    };
    if !archive.complete {
        return Ok(None);
    }
    let start = match after {
        Some(cursor) => {
            let idx = usize::try_from(cursor).map_err(|_| "KCV_ARCHIVE_EVENT_CURSOR_TOO_LARGE")?;
            idx.checked_add(1)
                .ok_or("KCV_ARCHIVE_EVENT_CURSOR_OVERFLOW")?
        }
        None => 0,
    };
    if start >= archive.events.len() {
        return Err("KCV_ARCHIVE_EVENT_CURSOR_BEYOND_SNAPSHOT".into());
    }
    let end = start.saturating_add(50).min(archive.events.len());
    let events = archive.events[start..end]
        .iter()
        .map(|e| {
            json!({
                "seq":e.seq,"txid":e.txid,"accepting_daa":e.accepting_daa,
                "source":"LOCAL_RECONCILED_SNAPSHOT"
            })
        })
        .collect::<Vec<_>>();
    Ok(Some(json!({
        "network":"mainnet",
        "covenant_id":id,
        "event_count":archive.expected.event_count,
        "events":events,
        "next_after_seq":if end<archive.events.len(){Some((end-1) as u64)}else{None},
        "source":"LOCAL_RECONCILED_SNAPSHOT_NOT_LIVE",
    })))
}

fn save_archive(root: &Path, ar: &Archive) -> Result<(), String> {
    let path = cache_path(root, &ar.id);
    let tmp = path.with_extension("tmp");
    let back = path.with_extension("bak");
    if back.exists() || tmp.exists() {
        return Err("KCV_ARCHIVE_RECOVER_PREVIOUS_CHECKPOINT_FIRST".into());
    }
    let data = encode_archive(ar)?;
    // Simple global bound across cache files, without silently evicting any user cache.
    let other_total = fs::read_dir(root)
        .map_err(|_| "KCV_ARCHIVE_CACHE_LIST_FAILED")?
        .filter_map(Result::ok)
        .filter(|entry| {
            entry.path().extension().and_then(|ext| ext.to_str()) == Some("json")
                && entry.path() != path
        })
        .filter_map(|entry| entry.metadata().ok())
        .map(|m| m.len())
        .sum::<u64>();
    if other_total + data.len() as u64 > 64_000_000 {
        return Err("KCV_ARCHIVE_CACHE_TOTAL_BUDGET_EXCEEDED".into());
    }
    let mut file =
        File::create_new(&tmp).map_err(|_| "KCV_ARCHIVE_CACHE_TMP_CREATE_FAILED".to_owned())?;
    file.write_all(&data)
        .map_err(|_| "KCV_ARCHIVE_CACHE_WRITE_FAILED")?;
    file.sync_all()
        .map_err(|_| "KCV_ARCHIVE_CACHE_SYNC_FAILED")?;
    drop(file);
    let _ = read_file_checked(&tmp, &ar.id)?; // validate bytes before replacing prior checkpoint.
    if path.exists() {
        fs::rename(&path, &back).map_err(|_| "KCV_ARCHIVE_BACKUP_CREATE_FAILED")?;
    }
    if fs::rename(&tmp, &path).is_err() {
        if back.exists() {
            let _ = fs::rename(&back, &path);
        }
        return Err("KCV_ARCHIVE_ATOMIC_COMMIT_FAILED".into());
    }
    let _ = read_file_checked(&path, &ar.id)?;
    if back.exists() {
        let _ = fs::remove_file(back);
    }
    Ok(())
}
async fn new_archive(client: &reqwest::Client, id: &str) -> Result<Archive, String> {
    let coin = get_json(client, &format!("/data/mainnet/c/{id}.json")).await?;
    let expected = expected_from_coin(id, &coin)?;
    let events = fetch_events(client, id, &expected).await?;
    Ok(Archive {
        version: VERSION,
        id: id.to_owned(),
        expected,
        events,
        cursor: 0,
        outputs: BTreeMap::new(),
        complete: false,
    })
}
async fn read_tx(
    client: reqwest::Client,
    id: String,
    event: TimelineEvent,
) -> Result<TxCells, String> {
    let doc = get_json(&client, &format!("/data/mainnet/tx/{}.json", event.txid)).await?;
    parse_tx_cells(&id, &event, &doc)
}
async fn next_batch(client: &reqwest::Client, ar: &Archive) -> Result<Vec<TxCells>, String> {
    let until = ar.cursor.saturating_add(STEP_EVENTS).min(ar.events.len());
    let mut result = Vec::new();
    for block in ar.events[ar.cursor..until].chunks(PARALLEL) {
        let mut tasks = tokio::task::JoinSet::new();
        for event in block {
            tasks.spawn(read_tx(client.clone(), ar.id.clone(), event.clone()));
        }
        while let Some(res) = tasks.join_next().await {
            let row = res.map_err(|_| "KCV_ARCHIVE_WORKER_PANICKED".to_owned())??;
            result.push(row);
        }
        // Bound pressure on the public service even on low-latency responses.
        tokio::time::sleep(Duration::from_millis(850)).await;
    }
    result.sort_by_key(|r| r.seq);
    if result.len() != until - ar.cursor {
        return Err("KCV_ARCHIVE_BATCH_MISSING_RESPONSE".into());
    }
    Ok(result)
}

#[tauri::command]
pub async fn kgw_kcv_archive_advance_v1(
    app: AppHandle,
    request: ArchiveRequest,
) -> Result<ArchiveProgress, String> {
    let id = checked_id(&request.covenant_id)?;
    if !request.use_public_indexer {
        return Err("KCV_ARCHIVE_EXPLICIT_EXTERNAL_CONSENT_REQUIRED".into());
    }
    let _guard = lock()
        .try_lock()
        .map_err(|_| "KCV_ARCHIVE_ANOTHER_REQUEST_RUNNING".to_owned())?;
    let root = cache_root(&app)?;
    let net = client()?;
    let ar = match read_archive(&root, &id)? {
        Some(ar) => ar,
        None => {
            let ar = new_archive(&net, &id).await?;
            save_archive(&root, &ar)?;
            ar
        }
    };
    if ar.complete {
        return Ok(progress(&ar));
    }
    // Every step is an explicit, cancellable frontend request (max 30 tx).
    // No detached worker or recurring task survives a closed tab.
    let mut candidate = ar.clone();
    for tx in next_batch(&net, &ar).await? {
        apply_tx(&mut candidate, &tx)?;
    }
    if candidate.cursor == candidate.events.len() {
        // Fail closed on a moving source or reorg. Never call a partial output set complete.
        let current = get_json(&net, &format!("/data/mainnet/c/{id}.json")).await?;
        let source = expected_from_coin(&id, &current)?;
        if source.event_count != candidate.expected.event_count
            || source.utxo_count != candidate.expected.utxo_count
            || source.live_utxos != candidate.expected.live_utxos
            || source.live_value != candidate.expected.live_value
            || source.last_activity_daa != candidate.expected.last_activity_daa
            || source.genesis_txid != candidate.expected.genesis_txid
        {
            return Err("KCV_ARCHIVE_SOURCE_MOVED_DURING_RECONSTRUCTION".into());
        }
        candidate = finalize(candidate)?;
    }
    save_archive(&root, &candidate)?;
    Ok(progress(&candidate))
}

#[tauri::command]
pub fn kgw_kcv_archive_status_v1(app: AppHandle, request: ArchiveRequest) -> Result<Value, String> {
    let id = checked_id(&request.covenant_id)?;
    let root = cache_root(&app)?;
    match read_archive(&root, &id)? {
        Some(archive) => Ok(json!(progress(&archive))),
        None => Ok(json!({
            "state":"NOT_STARTED",
            "covenant_id":id,
            "coverage":"NO_LOCAL_HISTORY_CACHE; NO_NETWORK_REQUEST_MADE"
        })),
    }
}

#[tauri::command]
pub fn kgw_kcv_archive_page_v1(
    app: AppHandle,
    request: ArchivePageRequest,
) -> Result<Value, String> {
    let id = checked_id(&request.covenant_id)?;
    let root = cache_root(&app)?;
    let archive = read_archive(&root, &id)?.ok_or("KCV_ARCHIVE_NO_SNAPSHOT_AVAILABLE")?;
    if !archive.complete {
        return Err("KCV_ARCHIVE_INCOMPLETE_CANNOT_SHOW_FULL_HISTORY".into());
    }
    let filter = request.filter.as_str();
    if !matches!(filter, "all" | "live" | "spent" | "") {
        return Err("KCV_ARCHIVE_FILTER_INVALID".into());
    }
    let mut rows = archive
        .outputs
        .values()
        .filter(|o| match filter {
            "live" => o.live,
            "spent" => !o.live,
            _ => true,
        })
        .collect::<Vec<_>>();
    rows.sort_by(|a, b| (a.created_seq, &a.outpoint).cmp(&(b.created_seq, &b.outpoint)));
    let total = rows.len();
    if request.offset > total {
        return Err("KCV_ARCHIVE_PAGE_OFFSET_OUT_OF_RANGE".into());
    }
    let selected = rows
        .iter()
        .skip(request.offset)
        .take(OUTPUT_PAGE)
        .map(|r| {
            json!({
                "outpoint":r.outpoint,"value":r.value,
                "live":r.live,"covenant_id":id,
                "template":r.template,"spent_by_txid":r.spent_by,
                "created_seq":r.created_seq
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({
        "state":"SOURCE_RECONCILED",
        "covenant_id":id,
        "offset":request.offset,
        "limit":OUTPUT_PAGE,
        "total":total,
        "expected_total":archive.expected.utxo_count,
        "live_outputs":archive.expected.live_utxos,
        "snapshot_last_activity_daa":archive.expected.last_activity_daa,
        "rows":selected,
        "coverage":"ALL_EVENTS_REPLAYED; KASCOV_SOURCE_RECONCILED; NOT_INDEPENDENT_CONSENSUS_VERIFIED",
    }))
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configured_kcv_cache_root_isolated_and_legacy_stable() {
        let legacy = std::env::temp_dir().join("kcv-legacy-reference");
        let isolated = std::env::temp_dir().join("kcv-rc4-isolated-reference");
        let configured = cache_parent_with_override(&legacy, Some(isolated.as_os_str())).unwrap();
        assert_eq!(configured, isolated);
        assert_ne!(configured, legacy);
        assert_eq!(cache_parent_with_override(&legacy, None).unwrap(), legacy);
    }

    #[test]
    fn explicit_empty_and_relative_kcv_cache_roots_fail_closed() {
        let legacy = std::env::temp_dir().join("kcv-legacy-reference");
        assert_eq!(
            cache_parent_with_override(&legacy, Some(std::ffi::OsStr::new(""))).unwrap_err(),
            "KCV_ARCHIVE_EMPTY_EXPLICIT_DATA_ROOT"
        );
        assert_eq!(
            cache_parent_with_override(&legacy, Some(std::ffi::OsStr::new("..\\owner.sqlite"))).unwrap_err(),
            "KCV_ARCHIVE_EXPLICIT_DATA_ROOT_NOT_ABSOLUTE"
        );
    }

    #[test]
    fn unsafe_absolute_kcv_cache_root_is_rejected() {
        let legacy = std::env::temp_dir().join("kcv-legacy-reference");
        let invalid = std::env::temp_dir().join("bad\"data");
        assert_eq!(
            cache_parent_with_override(&legacy, Some(invalid.as_os_str())).unwrap_err(),
            "KCV_ARCHIVE_UNSAFE_EXPLICIT_DATA_ROOT"
        );
    }

    fn small() -> Archive {
        let id = "a".repeat(64);
        Archive {
            version: VERSION,
            id: id.clone(),
            expected: Expected {
                event_count: 2,
                utxo_count: 2,
                live_utxos: 1,
                live_value: 20,
                last_activity_daa: Some(42),
                genesis_txid: "b".repeat(64),
                sample: vec![SampleOutput {
                    outpoint: format!("{}:0", "b".repeat(64)),
                    value: 10,
                    live: false,
                }],
            },
            events: vec![
                TimelineEvent {
                    seq: 0,
                    txid: "b".repeat(64),
                    accepting_daa: Some(40),
                },
                TimelineEvent {
                    seq: 1,
                    txid: "c".repeat(64),
                    accepting_daa: Some(42),
                },
            ],
            cursor: 0,
            outputs: BTreeMap::new(),
            complete: false,
        }
    }
    #[test]
    fn replay_counts_unique_outpoints_and_spends_exactly() {
        let mut ar = small();
        apply_tx(
            &mut ar,
            &TxCells {
                seq: 0,
                txid: "b".repeat(64),
                created: vec![Output {
                    outpoint: format!("{}:0", "b".repeat(64)),
                    value: 10,
                    live: true,
                    spent_by: None,
                    template: None,
                    created_seq: 0,
                }],
                spent: vec![],
            },
        )
        .unwrap();
        apply_tx(
            &mut ar,
            &TxCells {
                seq: 1,
                txid: "c".repeat(64),
                created: vec![Output {
                    outpoint: format!("{}:0", "c".repeat(64)),
                    value: 20,
                    live: true,
                    spent_by: None,
                    template: None,
                    created_seq: 1,
                }],
                spent: vec![(format!("{}:0", "b".repeat(64)), Some(10))],
            },
        )
        .unwrap();
        let ready = finalize(ar).unwrap();
        assert!(ready.complete);
        assert_eq!(ready.outputs.len(), 2);
        assert_eq!(ready.outputs.values().filter(|o| o.live).count(), 1);
        let packed = encode_archive(&ready).unwrap();
        assert!(decode_archive(&packed, &ready.id).unwrap().complete);
        let mut tampered = packed;
        if let Some(b) = tampered.iter_mut().find(|byte| **byte == b'0') {
            *b = b'9';
        }
        assert!(decode_archive(&tampered, &ready.id).is_err());
    }
    #[test]
    fn unexpected_outpoints_or_duplicate_spends_fail_closed() {
        let mut ar = small();
        let err = apply_tx(
            &mut ar,
            &TxCells {
                seq: 0,
                txid: "b".repeat(64),
                created: vec![],
                spent: vec![("d".repeat(64) + ":0", Some(1))],
            },
        )
        .unwrap_err();
        assert_eq!(err, "KCV_ARCHIVE_SPENT_OUTPOINT_NOT_SEEN");
        assert_eq!(ar.cursor, 0);
        assert!(checked_outpoint(&("a".repeat(64) + ":1")));
        assert!(!checked_outpoint("../owner.sqlite"));
    }
    #[test]
    fn provider_transaction_matches_event_and_covenant_strictly() {
        let ar = small();
        let event = &ar.events[0];
        let raw = json!({"txid":event.txid,"covenant_id":ar.id,
            "events":[{"seq":0,"covenant_id":ar.id}],
            "accepting_daa":40,
            "cells":{"created":[{"covenant_id":ar.id,"index":0,"value":10}],
                "spent":[]}
        });
        assert_eq!(
            parse_tx_cells(&ar.id, event, &raw).unwrap().created.len(),
            1
        );
        let mut corrupted = raw;
        corrupted["events"][0]["seq"] = json!(100);
        assert!(parse_tx_cells(&ar.id, event, &corrupted).is_err());
    }
    #[test]
    fn real_public_evidence_replay_when_explicitly_supplied() {
        let (Ok(ref_path), Ok(events_path), Ok(rows_path)) = (
            std::env::var("KCV_ARCHIVE_REFERENCE"),
            std::env::var("KCV_ARCHIVE_EVENTS"),
            std::env::var("KCV_ARCHIVE_EVIDENCE"),
        ) else {
            return;
        };
        let ref_doc: Value = serde_json::from_slice(&fs::read(ref_path).unwrap()).unwrap();
        let id = ref_doc["covenant_id"].as_str().unwrap().to_owned();
        let expected = expected_from_coin(&id, &ref_doc).unwrap();
        let raw_events: Vec<Value> =
            serde_json::from_slice(&fs::read(events_path).unwrap()).unwrap();
        let events = raw_events
            .iter()
            .map(|e| TimelineEvent {
                seq: e["seq"].as_u64().unwrap(),
                txid: e["txid"].as_str().unwrap().to_owned(),
                accepting_daa: e["accepting_daa"].as_u64(),
            })
            .collect::<Vec<_>>();
        let mut ar = Archive {
            version: VERSION,
            id: id.clone(),
            expected,
            events,
            cursor: 0,
            outputs: BTreeMap::new(),
            complete: false,
        };
        let raw = fs::read_to_string(rows_path).unwrap();
        let mut records = raw
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .collect::<Vec<_>>();
        records.sort_by_key(|v| v["seq"].as_u64().unwrap());
        for row in records {
            assert!(row.get("error").is_none());
            let txid = row["txid"].as_str().unwrap();
            let seq = row["seq"].as_u64().unwrap();
            let created = row["created"]
                .as_array()
                .unwrap()
                .iter()
                .map(|o| Output {
                    outpoint: o["outpoint"].as_str().unwrap().to_owned(),
                    value: o["value"].as_u64().unwrap(),
                    live: true,
                    spent_by: None,
                    template: o["template"].as_str().map(str::to_owned),
                    created_seq: seq,
                })
                .collect();
            let spent = row["spent"]
                .as_array()
                .unwrap()
                .iter()
                .map(|o| {
                    (
                        o["outpoint"].as_str().unwrap().to_owned(),
                        o["value"].as_u64(),
                    )
                })
                .collect();
            apply_tx(
                &mut ar,
                &TxCells {
                    seq,
                    txid: txid.to_owned(),
                    created,
                    spent,
                },
            )
            .unwrap();
        }
        let ready = finalize(ar).unwrap();
        assert_eq!(ready.outputs.len(), 4256);
        assert_eq!(ready.outputs.values().filter(|o| o.live).count(), 209);
    }
}
