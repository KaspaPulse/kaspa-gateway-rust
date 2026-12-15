use crate::{
    errors::*,
    jsonrpc_event::{JsonRpcEvent, JsonRpcResponse},
    kaspaapi::NODE_STATUS,
    kgw_block_policy::{SubmissionOutcome, classify_report, observe_blue, try_confirmation_slot},
    log_colors::LogColors,
    mining_state::{GetMiningState, meets_issued_target},
    prom::*,
    stratum_context::StratumContext,
};

#[cfg(feature = "rkstratum_cpu_miner")]
use crate::rkstratum_cpu_miner::InternalMinerMetrics;
use kaspa_consensus_core::block::Block;
// kaspa_pow used inline for PoW validation
use num_bigint::BigUint;
use num_traits::{ToPrimitive, Zero};
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde_json::Value;
use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tracing::{debug, error, info, warn};

#[allow(dead_code)]
const VAR_DIFF_THREAD_SLEEP: u64 = 10;
#[allow(dead_code)]
const WORK_WINDOW: u64 = 80;
const STATS_PRUNE_INTERVAL: Duration = Duration::from_secs(60);
const STATS_PRINT_INTERVAL: Duration = Duration::from_secs(10);
const BLOCK_CONFIRM_RETRY_DELAY: Duration = Duration::from_secs(2);
const BLOCK_CONFIRM_MAX_ATTEMPTS: usize = 30;

// VarDiff tunables
const VARDIFF_MIN_ELAPSED_SECS: f64 = 30.0;
const VARDIFF_MAX_ELAPSED_SECS_NO_SHARES: f64 = 90.0;
const VARDIFF_MIN_SHARES: f64 = 3.0;
const VARDIFF_LOWER_RATIO: f64 = 0.75; // below this => decrease diff
const VARDIFF_UPPER_RATIO: f64 = 1.25; // above this => increase diff
const VARDIFF_MAX_STEP_UP: f64 = 2.0; // max 2x per adjustment tick
const VARDIFF_MAX_STEP_DOWN: f64 = 0.5; // max -50% per adjustment tick

fn vardiff_pow2_clamp_towards(current: f64, next: f64) -> f64 {
    if !next.is_finite() || next <= 0.0 {
        return 1.0;
    }

    let exp = if next >= current { next.log2().ceil() } else { next.log2().floor() };
    let clamped = 2_f64.powi(exp as i32);
    if clamped < 1.0 { 1.0 } else { clamped }
}

fn vardiff_compute_next_diff(current: f64, shares: f64, elapsed_secs: f64, expected_spm: f64, clamp_pow2: bool) -> Option<f64> {
    if !current.is_finite() || current <= 0.0 {
        return None;
    }
    if !elapsed_secs.is_finite() || elapsed_secs <= 0.0 {
        return None;
    }

    if shares == 0.0 && elapsed_secs >= VARDIFF_MAX_ELAPSED_SECS_NO_SHARES {
        let mut next = current * VARDIFF_MAX_STEP_DOWN;
        if next < 1.0 {
            next = 1.0;
        }
        if clamp_pow2 {
            next = vardiff_pow2_clamp_towards(current, next);
        }
        return if (next - current).abs() > f64::EPSILON { Some(next) } else { None };
    }

    if elapsed_secs < VARDIFF_MIN_ELAPSED_SECS || shares < VARDIFF_MIN_SHARES {
        return None;
    }

    let observed_spm = (shares / elapsed_secs) * 60.0;
    let ratio = observed_spm / expected_spm.max(1.0);
    if !ratio.is_finite() || ratio <= 0.0 {
        return None;
    }
    if ratio > VARDIFF_LOWER_RATIO && ratio < VARDIFF_UPPER_RATIO {
        return None;
    }

    let step = ratio.sqrt().clamp(VARDIFF_MAX_STEP_DOWN, VARDIFF_MAX_STEP_UP);
    let mut next = current * step;
    if next < 1.0 {
        next = 1.0;
    }
    if clamp_pow2 {
        next = vardiff_pow2_clamp_towards(current, next);
    }

    let rel_change = (next - current).abs() / current.max(1.0);
    if rel_change < 0.10 {
        return None;
    }
    if (next - current).abs() > f64::EPSILON { Some(next) } else { None }
}

pub fn average_worker_spm(sum_spm: f64, worker_count: usize) -> f64 {
    if worker_count == 0 { 0.0 } else { sum_spm / worker_count as f64 }
}

struct StatsPrinterEntry {
    inst_short: String,
    target_spm: f64,
    start: Instant,
    stats: Arc<Mutex<HashMap<String, WorkStats>>>,
    overall: Arc<WorkStats>,
}

// Each instance owns its registration, even if a different instance is
// currently printing the combined table. Drop also runs on task cancellation.
struct PrinterRegistration(Arc<Mutex<HashMap<String, WorkStats>>>);

impl Drop for PrinterRegistration {
    fn drop(&mut self) {
        let mut registry = STATS_PRINTER_REGISTRY.lock();
        registry.retain(|e| !Arc::ptr_eq(&e.stats, &self.0));
        STATS_PRINTER_STARTED.store(!registry.is_empty(), Ordering::Release);
    }
}

static STATS_PRINTER_REGISTRY: Lazy<Mutex<Vec<StatsPrinterEntry>>> = Lazy::new(|| Mutex::new(Vec::new()));
pub static STATS_PRINTER_STARTED: AtomicBool = AtomicBool::new(false);

#[cfg(feature = "rkstratum_cpu_miner")]
pub static RKSTRATUM_CPU_MINER_METRICS: Lazy<parking_lot::Mutex<Option<Arc<InternalMinerMetrics>>>> =
    Lazy::new(|| parking_lot::Mutex::new(None));

#[cfg(feature = "rkstratum_cpu_miner")]
pub fn set_rkstratum_cpu_miner_metrics(metrics: Arc<InternalMinerMetrics>) {
    *RKSTRATUM_CPU_MINER_METRICS.lock() = Some(metrics);
}

#[derive(Clone)]
pub struct WorkStats {
    pub blocks_found: Arc<Mutex<i64>>,
    pub shares_found: Arc<Mutex<i64>>,
    pub shares_diff: Arc<Mutex<f64>>,
    pub stale_shares: Arc<Mutex<i64>>,
    pub invalid_shares: Arc<Mutex<i64>>,
    pub worker_name: Arc<Mutex<String>>,
    pub start_time: Instant,
    pub last_share: Arc<Mutex<Instant>>,
    pub var_diff_start_time: Arc<Mutex<Option<Instant>>>,
    pub var_diff_shares_found: Arc<Mutex<i64>>,
    pub var_diff_window: Arc<Mutex<usize>>,
    pub min_diff: Arc<Mutex<f64>>,
}

impl WorkStats {
    pub fn new(worker_name: String) -> Self {
        Self {
            blocks_found: Arc::new(Mutex::new(0)),
            shares_found: Arc::new(Mutex::new(0)),
            shares_diff: Arc::new(Mutex::new(0.0)),
            stale_shares: Arc::new(Mutex::new(0)),
            invalid_shares: Arc::new(Mutex::new(0)),
            worker_name: Arc::new(Mutex::new(worker_name)),
            start_time: Instant::now(),
            last_share: Arc::new(Mutex::new(Instant::now())),
            var_diff_start_time: Arc::new(Mutex::new(None)),
            var_diff_shares_found: Arc::new(Mutex::new(0)),
            var_diff_window: Arc::new(Mutex::new(0)),
            min_diff: Arc::new(Mutex::new(0.0)),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DuplicateSubmitOutcome {
    InFlight,
    Accepted,
    LowDiff,
    Bad,
    Unavailable,
    Unknown,
}

// Request identity is useful for replaying a response to the same request,
// but cannot be used as proof identity (job IDs are connection-local).
#[derive(Clone, PartialEq, Eq, Hash)]
struct WireSubmitKey {
    worker: String,
    template: kaspa_hashes::Hash,
    timestamp: u64,
    job_id: u64,
    nonce: u64,
}

// Both kinds share one bounded cache. Reserve Validated using the consensus
// header hash of the job that actually passed PoW, never the submitted ID.
#[derive(Clone, PartialEq, Eq, Hash)]
enum SubmitKey {
    Wire(WireSubmitKey),
    Validated(kaspa_hashes::Hash),
}

fn nonce_digits(raw: &str) -> Result<&str, &'static str> {
    let digits = raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X")).unwrap_or(raw);
    if digits.is_empty() || digits.len() > 16 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("expected 1 to 16 hexadecimal nonce digits");
    }
    Ok(digits)
}

struct DuplicateSubmitEntry {
    completed_at: Option<Instant>,
    outcome: DuplicateSubmitOutcome,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReserveError {
    Duplicate(DuplicateSubmitOutcome),
    Capacity,
}

struct DuplicateSubmitGuard {
    ttl: Duration,
    max_entries: usize,
    entries: HashMap<SubmitKey, DuplicateSubmitEntry>,
    // Only completed entries enter this FIFO, in completion order.
    // Active reservations are not evictable, even across TTL or saturation.
    order: VecDeque<SubmitKey>,
}

impl DuplicateSubmitGuard {
    fn new(ttl: Duration, max_entries: usize) -> Self {
        Self { ttl, max_entries, entries: HashMap::new(), order: VecDeque::new() }
    }

    fn prune(&mut self, now: Instant) {
        while let Some(front) = self.order.front() {
            let expired = match self.entries.get(front) {
                Some(e) => e.completed_at.and_then(|ts| now.checked_duration_since(ts)).is_some_and(|age| age > self.ttl),
                None => true,
            };
            if !expired {
                break;
            }
            if let Some(key) = self.order.pop_front() {
                self.entries.remove(&key);
            }
        }
    }

    fn reserve(&mut self, key: SubmitKey, now: Instant) -> Result<(), ReserveError> {
        self.prune(now);
        if let Some(e) = self.entries.get(&key) {
            return Err(ReserveError::Duplicate(e.outcome));
        }
        // Preserve the duplicate guarantee within the configured retention
        // window. Under saturation, deny new work rather than lose identity.
        if self.entries.len() >= self.max_entries {
            return Err(ReserveError::Capacity);
        }
        self.entries.insert(key, DuplicateSubmitEntry { completed_at: None, outcome: DuplicateSubmitOutcome::InFlight });
        Ok(())
    }

    fn complete(&mut self, key: &SubmitKey, now: Instant, outcome: DuplicateSubmitOutcome) {
        if outcome == DuplicateSubmitOutcome::InFlight {
            return;
        }
        if let Some(e) = self.entries.get_mut(key) {
            if e.completed_at.is_some() {
                return;
            }
            e.completed_at = Some(now);
            e.outcome = outcome;
            self.order.push_back(key.clone());
        }
        self.prune(now);
    }
}

// A cancelled or unwound async submit may already have reached the node.
// Keep that identity as Unknown for the full retention period. Never infer
// a rejection, acceptance, or permission to retry from cancellation alone.
struct SubmitReservation {
    guard: Arc<Mutex<DuplicateSubmitGuard>>,
    key: SubmitKey,
    finished: bool,
}

impl SubmitReservation {
    fn acquire(guard: &Arc<Mutex<DuplicateSubmitGuard>>, key: SubmitKey) -> Result<Self, ReserveError> {
        guard.lock().reserve(key.clone(), Instant::now())?;
        Ok(Self { guard: Arc::clone(guard), key, finished: false })
    }

    // Called only before the validated work reservation is acquired, on
    // duplicate/capacity rejection. No RPC or credit can have occurred.
    // Release the wire-only entry so aliases cannot fill the cache forever.
    fn release_unprocessed_wire(&mut self) {
        if self.finished || !matches!(self.key, SubmitKey::Wire(_)) {
            return;
        }
        let mut guard = self.guard.lock();
        if guard.entries.get(&self.key).is_some_and(|e| e.completed_at.is_none()) {
            guard.entries.remove(&self.key);
        }
        self.finished = true;
    }

    fn finish(&mut self, outcome: DuplicateSubmitOutcome) {
        if !self.finished && outcome != DuplicateSubmitOutcome::InFlight {
            // Read the clock under the lock to preserve completion FIFO order.
            let mut guard = self.guard.lock();
            guard.complete(&self.key, Instant::now(), outcome);
            self.finished = true;
        }
    }
}

impl Drop for SubmitReservation {
    fn drop(&mut self) {
        self.finish(DuplicateSubmitOutcome::Unknown);
    }
}

pub struct ShareHandler {
    #[allow(dead_code)]
    tip_blue_score: Arc<Mutex<u64>>,
    stats: Arc<Mutex<HashMap<String, WorkStats>>>,
    overall: Arc<WorkStats>,
    instance_id: String, // Instance identifier for logging
    duplicate_submit_guard: Arc<Mutex<DuplicateSubmitGuard>>,
}

impl ShareHandler {
    pub fn new(instance_id: String) -> Self {
        Self {
            tip_blue_score: Arc::new(Mutex::new(0)),
            stats: Arc::new(Mutex::new(HashMap::new())),
            overall: Arc::new(WorkStats::new("overall".to_string())),
            instance_id,
            duplicate_submit_guard: Arc::new(Mutex::new(DuplicateSubmitGuard::new(Duration::from_secs(180), 50_000))),
        }
    }

    fn log_prefix(&self) -> String {
        format!("[{}]", self.instance_id)
    }

    fn worker_prom_context(&self, ctx: &StratumContext, miner: &str) -> crate::prom::WorkerContext {
        crate::prom::WorkerContext::from_stratum(&self.instance_id, ctx, miner)
    }

    fn workstats_session_start_unix(stats: &WorkStats) -> f64 {
        let now_unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs_f64();
        now_unix - stats.start_time.elapsed().as_secs_f64()
    }

    fn sync_worker_prom_session(&self, ctx: &StratumContext, stats: &WorkStats) {
        if ctx.wallet_addr.lock().is_empty() {
            return;
        }
        let worker = self.worker_prom_context(ctx, "");
        ensure_worker_session_metrics(&worker, Self::workstats_session_start_unix(stats));
    }

    /// Return in-memory stats for a worker when already registered (authorize/submit lifecycle).
    fn get_stats_if_exists(&self, ctx: &StratumContext) -> Option<WorkStats> {
        let worker_id = ctx.effective_worker_name();
        self.stats.lock().get(&worker_id).cloned()
    }

    fn current_stratum_diff(ctx: &StratumContext) -> f64 {
        GetMiningState(ctx).stratum_diff().map(|d| d.diff_value).unwrap_or(0.0)
    }

    pub fn get_create_stats(&self, ctx: &StratumContext) -> WorkStats {
        let worker_id = ctx.effective_worker_name();

        let stats = {
            let mut stats_map = self.stats.lock();

            if let Some(stats) = stats_map.get(&worker_id) {
                stats.clone()
            } else {
                let stats = WorkStats::new(worker_id.clone());
                // Seed per-worker displayed diff from current mining state so recreated
                // entries do not start at 0.0 and get stuck in terminal/UI.
                let seeded_diff = GetMiningState(ctx).stratum_diff().map(|d| d.diff_value).unwrap_or(0.0);
                if seeded_diff > 0.0 {
                    *stats.min_diff.lock() = seeded_diff;
                }
                stats_map.insert(worker_id.clone(), stats.clone());
                stats
            }
        };

        self.sync_worker_prom_session(ctx, &stats);
        stats
    }

    /// Gate both network submission and ordinary share accounting on the
    /// actual validated header. No lock crosses the response await.
    async fn reserve_validated_work(
        &self,
        ctx: &StratumContext,
        id: Option<Value>,
        request: &mut SubmitReservation,
        header_hash: kaspa_hashes::Hash,
    ) -> Result<Option<SubmitReservation>, Box<dyn std::error::Error + Send + Sync>> {
        match SubmitReservation::acquire(&self.duplicate_submit_guard, SubmitKey::Validated(header_hash)) {
            Ok(work) => Ok(Some(work)),
            Err(error) => {
                request.release_unprocessed_wire();
                match error {
                    ReserveError::Capacity => {
                        ctx.reply(JsonRpcResponse::error(id, 20, "Share processing capacity reached", None)).await?;
                    }
                    ReserveError::Duplicate(DuplicateSubmitOutcome::Unknown) => {
                        ctx.reply(JsonRpcResponse::error(id, 20, "Previous submission outcome unknown", None)).await?;
                    }
                    ReserveError::Duplicate(DuplicateSubmitOutcome::Unavailable) => {
                        ctx.reply(JsonRpcResponse::error(id, 20, "Node unavailable for previous submission", None)).await?;
                    }
                    ReserveError::Duplicate(_) => ctx.reply_dupe_share(id).await?,
                }
                Ok(None)
            }
        }
    }

    pub async fn handle_submit(
        &self,
        ctx: Arc<StratumContext>,
        event: JsonRpcEvent,
        kaspa_api: Arc<dyn KaspaApiTrait + Send + Sync>,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let prefix = self.log_prefix();
        debug!(client_id = ?ctx.id(), "[SUBMIT] Received");
        debug!("{} [SUBMIT] event_id_present={}", prefix, event.id.is_some());
        debug!("{} [SUBMIT] Params count: {}", prefix, event.params.len());

        // Missing authorization is distinct from an expired job. Do not consult the
        // job ring or touch wallet statistics until the handshake has completed.
        if ctx.wallet_addr.lock().is_empty() {
            ctx.reply(crate::jsonrpc_event::JsonRpcResponse::error(event.id, 24, "Unauthorized worker", None)).await?;
            return Err("submit requires authorization".into());
        }

        // Resolve only the submitted ID. Enumerating the entire ring on
        // every request adds allocations and contention even with tracing off.
        let state = GetMiningState(&ctx);

        // Validate submit
        // Different miners use different parameter layouts:
        // - ASIC-style (3 params): [address.name, job_id, nonce]
        // - EthereumStratum-style (5 params, e.g. lolMiner): [address.name, job_id, extranonce2, ntime, nonce]
        // We get the address from authorize, but we can optionally validate params[0] if present.
        if event.params.len() < 3 {
            error!("{} [SUBMIT] ERROR: Expected at least 3 params, got {}", prefix, event.params.len());
            let wallet_addr = ctx.wallet_addr.lock().clone();
            record_worker_error(&self.instance_id, &wallet_addr, ErrorShortCode::BadDataFromMiner.as_str());
            return Err("malformed event, expected at least 3 params".into());
        }

        // The authorized context owns identity. Never log the raw submit identity.
        let job_id = match &event.params[1] {
            serde_json::Value::String(s) => s.parse::<u64>().map_err(|e| format!("job id is not parsable as a number: {}", e))?,
            serde_json::Value::Number(n) => {
                debug!("[SUBMIT] Job ID is number: {}", n);
                n.as_u64().ok_or("job id number is out of range")?
            }
            _ => {
                error!("[SUBMIT] Job ID must be a string or number");
                return Err("job id must be a string or number".into());
            }
        };

        debug!("[SUBMIT] Parsed job_id: {}", job_id);

        // Get current job counter for debugging
        let job = state.get_job_with_difficulty(job_id);
        let current_counter = state.current_job_counter();
        let prefix = self.log_prefix();
        let (job, difficulty) = match job {
            Some(j) => {
                debug!("{} [SUBMIT] Found job ID {} (current counter: {})", prefix, job_id, current_counter);
                j
            }
            None => {
                // Stale/unknown IDs never enter PoW validation or credit.
                warn!("[SUBMIT] Exact job ID {} not retained (current counter: {})", job_id, current_counter);
                let wallet_addr = ctx.wallet_addr.lock().clone();
                record_worker_error(&self.instance_id, &wallet_addr, ErrorShortCode::MissingJob.as_str());
                ctx.reply_stale_share(event.id.clone()).await?;
                return Ok(());
            }
        };

        // Choose nonce param index based on miner param layout.
        // - 3 params: nonce is params[2]
        // - 5+ params: nonce is params[4] for EthereumStratum-style miners (and generally last param)
        let nonce_param_idx = if event.params.len() >= 5 { 4 } else { 2 };
        let nonce_str = event.params[nonce_param_idx].as_str().ok_or("nonce must be a string")?;

        let nonce_str = nonce_digits(nonce_str)?;
        debug!(digits = nonce_str.len(), "[SUBMIT] Parsed nonce length");

        // Add extranonce if enabled
        let mut final_nonce_str = nonce_str.to_owned();
        {
            let extranonce = ctx.extranonce.lock();
            if !extranonce.is_empty() {
                let extranonce_val = extranonce.clone();

                let extranonce2_len = 16usize.checked_sub(extranonce_val.len()).ok_or("invalid extranonce length")?;

                // Only prepend extranonce if nonce is shorter than expected
                if nonce_str.len() <= extranonce2_len {
                    // Format with zero-padding on the right
                    final_nonce_str = format!("{}{:0>width$}", extranonce_val, nonce_str, width = extranonce2_len);
                }
            }
        } // extranonce guard is dropped here

        let nonce_val = {
            let prefix = self.log_prefix();
            u64::from_str_radix(&final_nonce_str, 16).map_err(|e| {
                error!("{} [SUBMIT] Invalid hexadecimal nonce", prefix);
                format!("failed parsing noncestr: {}", e)
            })?
        };

        let worker_id = ctx.effective_worker_name();
        let submit_key = SubmitKey::Wire(WireSubmitKey {
            worker: worker_id,
            template: job.pre_pow_hash,
            timestamp: job.block.header.timestamp,
            job_id,
            nonce: nonce_val,
        });

        let mut reservation = match SubmitReservation::acquire(&self.duplicate_submit_guard, submit_key) {
            Ok(reservation) => reservation,
            Err(ReserveError::Capacity) => {
                ctx.reply(JsonRpcResponse::error(event.id.clone(), 20, "Share processing capacity reached", None)).await?;
                return Ok(());
            }
            Err(ReserveError::Duplicate(outcome)) => {
                match outcome {
                    DuplicateSubmitOutcome::InFlight => ctx.reply_dupe_share(event.id.clone()).await?,
                    DuplicateSubmitOutcome::Accepted => {
                        ctx.reply(JsonRpcResponse { id: event.id.clone(), result: Some(serde_json::Value::Bool(true)), error: None })
                            .await?;
                    }
                    DuplicateSubmitOutcome::LowDiff => {
                        if let Some(id) = &event.id {
                            ctx.reply_low_diff_share(id).await?;
                        }
                    }
                    DuplicateSubmitOutcome::Bad => ctx.reply_bad_share(event.id.clone()).await?,
                    DuplicateSubmitOutcome::Unavailable => {
                        ctx.reply(JsonRpcResponse::error(event.id.clone(), 20, "Node unavailable for previous submission", None)).await?;
                    }
                    DuplicateSubmitOutcome::Unknown => {
                        ctx.reply(JsonRpcResponse::error(event.id.clone(), 20, "Previous submission outcome unknown", None)).await?;
                    }
                }
                return Ok(());
            }
        };

        // PoW validation with job ID workaround
        // Go validates the submitted job first, then tries previous jobs if share doesn't meet pool difficulty
        // This workaround handles IceRiver/Bitmain ASICs that submit jobs with incorrect IDs
        let mut current_job_id = job_id;
        let mut current_job = job;
        let mut issued_difficulty = difficulty;
        let mut validated_work: Option<SubmitReservation> = None;
        let mut invalid_share = false;
        let mut pow_passed;
        let mut pow_value;
        let max_jobs = state.max_jobs() as u64;

        debug!("[SUBMIT] Starting PoW validation for job_id: {} (max_jobs: {})", current_job_id, max_jobs);

        loop {
            // DIAGNOSTIC: Run full diagnostic on first share
            static DIAGNOSTIC_RUN: std::sync::Once = std::sync::Once::new();
            let header = &current_job.block.header;
            let mut header_clone = (**header).clone();

            DIAGNOSTIC_RUN.call_once(|| {
                debug!("{}", LogColors::block("===== RUNNING POW DIAGNOSTIC ====="));
                crate::pow_diagnostic::diagnose_pow_issue(&header_clone, nonce_val);
                debug!("{}", LogColors::block("===== DIAGNOSTIC COMPLETE ====="));
            });

            // DEBUG: Compare what we sent to ASIC vs what we're validating (moved to debug level)
            debug!("{} {}", LogColors::validation("[DEBUG]"), LogColors::label("===== VALIDATION DEBUG ====="));
            debug!(
                "{} {} {}",
                LogColors::validation("[DEBUG]"),
                LogColors::label("Job we sent to ASIC:"),
                format!("job_id={}, timestamp={}", current_job_id, current_job.block.header.timestamp)
            );
            debug!(
                "{} {} {}",
                LogColors::validation("[DEBUG]"),
                LogColors::label("ASIC submitted:"),
                format!("job_id={}, nonce=0x{:x}", current_job_id, nonce_val)
            );
            debug!(
                "{} {} {}",
                LogColors::validation("[DEBUG]"),
                LogColors::label("Header we're validating:"),
                format!("timestamp={}, nonce={}, bits=0x{:08x}", header_clone.timestamp, header_clone.nonce, header_clone.bits)
            );

            // Set the nonce in the header
            header_clone.nonce = nonce_val;

            debug!(
                "{} {} {}",
                LogColors::validation("[DEBUG]"),
                LogColors::label("After setting nonce:"),
                format!("timestamp={}, nonce=0x{:x}, bits=0x{:08x}", header_clone.timestamp, header_clone.nonce, header_clone.bits)
            );

            // Use kaspa_pow::State for PoW validation against the header's compact bits target.
            use kaspa_pow::State as PowState;
            let pow_state = PowState::new(&header_clone);
            let (check_passed, pow_value_uint256) = pow_state.check_pow(nonce_val);

            // Convert Uint256 to BigUint for comparison
            pow_value = BigUint::from_bytes_be(&pow_value_uint256.to_be_bytes());

            debug!(
                "{} {} {}",
                LogColors::validation("[DEBUG]"),
                LogColors::label("PowState result:"),
                format!("check_passed={}, pow_value={:x}", check_passed, pow_value)
            );

            // Calculate network target from header.bits (debug/diagnostic only).
            use crate::hasher::calculate_target;
            let network_target = calculate_target(header_clone.bits as u64);

            // Check if pow_value meets network target (lower hash is better)
            let meets_network_target = pow_value <= network_target;
            // IMPORTANT: Use kaspa_pow's own compact-target handling as the source of truth.
            // This avoids any potential mismatch in our BigUint conversion/comparison path.
            pow_passed = check_passed;

            let pow_value_bytes = pow_value.to_bytes_be();
            let network_target_bytes = network_target.to_bytes_be();

            debug!("[SUBMIT] Target comparison:");
            debug!("[SUBMIT]   - pow_value: {:x} ({} bytes)", pow_value, pow_value_bytes.len());
            debug!("[SUBMIT]   - network_target: {:x} ({} bytes)", network_target, network_target_bytes.len());
            debug!("[SUBMIT]   - meets_network_target(BigUint): {}", meets_network_target);
            debug!("[SUBMIT]   - check_passed(kaspa_pow): {}", check_passed);

            debug!(
                "[SUBMIT] PoW check result: passed={}, pow_value={:x}, network_target={:x}, header.bits={}",
                pow_passed, pow_value, network_target, header_clone.bits
            );

            // Log detailed validation information with colors (moved to debug level)
            debug!(
                "{} {} {}",
                LogColors::validation("[VALIDATION]"),
                LogColors::label("PoW Validation -"),
                format!(
                    "Nonce: {:x}, Pow Value: {:x} ({} bytes), Network Target: {:x} ({} bytes)",
                    nonce_val,
                    pow_value,
                    pow_value_bytes.len(),
                    network_target,
                    network_target_bytes.len()
                )
            );
            debug!(
                "{} {} {}",
                LogColors::validation("[VALIDATION]"),
                LogColors::label("Comparison:"),
                format!("pow_value <= network_target = {} (lower hash is better)", meets_network_target)
            );
            debug!(
                "{} {} {}",
                LogColors::validation("[VALIDATION]"),
                LogColors::label("PowState.check_pow() result:"),
                format!("passed={}, Header bits: {}", pow_passed, header_clone.bits)
            );

            // On devnet, network difficulty is very low, so we should see blocks being found
            // Log at debug level (detailed validation logs moved to debug)
            if pow_passed {
                debug!(
                    "{} {} {}",
                    LogColors::validation("[VALIDATION]"),
                    LogColors::block("*** NETWORK TARGET PASSED ***"),
                    format!("pow_value={:x} <= network_target={:x}", pow_value, network_target)
                );
            } else if !network_target.is_zero() {
                let ratio = if !pow_value.is_zero() {
                    let target_f64 = network_target.to_f64().unwrap_or(0.0);
                    let pow_f64 = pow_value.to_f64().unwrap_or(1.0);
                    if pow_f64 > 0.0 { (target_f64 / pow_f64) * 100.0 } else { 0.0 }
                } else {
                    0.0
                };
                debug!(
                    "{} {} {}",
                    LogColors::validation("[VALIDATION]"),
                    LogColors::label("Network target NOT met -"),
                    format!("pow_value={:x} > network_target={:x} ({}% of target)", pow_value, network_target, ratio)
                );
            } else {
                warn!("{} {}", LogColors::validation("[VALIDATION]"), LogColors::error("Network target is ZERO - cannot validate!"));
            }

            // Only the existing consensus PoW implementation authorizes a
            // candidate. The BigUint calculation above is diagnostic only.
            if pow_passed {
                let hash = kaspa_consensus_core::hashing::header::hash_override_nonce_time(
                    &current_job.block.header,
                    nonce_val,
                    current_job.block.header.timestamp,
                );
                let Some(work) = self.reserve_validated_work(&ctx, event.id.clone(), &mut reservation, hash).await? else {
                    return Ok(());
                };
                validated_work = Some(work);
                let wallet_addr = ctx.wallet_addr.lock().clone();
                let worker_name = ctx.effective_worker_name();
                let prefix = self.log_prefix();

                info!(
                    "{} {} {}",
                    prefix,
                    LogColors::block("===== BLOCK FOUND! ====="),
                    format!("Worker bytes: {}, wallet bytes: {}, nonce: {:x}", worker_name.len(), wallet_addr.len(), nonce_val)
                );
                debug!(
                    "{} {} {} {}",
                    prefix,
                    LogColors::block("[BLOCK]"),
                    LogColors::label("ACCEPTANCE REASON:"),
                    format!("pow_value ({:x}) <= network_target ({:x})", pow_value, network_target)
                );
                debug!("{} {} {} {}", prefix, LogColors::block("[BLOCK]"), LogColors::label("Pow Value:"), format!("{:x}", pow_value));

                // Log block details before creating the block (to avoid borrow issues)
                let header_bits = header_clone.bits;
                let header_version = header_clone.version;
                let original_timestamp = header_clone.timestamp;

                // Block found - submit it
                // Only set the nonce - keep all other header fields from the real block template
                // The header comes directly from the Kaspa node via get_block_template_call()
                // We preserve: version, bits, timestamp, all hash fields, parents, scores, etc.
                header_clone.nonce = nonce_val;

                // Verify timestamp is still valid (not too old)
                // Kaspa typically accepts blocks with timestamps within a reasonable window
                // Block templates are fetched frequently, so the timestamp should be recent
                let current_time_ms =
                    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
                let timestamp_age_ms = current_time_ms.saturating_sub(original_timestamp);
                let timestamp_age_sec = timestamp_age_ms / 1000;

                // Log header verification to confirm we're using real headers (moved to debug level)
                debug!(
                    "{} {} {}",
                    LogColors::block("[BLOCK]"),
                    LogColors::label("Header Verification:"),
                    "Using REAL header from Kaspa node block template"
                );
                debug!("{} {} {}", LogColors::block("[BLOCK]"), LogColors::label("  - Header Version:"), header_version);
                debug!(
                    "{} {} {}",
                    LogColors::block("[BLOCK]"),
                    LogColors::label("  - Header Bits:"),
                    format!("{} (0x{:x})", header_bits, header_bits)
                );
                debug!(
                    "{} {} {}",
                    LogColors::block("[BLOCK]"),
                    LogColors::label("  - Timestamp:"),
                    format!("{} (age: {}s, preserved from template)", original_timestamp, timestamp_age_sec)
                );
                debug!(
                    "{} {} {}",
                    LogColors::block("[BLOCK]"),
                    LogColors::label("  - Nonce:"),
                    format!("{:x} (set from ASIC submission)", nonce_val)
                );

                // Warn if timestamp is very old (more than 60 seconds)
                // This shouldn't happen with frequent template updates, but log it for debugging
                if timestamp_age_sec > 60 {
                    warn!(
                        "{} {} {}",
                        LogColors::block("[BLOCK]"),
                        LogColors::error("Timestamp is old:"),
                        format!("{} seconds old - block template may be stale", timestamp_age_sec)
                    );
                }

                // Recompute the stored header hash after setting the nonce.
                header_clone.finalize();
                // Create new block with updated header
                let transactions_vec = current_job.block.transactions.iter().cloned().collect();
                let block = Block::from_arcs(Arc::new(header_clone), Arc::new(transactions_vec));
                let blue_score = block.header.blue_score;

                // Calculate block hash immediately after block creation
                // Use kaspa_consensus_core::hashing::header::hash() for block hash calculation
                // In Kaspa, the block hash is the header hash (transactions are represented by hash_merkle_root in header)
                use kaspa_consensus_core::hashing::header;
                let block_hash = header::hash(&block.header).to_string();

                // Log prominent "Block Found" message with hash
                info!("{} {} {}", prefix, LogColors::block("BLOCK FOUND!"), format!("Hash: {}", block_hash));
                debug!("{} {} {} {}", prefix, LogColors::block("[BLOCK]"), LogColors::label("Worker bytes:"), worker_name.len());
                debug!("{} {} {} {}", prefix, LogColors::block("[BLOCK]"), LogColors::label("Wallet bytes:"), wallet_addr.len());
                debug!("{} {} {} {}", prefix, LogColors::block("[BLOCK]"), LogColors::label("Nonce:"), format!("{:x}", nonce_val));

                // Log block submission details before submission (moved to debug level)
                debug!("{} {}", LogColors::block("[BLOCK]"), LogColors::block("=== SUBMITTING BLOCK TO NODE ==="));
                debug!("{} {} {}", LogColors::block("[BLOCK]"), LogColors::label("Worker bytes:"), worker_name.len());
                debug!(
                    "{} {} {}",
                    LogColors::block("[BLOCK]"),
                    LogColors::label("Nonce:"),
                    format!("{:x} (0x{:016x})", nonce_val, nonce_val)
                );
                debug!(
                    "{} {} {}",
                    LogColors::block("[BLOCK]"),
                    LogColors::label("Bits:"),
                    format!("{} (0x{:08x})", header_bits, header_bits)
                );
                debug!("{} {} {}", LogColors::block("[BLOCK]"), LogColors::label("Timestamp:"), format!("{}", original_timestamp));
                debug!("{} {} {}", LogColors::block("[BLOCK]"), LogColors::label("Blue Score:"), blue_score);
                debug!("{} {} {}", LogColors::block("[BLOCK]"), LogColors::label("Pow Value:"), format!("{:x}", pow_value));
                debug!("{} {} {}", LogColors::block("[BLOCK]"), LogColors::label("Network Target:"), format!("{:x}", network_target));
                debug!("{} {} {}", LogColors::block("[BLOCK]"), LogColors::label("Job ID:"), current_job_id);
                debug!("{} {} {}", LogColors::block("[BLOCK]"), LogColors::label("Wallet bytes:"), wallet_addr.len());
                debug!(client_id = ?ctx.id(), "[BLOCK] Submitter");
                debug!("{} {} {}", LogColors::block("[BLOCK]"), LogColors::label("Block Hash:"), block_hash);
                debug!("{} {}", LogColors::block("[BLOCK]"), "Calling kaspa_api.submit_block()...");

                // Submit block to node
                let block_submit_result = match tokio::time::timeout(Duration::from_secs(5), kaspa_api.submit_block(block.clone())).await {
                    Ok(result) => result,
                    Err(_) => {
                        // The node may already have accepted the request.
                        // Do not credit it, mark it invalid, or submit again.
                        validated_work.as_mut().expect("reserved network work").finish(DuplicateSubmitOutcome::Unknown);
                        reservation.finish(DuplicateSubmitOutcome::Unknown);
                        warn!("{} block submission timed out; outcome unknown, not retried", prefix);
                        ctx.reply(JsonRpcResponse::error(event.id.clone(), 20, "Block submission outcome unknown", None)).await?;
                        return Ok(());
                    }
                };

                let outcome = classify_report(block_submit_result.as_ref().ok().map(|r| &r.report));
                match outcome {
                    SubmissionOutcome::Accepted => {
                        let stats = self.get_create_stats(&ctx);
                        let overall = self.overall.clone();
                        let instance_id = self.instance_id.clone();
                        let prom_worker = self.worker_prom_context(&ctx, "");
                        record_block_accepted_by_node(&prom_worker);
                        info!("[{}] Block accepted by node: {}", instance_id, block_hash);

                        // No unbounded queue of confirmation tasks. A positive
                        // color observation is not a guarantee of final reward.
                        if let Some(permit) = try_confirmation_slot() {
                            let api = Arc::clone(&kaspa_api);
                            let confirm_hash = block_hash.clone();
                            tokio::spawn(async move {
                                let _permit = permit;
                                if observe_blue(BLOCK_CONFIRM_MAX_ATTEMPTS, Duration::from_secs(3), BLOCK_CONFIRM_RETRY_DELAY, || {
                                    api.get_current_block_color(&confirm_hash)
                                })
                                .await
                                {
                                    {
                                        *stats.blocks_found.lock() += 1;
                                        *overall.blocks_found.lock() += 1;
                                    }
                                    record_block_found(&prom_worker, nonce_val, blue_score, confirm_hash.clone());
                                    info!("[{}] Block observed BLUE in DAG: {}", instance_id, confirm_hash);
                                } else {
                                    record_block_not_confirmed_blue(&prom_worker);
                                    info!("[{}] Block not confirmed BLUE within observation budget: {}", instance_id, confirm_hash);
                                }
                            });
                        } else {
                            record_block_not_confirmed_blue(&prom_worker);
                            warn!("[{}] Confirmation capacity reached; accepted block remains unconfirmed: {}", instance_id, block_hash);
                        }
                        invalid_share = false;
                        break;
                    }
                    SubmissionOutcome::Invalid => {
                        // Only an explicit BlockInvalid report reaches the
                        // invalid counter; it is not a weak pool share.
                        invalid_share = true;
                        break;
                    }
                    SubmissionOutcome::Unavailable | SubmissionOutcome::Unknown => {
                        let (status, message) = if outcome == SubmissionOutcome::Unavailable {
                            (DuplicateSubmitOutcome::Unavailable, "Node unavailable (IBD or route full)")
                        } else {
                            (DuplicateSubmitOutcome::Unknown, "Block submission outcome unknown")
                        };
                        validated_work.as_mut().expect("reserved network work").finish(status);
                        reservation.finish(status);
                        warn!("[{}] {}: {}", self.instance_id, message, block_hash);
                        ctx.reply(JsonRpcResponse::error(event.id.clone(), 20, message, None)).await?;
                        return Ok(());
                    }
                }
            }

            // Check pool difficulty
            let pool_target = &issued_difficulty.target_value;

            // Compare FULL pow_value against pool_target (not just lower bits)
            // Compare full 256-bit values
            let pow_bytes = pow_value.to_bytes_be();
            let target_bytes = pool_target.to_bytes_be();

            // Log difficulty check for debugging
            if pool_target.is_zero() {
                warn!("stratum_diff target is zero! pow_value: {:x}, pool_target: {:x}", pow_value, pool_target);
            } else {
                let pow_len = pow_bytes.len();
                let target_len = target_bytes.len();

                debug!(
                    "difficulty check: nonce: {:x} ({}), pow_value (full): {:x} ({} bytes), pool_target: {:x} ({} bytes), diff_value: {:?}, pow_value <= pool_target = {}",
                    nonce_val,
                    nonce_val,
                    pow_value,
                    pow_len,
                    pool_target,
                    target_len,
                    issued_difficulty.diff_value,
                    &pow_value <= pool_target
                );
                debug!(
                    "Full comparison - pow_value: {:x} ({} bytes), pool_target: {:x} ({} bytes)",
                    pow_value, pow_len, pool_target, target_len
                );
            }

            // Check pool difficulty (stratum target)
            // Use the target actually announced for this job, inclusive at equality.
            if !meets_issued_target(&pow_value, &issued_difficulty) {
                // Share doesn't meet pool difficulty - might be wrong job ID (moved to debug to keep terminal clean)
                debug!(job_id = current_job_id, "[VALIDATION] Above or invalid pool target");

                if current_job_id == job_id {
                    debug!("low diff share... checking for bad job ID ({})", current_job_id);
                    invalid_share = true;
                }

                // Job ID workaround for Bitmain/IceRiver ASICs - try previous jobs
                // Validate job ID: jobId == 1 || jobId%maxJobs == submitInfo.jobId%maxJobs+1
                let current_slot = current_job_id.checked_rem(max_jobs).ok_or("job history capacity is zero")?;
                let next_submitted_slot = job_id
                    .checked_rem(max_jobs)
                    .and_then(|slot| slot.checked_add(1))
                    .and_then(|slot| slot.checked_rem(max_jobs))
                    .ok_or("invalid job history capacity or slot overflow")?;
                if current_job_id == 1 || current_slot == next_submitted_slot {
                    // Exhausted all previous blocks (wrapped around or reached job 1)
                    debug!("Job ID loop exhausted: current_job_id={}, job_id={}, max_jobs={}", current_job_id, job_id, max_jobs);
                    break;
                } else {
                    // Try previous job ID
                    let prev_job_id = current_job_id.checked_sub(1).ok_or("cannot try a previous job before job zero")?;
                    if let Some((prev_job, prev_diff)) = state.get_job_with_difficulty(prev_job_id) {
                        current_job_id = prev_job_id;
                        current_job = prev_job;
                        issued_difficulty = prev_diff;
                        debug!("Trying previous job ID: {} (submitted as {})", current_job_id, job_id);
                        // Continue loop to validate with previous job
                        continue;
                    } else {
                        // Job doesn't exist, exit loop - bad share will be recorded
                        debug!("Previous job ID {} doesn't exist, exiting loop", prev_job_id);
                        break;
                    }
                }
            } else {
                // Valid share (pow_value <= pool_target) - moved to debug to keep terminal clean
                debug!(job_id = current_job_id, "[VALIDATION] Valid share");

                if invalid_share {
                    debug!("found correct job ID: {} (submitted as {})", current_job_id, job_id);
                }
                invalid_share = false;
                break;
            }
        }

        let stats = self.get_create_stats(&ctx);

        if invalid_share {
            debug!("low diff share confirmed");
            {
                *stats.invalid_shares.lock() += 1;
            }
            {
                *self.overall.invalid_shares.lock() += 1;
            }

            // A typed node rejection is not a weak pool share.
            if let Some(work) = validated_work.as_mut() {
                work.finish(DuplicateSubmitOutcome::Bad);
                reservation.finish(DuplicateSubmitOutcome::Bad);
                record_invalid_share(&self.worker_prom_context(&ctx, ""));
                ctx.reply_bad_share(event.id.clone()).await?;
                return Ok(());
            }

            record_weak_share(&self.worker_prom_context(&ctx, ""));

            reservation.finish(DuplicateSubmitOutcome::LowDiff);
            if let Some(id) = &event.id {
                let _ = ctx.reply_low_diff_share(id).await;
            }
            return Ok(());
        }

        // Ordinary valid shares must reserve the actual matched template too.
        // The legacy fallback can choose a previous job; key it by its header,
        // not by the original request's job ID or worker name.
        if validated_work.is_none() {
            let hash = kaspa_consensus_core::hashing::header::hash_override_nonce_time(
                &current_job.block.header,
                nonce_val,
                current_job.block.header.timestamp,
            );
            let Some(work) = self.reserve_validated_work(&ctx, event.id.clone(), &mut reservation, hash).await? else {
                return Ok(());
            };
            validated_work = Some(work);
        }

        // Record valid share
        //   stats.SharesFound.Add(1)
        //   stats.VarDiffSharesFound.Add(1)
        //   stats.SharesDiff.Add(state.stratumDiff.hashValue)  // Accumulates hashValue, not diffValue!
        //   stats.LastShare = time.Now()
        //   sh.overall.SharesFound.Add(1)
        //   RecordShareFound(ctx, state.stratumDiff.hashValue)
        let stats = self.get_create_stats(&ctx);
        {
            *stats.shares_found.lock() += 1;
        }
        {
            *stats.var_diff_shares_found.lock() += 1;
        }

        // Credit the same immutable difficulty used to validate the matched job.
        let hash_value = issued_difficulty.hash_value;

        // Accumulate hashValue for hashrate calculation
        *stats.shares_diff.lock() += hash_value;
        *stats.last_share.lock() = Instant::now();
        {
            *self.overall.shares_found.lock() += 1;
        }

        record_share_found(&self.worker_prom_context(&ctx, ""), hash_value);

        validated_work.as_mut().expect("reserved validated work").finish(DuplicateSubmitOutcome::Accepted);
        reservation.finish(DuplicateSubmitOutcome::Accepted);

        ctx.reply(JsonRpcResponse { id: event.id.clone(), result: Some(serde_json::Value::Bool(true)), error: None })
            .await
            .map_err(|e| format!("failed to reply: {}", e))?;
        Ok(())
    }

    #[allow(dead_code)]
    async fn submit_block(
        &self,
        _ctx: &StratumContext,
        _block: Block,
        _nonce: u64,
        _event_id: &serde_json::Value,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        // Block submission is handled at the HandleSubmit level
        // This method is kept for compatibility but actual submission
        // happens when PoW passes network target in handle_submit
        Ok(())
    }

    pub fn set_client_vardiff(&self, ctx: &StratumContext, min_diff: f64) -> f64 {
        let Some(stats) = self.get_stats_if_exists(ctx) else {
            // Job/difficulty paths must not resurrect pruned 0-share workers in the terminal table.
            return Self::current_stratum_diff(ctx);
        };
        let previous = *stats.min_diff.lock();
        *stats.min_diff.lock() = min_diff;
        *stats.var_diff_start_time.lock() = Some(Instant::now());
        *stats.var_diff_shares_found.lock() = 0;
        *stats.var_diff_window.lock() = 0;
        previous
    }

    pub fn get_client_vardiff(&self, ctx: &StratumContext) -> f64 {
        if let Some(stats) = self.get_stats_if_exists(ctx) {
            return *stats.min_diff.lock();
        }
        Self::current_stratum_diff(ctx)
    }

    pub fn start_client_vardiff(&self, ctx: &StratumContext) {
        let Some(stats) = self.get_stats_if_exists(ctx) else {
            return;
        };
        if stats.var_diff_start_time.lock().is_none() {
            *stats.var_diff_start_time.lock() = Some(Instant::now());
            *stats.var_diff_shares_found.lock() = 0;
        }
    }

    pub fn start_prune_stats_thread(&self) {
        self.start_prune_stats_thread_impl(None);
    }

    pub fn start_prune_stats_thread_with_shutdown(&self, shutdown_rx: watch::Receiver<bool>) {
        self.start_prune_stats_thread_impl(Some(shutdown_rx));
    }

    fn start_prune_stats_thread_impl(&self, mut shutdown_rx: Option<watch::Receiver<bool>>) {
        let stats = Arc::clone(&self.stats);
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(STATS_PRUNE_INTERVAL);
            loop {
                if let Some(ref mut rx) = shutdown_rx {
                    tokio::select! {
                        biased;
                        _ = rx.wait_for(|stop| *stop) => break,
                        _ = interval.tick() => {
                            let mut stats_map = stats.lock();
                            let now = Instant::now();
                            stats_map.retain(|_, v| {
                                let last_share = *v.last_share.lock();
                                let shares = *v.shares_found.lock();
                                (shares > 0 || now.duration_since(v.start_time) < Duration::from_secs(180))
                                    && now.duration_since(last_share) < Duration::from_secs(600)
                            });
                        }
                    }
                } else {
                    interval.tick().await;
                    let mut stats_map = stats.lock();
                    let now = Instant::now();
                    stats_map.retain(|_, v| {
                        let last_share = *v.last_share.lock();
                        let shares = *v.shares_found.lock();
                        (shares > 0 || now.duration_since(v.start_time) < Duration::from_secs(180))
                            && now.duration_since(last_share) < Duration::from_secs(600)
                    });
                }
            }
        });
    }

    pub fn start_print_stats_thread(&self, target_spm: u32) {
        self.start_print_stats_thread_impl(target_spm, None);
    }

    pub fn start_print_stats_thread_with_shutdown(&self, target_spm: u32, shutdown_rx: watch::Receiver<bool>) {
        self.start_print_stats_thread_impl(target_spm, Some(shutdown_rx));
    }

    fn start_print_stats_thread_impl(&self, target_spm: u32, shutdown_rx: Option<watch::Receiver<bool>>) {
        let target_spm = if target_spm == 0 { 20.0 } else { target_spm as f64 };
        let instance_id = self.instance_id.clone();
        let inst_short = {
            let digits: String = instance_id.chars().filter(|c| c.is_ascii_digit()).collect();
            if let Ok(n) = digits.parse::<u32>() { format!("Ins{:02}", n) } else { "Ins??".to_string() }
        };

        {
            let mut registry = STATS_PRINTER_REGISTRY.lock();
            if registry.iter().any(|e| Arc::ptr_eq(&e.stats, &self.stats)) {
                return;
            }
            registry.push(StatsPrinterEntry {
                inst_short,
                target_spm,
                start: Instant::now(),
                stats: Arc::clone(&self.stats),
                overall: Arc::clone(&self.overall),
            });
            STATS_PRINTER_STARTED.store(true, Ordering::Release);
        }

        let registration = PrinterRegistration(Arc::clone(&self.stats));
        let mut shutdown_rx = shutdown_rx;
        tokio::spawn(async move {
            fn trunc<'a>(s: &'a str, max: usize) -> Cow<'a, str> {
                if s.len() <= max { Cow::Borrowed(s) } else { Cow::Owned(s.chars().take(max).collect()) }
            }

            fn format_uptime(d: Duration) -> String {
                let total_secs = d.as_secs();
                let days = total_secs / 86_400;
                let hours = (total_secs % 86_400) / 3_600;
                let mins = (total_secs % 3_600) / 60;
                let secs = total_secs % 60;
                format!("{:02}:{:02}:{:02}:{:02}", days, hours, mins, secs)
            }

            const WORKER_W: usize = 16;
            const INST_W: usize = 5;
            const HASH_W: usize = 11;
            const DIFF_W: usize = 6;
            const SPM_W: usize = 11;
            const TRND_W: usize = 4;
            const ACC_W: usize = 12;
            const BLK_W: usize = 6;
            const TBLK_W: usize = 6;
            const TIME_W: usize = 11;

            fn border() -> String {
                format!(
                    "+-{}-+-{}-+-{}-+-{}-+-{}-+-{}-+-{}-+-{}-+-{}-+-{}-+",
                    "-".repeat(WORKER_W),
                    "-".repeat(INST_W),
                    "-".repeat(HASH_W),
                    "-".repeat(DIFF_W),
                    "-".repeat(SPM_W),
                    "-".repeat(TRND_W),
                    "-".repeat(ACC_W),
                    "-".repeat(BLK_W),
                    "-".repeat(TBLK_W),
                    "-".repeat(TIME_W)
                )
            }

            fn header() -> String {
                format!(
                    "| {:<WORKER_W$} | {:<INST_W$} | {:>HASH_W$} | {:>DIFF_W$} | {:>SPM_W$} | {:<TRND_W$} | {:>ACC_W$} | {:>BLK_W$} | {:>TBLK_W$} | {:>TIME_W$} |",
                    "Worker", "Inst", "Hash", "Diff", "SPM|TGT", "Trnd", "Acc|Stl|Inv", "Blocks", "Total", "D|HR|M|S",
                )
            }

            let mut interval = tokio::time::interval(STATS_PRINT_INTERVAL);
            // Internal miner hashrate is based on hashes/sec (not Stratum shares), so we keep a
            // last-sample snapshot to compute a stable, accurate rate (matching the dashboard).
            #[cfg(feature = "rkstratum_cpu_miner")]
            let mut last_internal_hashes: Option<u64> = None;
            #[cfg(feature = "rkstratum_cpu_miner")]
            let mut last_internal_sample = Instant::now();
            loop {
                if let Some(ref mut rx) = shutdown_rx {
                    tokio::select! {
                        biased;
                        _ = rx.wait_for(|stop| *stop) => break,
                        _ = interval.tick() => {}
                    }
                } else {
                    interval.tick().await;
                }

                let node_status = {
                    let s = NODE_STATUS.lock();
                    s.clone()
                };

                let entries = {
                    let registry = STATS_PRINTER_REGISTRY.lock();
                    if !registry.first().is_some_and(|e| Arc::ptr_eq(&e.stats, &registration.0)) {
                        continue;
                    }
                    registry
                        .iter()
                        .map(|e| (e.inst_short.clone(), e.target_spm, e.start, Arc::clone(&e.stats), Arc::clone(&e.overall)))
                        .collect::<Vec<_>>()
                };

                if entries.is_empty() {
                    continue;
                }

                let mut rows: Vec<(String, String)> = Vec::new();
                let mut total_rate = 0.0;
                let mut total_worker_spm = 0.0;
                let mut total_worker_count: usize = 0;
                let mut total_shares: i64 = 0;
                let mut total_stales: i64 = 0;
                let mut total_invalids: i64 = 0;
                let mut total_blocks: i64 = 0;
                let mut total_blocks_all_time: i64 = 0;

                let now = Instant::now();
                let start = entries.iter().map(|(_, _, start, _, _)| *start).max_by_key(|t| t.elapsed()).unwrap_or_else(Instant::now);
                let mut total_target: Option<f64> = Some(entries[0].1);
                for (inst_short, target_spm, _, stats, overall) in entries.iter() {
                    if let Some(t) = total_target
                        && (t - *target_spm).abs() > 0.0001
                    {
                        total_target = None;
                    }

                    total_shares += *overall.shares_found.lock();
                    total_stales += *overall.stale_shares.lock();
                    total_invalids += *overall.invalid_shares.lock();
                    // overall.blocks_found includes blocks from all workers (even pruned ones)
                    // Accumulate for the "Total" column (all-time blocks)
                    total_blocks_all_time += *overall.blocks_found.lock();

                    let stats_map = stats.lock();
                    for (_, v) in stats_map.iter() {
                        let elapsed = v.start_time.elapsed().as_secs_f64();
                        let rate = if elapsed > 0.0 {
                            let total_hash_value = *v.shares_diff.lock();
                            total_hash_value / elapsed
                        } else {
                            0.0
                        };
                        total_rate += rate;

                        let shares = *v.shares_found.lock();
                        let stales = *v.stale_shares.lock();
                        let invalids = *v.invalid_shares.lock();
                        let blocks = *v.blocks_found.lock();
                        let min_diff = *v.min_diff.lock();

                        // Sum blocks from individual workers for "Blocks" column (online workers only)
                        total_blocks += blocks;

                        let spm = if elapsed > 0.0 { (shares as f64) / (elapsed / 60.0) } else { 0.0 };
                        total_worker_spm += spm;
                        total_worker_count += 1;
                        let trend = if spm > *target_spm * 1.2 {
                            "up"
                        } else if spm < *target_spm * 0.8 {
                            "down"
                        } else {
                            "flat"
                        };

                        let worker = v.worker_name.lock().clone();

                        let spm_tgt = format!("{:>4.1}/{:<4.1}", spm, *target_spm);

                        // For individual workers, "Blocks" and "Total" are the same (they're currently online)
                        let line = format!(
                            "| {:<WORKER_W$} | {:<INST_W$} | {:>HASH_W$} | {:>DIFF_W$} | {:>SPM_W$} | {:<TRND_W$} | {:>ACC_W$} | {:>BLK_W$} | {:>TBLK_W$} | {:>TIME_W$} |",
                            trunc(&worker, WORKER_W),
                            inst_short,
                            format_hashrate(rate),
                            min_diff.round() as u64,
                            spm_tgt,
                            trend,
                            format!("{}/{}/{}", shares, stales, invalids),
                            blocks,
                            blocks, // Total blocks (same as Blocks for active workers)
                            format_uptime(v.start_time.elapsed())
                        );
                        let sort_key = format!("{}:{}", inst_short, worker);
                        rows.push((sort_key, line));
                    }
                }

                rows.sort_by(|a, b| a.0.cmp(&b.0));

                let top = border();
                let sep = border();
                let hdr = header();

                let mut out = Vec::new();

                let sync_str = match node_status.is_synced {
                    Some(true) => "synced".to_string(),
                    Some(false) => "syncing".to_string(),
                    None => "unknown".to_string(),
                };
                let conn_str = if node_status.is_connected { "connected" } else { "disconnected" };

                let net = node_status.network_id.as_deref().unwrap_or("-");
                let ver = node_status.server_version.as_deref().unwrap_or("-");
                let peers = node_status.peers.map(|p| p.to_string()).unwrap_or_else(|| "-".to_string());
                let vdaa = node_status.virtual_daa_score.map(|v| v.to_string()).unwrap_or_else(|| "-".to_string());
                let blocks = node_status.block_count.map(|v| v.to_string()).unwrap_or_else(|| "-".to_string());
                let headers = node_status.header_count.map(|v| v.to_string()).unwrap_or_else(|| "-".to_string());
                let diff = node_status.difficulty.map(|d| format!("{:.2e}", d)).unwrap_or_else(|| "-".to_string());
                let tip = node_status.tip_hash.as_deref().unwrap_or("-");
                let mempool = node_status.mempool_size.map(|v| v.to_string()).unwrap_or_else(|| "-".to_string());

                let tip_short = if tip.len() > 28 { format!("{}...{}", &tip[..16], &tip[tip.len() - 8..]) } else { tip.to_string() };

                let net_short = {
                    let mut network_type = None;
                    let mut suffix = None;
                    if let Some(pos) = net.find("network_type:") {
                        let s = &net[pos + "network_type:".len()..];
                        let s = s.trim_start();
                        network_type = s.split(&[',', '}'][..]).next().map(|v| v.trim());
                    }
                    if let Some(pos) = net.find("suffix:") {
                        let s = &net[pos + "suffix:".len()..];
                        let s = s.trim_start();
                        let raw = s.split(&[',', '}'][..]).next().map(|v| v.trim());
                        if raw != Some("None") {
                            suffix = raw;
                        }
                    }
                    match (network_type, suffix) {
                        (Some(nt), Some(suf)) => format!("{}-{}", nt, suf),
                        (Some(nt), None) => nt.to_string(),
                        _ => net.to_string(),
                    }
                };

                out.push(format!(
                    "[NODE] {}|{} | n={} | v={} | p={} | vd={} | blk={}/{} | d={} | mp={} | tip={}",
                    conn_str, sync_str, net_short, ver, peers, vdaa, blocks, headers, diff, mempool, tip_short
                ));

                out.push(top.clone());
                out.push(hdr);
                out.push(sep.clone());

                for (_, line) in rows.iter() {
                    out.push(line.clone());
                }

                out.push(sep.clone());

                // If present, we also fold the feature-gated internal miner into the TOTAL row.
                // Note: Internal CPU mining doesn't produce Stratum shares; we treat accepted/submitted blocks
                // as the closest analogue for the Acc/Stl columns (same as the InternalCPU row does).
                let internal_totals: Option<(f64, i64, i64, i64, i64)> = {
                    // Feature-gated internal miner row
                    #[cfg(feature = "rkstratum_cpu_miner")]
                    {
                        let mut internal_totals: Option<(f64, i64, i64, i64, i64)> = None; // (ghs, acc, stl, inv, blocks)
                        if let Some(metrics) = RKSTRATUM_CPU_MINER_METRICS.lock().as_ref() {
                            let hashes = metrics.hashes_tried.load(Ordering::Relaxed);
                            let submitted = metrics.blocks_submitted.load(Ordering::Relaxed);
                            let accepted = metrics.blocks_accepted.load(Ordering::Relaxed);

                            // Calculate hashrate based on hash delta
                            let hashrate_ghs = if let Some(last_hashes) = last_internal_hashes {
                                let dt = now.duration_since(last_internal_sample).as_secs_f64().max(0.000_001);
                                let dh = hashes.saturating_sub(last_hashes);
                                // Hashrate as GH/s (format_hashrate expects GH/s)
                                (dh as f64 / dt) / 1e9
                            } else {
                                // First iteration: initialize but show 0 hashrate
                                0.0
                            };

                            // Update tracking variables for next iteration
                            last_internal_hashes = Some(hashes);
                            last_internal_sample = now;
                            internal_totals =
                                Some((hashrate_ghs, accepted as i64, submitted.saturating_sub(accepted) as i64, 0, accepted as i64));
                            let internal_line = format!(
                                "| {:<WORKER_W$} | {:<INST_W$} | {:>HASH_W$} | {:>DIFF_W$} | {:>SPM_W$} | {:<TRND_W$} | {:>ACC_W$} | {:>BLK_W$} | {:>TBLK_W$} | {:>TIME_W$} |",
                                "InternalCPU",
                                "-",
                                format_hashrate(hashrate_ghs),
                                "-",
                                "-",
                                "-",
                                format!("{}/{}/{}", accepted, submitted.saturating_sub(accepted), 0),
                                accepted,
                                accepted, // Total blocks (same as Blocks for InternalCPU)
                                format_uptime(now.duration_since(start))
                            );
                            out.push(internal_line);
                            out.push(sep.clone());
                        }
                        internal_totals
                    }
                    #[cfg(not(feature = "rkstratum_cpu_miner"))]
                    {
                        None
                    }
                };

                if let Some((ghs, acc, stl, inv, blocks)) = internal_totals {
                    total_rate += ghs;
                    total_shares += acc;
                    total_stales += stl;
                    total_invalids += inv;
                    total_blocks += blocks;
                    total_blocks_all_time += blocks; // Also add to all-time total for the "Total" column
                }

                let overall_spm = average_worker_spm(total_worker_spm, total_worker_count);
                let total_spm_tgt = match total_target {
                    Some(t) => format!("{:>4.1}/{:<4.1}", overall_spm, t),
                    None => format!("{:>4.1}/-", overall_spm),
                };

                out.push(format!(
                    "| {:<WORKER_W$} | {:<INST_W$} | {:>HASH_W$} | {:>DIFF_W$} | {:>SPM_W$} | {:<TRND_W$} | {:>ACC_W$} | {:>BLK_W$} | {:>TBLK_W$} | {:>TIME_W$} |",
                    "TOTAL",
                    "ALL",
                    format_hashrate(total_rate),
                    "-",
                    total_spm_tgt,
                    "-",
                    format!("{}/{}/{}", total_shares, total_stales, total_invalids),
                    total_blocks,        // Blocks from online workers only
                    total_blocks_all_time, // Total blocks from all workers (including offline)
                    format_uptime(now.duration_since(start))
                ));

                out.push(top);
                info!("{}", out.join("\n"));
            }
        });
    }

    pub fn start_vardiff_thread(&self, _expected_share_rate: u32, _log_stats: bool, _clamp: bool) {
        self.start_vardiff_thread_impl(_expected_share_rate, _log_stats, _clamp, None);
    }

    pub fn start_vardiff_thread_with_shutdown(
        &self,
        expected_share_rate: u32,
        log_stats: bool,
        clamp: bool,
        shutdown_rx: watch::Receiver<bool>,
    ) {
        self.start_vardiff_thread_impl(expected_share_rate, log_stats, clamp, Some(shutdown_rx));
    }

    fn start_vardiff_thread_impl(
        &self,
        expected_share_rate: u32,
        log_stats: bool,
        clamp: bool,
        mut shutdown_rx: Option<watch::Receiver<bool>>,
    ) {
        let stats = Arc::clone(&self.stats);
        let prefix = self.log_prefix();

        tokio::spawn(async move {
            let expected_spm = expected_share_rate.max(1) as f64;
            let mut interval = tokio::time::interval(Duration::from_secs(VAR_DIFF_THREAD_SLEEP));

            if log_stats {
                info!(
                    "{} VarDiff enabled (target={} shares/min, tick={}s, pow2_clamp={})",
                    prefix, expected_spm, VAR_DIFF_THREAD_SLEEP, clamp
                );
            } else {
                debug!(
                    "{} VarDiff thread started (target={} shares/min, tick={}s, pow2_clamp={})",
                    prefix, expected_spm, VAR_DIFF_THREAD_SLEEP, clamp
                );
            }

            loop {
                if let Some(ref mut rx) = shutdown_rx {
                    tokio::select! {
                        biased;
                        _ = rx.wait_for(|stop| *stop) => break,
                        _ = interval.tick() => {}
                    }
                } else {
                    interval.tick().await;
                }

                let mut stats_map = stats.lock();
                let now = Instant::now();

                for (_worker_id, v) in stats_map.iter_mut() {
                    let start_opt = *v.var_diff_start_time.lock();
                    let Some(start) = start_opt else { continue };

                    let elapsed = now.duration_since(start).as_secs_f64().max(0.0);
                    let shares = *v.var_diff_shares_found.lock() as f64;
                    let current = *v.min_diff.lock();
                    let next_opt = vardiff_compute_next_diff(current, shares, elapsed, expected_spm, clamp);
                    let Some(next) = next_opt else { continue };

                    *v.min_diff.lock() = next;
                    *v.var_diff_start_time.lock() = Some(now);
                    *v.var_diff_shares_found.lock() = 0;
                    *v.var_diff_window.lock() = 0;

                    if log_stats {
                        let observed_spm = if elapsed > 0.0 { (shares / elapsed) * 60.0 } else { 0.0 };
                        info!(
                            "{} VarDiff: {:.1} spm (target {:.1}), shares={}, window={:.0}s, diff {:.0} -> {:.0}",
                            prefix, observed_spm, expected_spm, shares as i64, elapsed, current, next
                        );
                    }
                }
            }
        });
    }
}

fn format_hashrate(ghs: f64) -> String {
    if ghs < 1.0 {
        format!("{:.2}MH/s", ghs * 1000.0)
    } else if ghs < 1000.0 {
        format!("{:.2}GH/s", ghs)
    } else {
        format!("{:.2}TH/s", ghs / 1000.0)
    }
}

// Trait for kaspa API operations
#[async_trait::async_trait]
pub trait KaspaApiTrait: Send + Sync {
    async fn get_block_template(
        &self,
        wallet_addr: &str,
        remote_app: &str,
        canxium_addr: &str,
    ) -> Result<Block, Box<dyn std::error::Error + Send + Sync>>;

    async fn submit_block(&self, block: Block) -> Result<kaspa_rpc_core::SubmitBlockResponse, Box<dyn std::error::Error + Send + Sync>>;

    /// Get balances by addresses (for Prometheus metrics)
    /// Get balances for addresses
    async fn get_balances_by_addresses(&self, addresses: &[String])
    -> Result<Vec<(String, u64)>, Box<dyn std::error::Error + Send + Sync>>;

    async fn get_current_block_color(&self, block_hash: &str) -> Result<bool, Box<dyn std::error::Error + Send + Sync>>;
}

#[cfg(test)]
mod retention_tests {
    use super::*;
    use crate::mining_state::MiningState;
    use std::sync::Arc;
    use tokio::sync::mpsc;

    fn work(raw: &str, job: &str, template: u8) -> SubmitKey {
        SubmitKey::Wire(WireSubmitKey {
            worker: "fixture".into(),
            template: kaspa_hashes::Hash::from_bytes([template; 32]),
            timestamp: 100,
            job_id: job.parse().unwrap(),
            nonce: u64::from_str_radix(nonce_digits(raw).unwrap(), 16).unwrap(),
        })
    }

    #[test]
    fn numeric_submission_identity_and_template_isolation() {
        let now = Instant::now();
        let mut cache = DuplicateSubmitGuard::new(Duration::from_secs(180), 8);
        let key = work("0x000a", "007", 1);
        assert!(cache.reserve(key.clone(), now).is_ok());
        assert!(cache.reserve(work("A", "7", 1), now) == Err(ReserveError::Duplicate(DuplicateSubmitOutcome::InFlight)));
        cache.complete(&key, now, DuplicateSubmitOutcome::Accepted);
        assert!(cache.reserve(work("0X0A", "7", 1), now) == Err(ReserveError::Duplicate(DuplicateSubmitOutcome::Accepted)));
        assert!(cache.reserve(work("a", "7", 2), now).is_ok());
        assert!(cache.reserve(work("b", "7", 1), now).is_ok());
        assert!(cache.reserve(work("a", "8", 1), now).is_ok());
        let mut different_timestamp = key;
        if let SubmitKey::Wire(wire) = &mut different_timestamp {
            wire.timestamp = 101;
        } else {
            unreachable!();
        }
        assert!(cache.reserve(different_timestamp, now).is_ok());
        assert_eq!(cache.entries.len(), 5);
    }

    #[test]
    fn submission_nonce_validation() {
        for raw in ["", "0x", "0X", "+1", "1 2", "00x1", "0x0x1", "10000000000000000", "☃"] {
            assert!(nonce_digits(raw).is_err());
        }
        for (raw, expected) in [("0xFFFFFFFFFFFFFFFF", u64::MAX), ("0", 0)] {
            let SubmitKey::Wire(wire) = work(raw, "1", 0) else { unreachable!() };
            assert_eq!(wire.nonce, expected);
        }
    }

    #[test]
    fn active_reservations_survive_capacity_pressure_and_expiry() {
        let mut cache = DuplicateSubmitGuard::new(Duration::from_secs(10), 1);
        let t = Instant::now();
        let later = t + Duration::from_secs(100);
        let a = work("1", "1", 1);
        let b = work("2", "2", 2);
        assert!(cache.reserve(a.clone(), t).is_ok());
        assert!(cache.reserve(b.clone(), later) == Err(ReserveError::Capacity));
        assert!(cache.reserve(a.clone(), later) == Err(ReserveError::Duplicate(DuplicateSubmitOutcome::InFlight)));
        cache.complete(&a, later, DuplicateSubmitOutcome::Accepted);
        assert!(cache.reserve(b.clone(), later + Duration::from_secs(10)) == Err(ReserveError::Capacity));
        assert!(cache.reserve(a, later) == Err(ReserveError::Duplicate(DuplicateSubmitOutcome::Accepted)));
        assert!(cache.reserve(b, later + Duration::from_secs(11)).is_ok());
        assert_eq!(cache.entries.len(), 1);
    }

    #[test]
    fn completion_order_not_reservation_order_controls_expiry() {
        let mut cache = DuplicateSubmitGuard::new(Duration::from_secs(10), 2);
        let t = Instant::now();
        let after = |s| t + Duration::from_secs(s);
        let a = work("1", "1", 1);
        let b = work("2", "2", 2);
        let c = work("3", "3", 3);
        assert!(cache.reserve(a.clone(), t).is_ok());
        assert!(cache.reserve(b.clone(), after(1)).is_ok());
        cache.complete(&b, after(2), DuplicateSubmitOutcome::Bad);
        cache.complete(&a, after(9), DuplicateSubmitOutcome::Accepted);
        cache.complete(&a, after(10), DuplicateSubmitOutcome::Bad); // cannot overwrite terminal state
        assert!(cache.reserve(c, after(13)).is_ok());
        assert!(cache.reserve(a, after(13)) == Err(ReserveError::Duplicate(DuplicateSubmitOutcome::Accepted)));
        assert!(!cache.entries.contains_key(&b));
        assert_eq!(cache.entries.len(), 2);
    }

    #[test]
    fn abandoned_reservation_retains_unknown_outcome() {
        let guard = Arc::new(Mutex::new(DuplicateSubmitGuard::new(Duration::from_secs(180), 1)));
        let key = work("1", "1", 1);
        {
            let _inflight = SubmitReservation::acquire(&guard, key.clone()).ok().unwrap();
            assert!(matches!(
                SubmitReservation::acquire(&guard, key.clone()),
                Err(ReserveError::Duplicate(DuplicateSubmitOutcome::InFlight))
            ));
        }
        assert!(matches!(SubmitReservation::acquire(&guard, key.clone()), Err(ReserveError::Duplicate(DuplicateSubmitOutcome::Unknown))));
        assert!(matches!(SubmitReservation::acquire(&guard, work("2", "2", 2)), Err(ReserveError::Capacity)));
        assert_eq!(guard.lock().entries.len(), 1);
    }

    #[test]
    fn concurrent_submit_has_exactly_one_reservation() {
        let guard = Arc::new(Mutex::new(DuplicateSubmitGuard::new(Duration::from_secs(180), 8)));
        let key = work("1", "1", 1);
        let barrier = Arc::new(std::sync::Barrier::new(8));
        let accepted = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                let guard = Arc::clone(&guard);
                let key = key.clone();
                let barrier = Arc::clone(&barrier);
                let accepted = &accepted;
                scope.spawn(move || {
                    barrier.wait();
                    match SubmitReservation::acquire(&guard, key) {
                        Ok(mut r) => {
                            accepted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            r.finish(DuplicateSubmitOutcome::Accepted);
                        }
                        Err(ReserveError::Duplicate(DuplicateSubmitOutcome::InFlight | DuplicateSubmitOutcome::Accepted)) => {}
                        _ => panic!("unexpected reservation outcome"),
                    }
                });
            }
        });
        assert_eq!(accepted.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert_eq!(guard.lock().entries.len(), 1);
    }

    fn proof(byte: u8) -> SubmitKey {
        SubmitKey::Validated(kaspa_hashes::Hash::from_bytes([byte; 32]))
    }

    #[test]
    fn canonical_work_does_not_depend_on_wire_job_or_worker() {
        let guard = Arc::new(Mutex::new(DuplicateSubmitGuard::new(Duration::from_secs(180), 8)));
        let first = work("42", "1", 1);
        let mut second = work("42", "2", 2); // fallback from another submitted template
        if let SubmitKey::Wire(w) = &mut second {
            w.worker = "other".into();
        }
        let mut r1 = SubmitReservation::acquire(&guard, first.clone()).ok().unwrap();
        let mut w1 = SubmitReservation::acquire(&guard, proof(7)).ok().unwrap();
        let mut r2 = SubmitReservation::acquire(&guard, second.clone()).ok().unwrap();
        assert!(matches!(SubmitReservation::acquire(&guard, proof(7)), Err(ReserveError::Duplicate(DuplicateSubmitOutcome::InFlight))));
        r2.release_unprocessed_wire();
        w1.finish(DuplicateSubmitOutcome::Accepted);
        r1.finish(DuplicateSubmitOutcome::Accepted);
        assert!(matches!(SubmitReservation::acquire(&guard, proof(7)), Err(ReserveError::Duplicate(DuplicateSubmitOutcome::Accepted))));
        assert!(matches!(SubmitReservation::acquire(&guard, first), Err(ReserveError::Duplicate(DuplicateSubmitOutcome::Accepted))));
        assert!(SubmitReservation::acquire(&guard, second).is_ok());
        assert!(SubmitReservation::acquire(&guard, proof(8)).is_ok());
    }

    #[test]
    fn unknown_validated_work_survives_alias_and_request_cancellation() {
        let guard = Arc::new(Mutex::new(DuplicateSubmitGuard::new(Duration::from_secs(180), 4)));
        {
            let _r = SubmitReservation::acquire(&guard, work("42", "1", 1)).ok().unwrap();
            let _w = SubmitReservation::acquire(&guard, proof(7)).ok().unwrap();
        }
        let mut alias = SubmitReservation::acquire(&guard, work("42", "2", 2)).ok().unwrap();
        assert!(matches!(SubmitReservation::acquire(&guard, proof(7)), Err(ReserveError::Duplicate(DuplicateSubmitOutcome::Unknown))));
        alias.release_unprocessed_wire();
        assert_eq!(guard.lock().entries.len(), 2);
    }

    #[test]
    fn shared_capacity_cannot_evict_a_validated_reservation() {
        let guard = Arc::new(Mutex::new(DuplicateSubmitGuard::new(Duration::from_secs(180), 3)));
        let mut r = SubmitReservation::acquire(&guard, work("42", "1", 1)).ok().unwrap();
        let mut w = SubmitReservation::acquire(&guard, proof(7)).ok().unwrap();
        let mut alias = SubmitReservation::acquire(&guard, work("42", "2", 2)).ok().unwrap();
        assert!(matches!(SubmitReservation::acquire(&guard, proof(8)), Err(ReserveError::Capacity)));
        alias.release_unprocessed_wire();
        assert_eq!(guard.lock().entries.len(), 2);
        assert!(matches!(SubmitReservation::acquire(&guard, proof(7)), Err(ReserveError::Duplicate(DuplicateSubmitOutcome::InFlight))));
        // The wire-release function must never release a validated key.
        w.release_unprocessed_wire();
        assert!(matches!(SubmitReservation::acquire(&guard, proof(7)), Err(ReserveError::Duplicate(DuplicateSubmitOutcome::InFlight))));
        w.finish(DuplicateSubmitOutcome::Accepted);
        r.finish(DuplicateSubmitOutcome::Accepted);
    }

    #[test]
    fn concurrent_distinct_requests_share_only_one_validated_reservation() {
        let guard = Arc::new(Mutex::new(DuplicateSubmitGuard::new(Duration::from_secs(180), 32)));
        let barrier = Arc::new(std::sync::Barrier::new(8));
        let wins = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for id in 1..=8 {
                let guard = Arc::clone(&guard);
                let barrier = Arc::clone(&barrier);
                let wins = &wins;
                scope.spawn(move || {
                    let mut r = SubmitReservation::acquire(&guard, work("42", &id.to_string(), 1)).ok().unwrap();
                    barrier.wait();
                    match SubmitReservation::acquire(&guard, proof(7)) {
                        Ok(mut w) => {
                            wins.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            w.finish(DuplicateSubmitOutcome::Accepted);
                            r.finish(DuplicateSubmitOutcome::Accepted);
                        }
                        Err(ReserveError::Duplicate(DuplicateSubmitOutcome::InFlight | DuplicateSubmitOutcome::Accepted)) => {
                            r.release_unprocessed_wire()
                        }
                        _ => panic!("unexpected work outcome"),
                    }
                });
            }
        });
        assert_eq!(wins.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert_eq!(guard.lock().entries.len(), 2);
    }

    fn key(i: u64, validated: bool) -> SubmitKey {
        let mut bytes = [0u8; 32];
        bytes[..8].copy_from_slice(&i.to_le_bytes());
        let hash = kaspa_hashes::Hash::from_bytes(bytes);
        if validated {
            SubmitKey::Validated(hash)
        } else {
            SubmitKey::Wire(WireSubmitKey { worker: "fixture".into(), template: hash, timestamp: 100, job_id: i, nonce: i })
        }
    }
    #[test]
    fn full_capacity_retains_all_unexpired_accepted_work() {
        let start = Instant::now();
        let t = start;
        let mut g = DuplicateSubmitGuard::new(Duration::from_secs(180), 50_000);
        for i in 1..=25_000 {
            for validated in [false, true] {
                let k = key(i, validated);
                assert!(g.reserve(k.clone(), t).is_ok());
                g.complete(&k, t, DuplicateSubmitOutcome::Accepted);
            }
        }
        assert_eq!(g.entries.len(), 50_000);
        assert_eq!(g.order.len(), 50_000);
        assert!(g.reserve(key(25_001, false), t) == Err(ReserveError::Capacity));
        for i in 1..=25_000 {
            assert!(
                g.reserve(key(i, true), t + Duration::from_secs(180)) == Err(ReserveError::Duplicate(DuplicateSubmitOutcome::Accepted))
            );
        }
        let fill_ms = start.elapsed().as_millis();
        assert!(g.reserve(key(25_001, false), t + Duration::from_secs(181)).is_ok());
        assert_eq!(g.entries.len(), 1);
        assert!(g.order.is_empty());
        println!("SHARE_CAPACITY_PASS records=50000 accepted=25000 duplicate_checks=25000 fill_and_check_ms={fill_ms}");
    }
    #[test]
    fn alias_storm_cannot_grow_completed_cache() {
        let guard = Arc::new(Mutex::new(DuplicateSubmitGuard::new(Duration::from_secs(180), 50_000)));
        let mut first = SubmitReservation::acquire(&guard, key(1, false)).ok().unwrap();
        let mut proof = SubmitReservation::acquire(&guard, key(1, true)).ok().unwrap();
        proof.finish(DuplicateSubmitOutcome::Accepted);
        first.finish(DuplicateSubmitOutcome::Accepted);
        let start = Instant::now();
        for i in 2..=50_001 {
            let mut wire = SubmitReservation::acquire(&guard, key(i, false)).ok().unwrap();
            assert!(matches!(
                SubmitReservation::acquire(&guard, key(1, true)),
                Err(ReserveError::Duplicate(DuplicateSubmitOutcome::Accepted))
            ));
            wire.release_unprocessed_wire();
        }
        let cache = guard.lock();
        assert_eq!(cache.entries.len(), 2);
        assert_eq!(cache.order.len(), 2);
        println!("ALIAS_STORM_PASS aliases=50000 retained=2 elapsed_ms={}", start.elapsed().as_millis());
    }

    fn test_ctx() -> Arc<StratumContext> {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let accept_handle = tokio::spawn(async move { listener.accept().await });
            let _stream = tokio::net::TcpStream::connect(addr).await.unwrap();
            let (accepted_stream, _) = accept_handle.await.unwrap().unwrap();
            let state = Arc::new(MiningState::new());
            let (tx, _rx) = mpsc::unbounded_channel();
            StratumContext::new("127.0.0.1".to_string(), 12345, accepted_stream, state, tx)
        })
    }

    #[test]
    fn set_client_vardiff_does_not_recreate_pruned_stats() {
        let handler = ShareHandler::new("test-instance".to_string());
        let ctx = test_ctx();
        *ctx.worker_name.lock() = "ghost".to_string();
        *ctx.wallet_addr.lock() = "kaspatest:ghost".to_string();

        handler.get_create_stats(&ctx);
        assert_eq!(handler.stats.lock().len(), 1);

        handler.stats.lock().clear();
        assert!(handler.stats.lock().is_empty());

        let previous = handler.set_client_vardiff(&ctx, 512.0);
        assert_eq!(previous, 0.0, "vardiff should fall back to mining-state diff when stats were pruned");
        assert!(handler.stats.lock().is_empty(), "job/vardiff paths must not recreate pruned stats");

        handler.get_create_stats(&ctx);
        assert_eq!(handler.stats.lock().len(), 1, "authorize/submit lifecycle may recreate stats");
    }
}

#[cfg(test)]
mod exact_submit_regression {
    use super::*;
    use crate::mining_state::{Job, MiningState};
    use kaspa_consensus_core::config::genesis::TESTNET_GENESIS;
    use tokio::{
        io::{AsyncBufReadExt, BufReader},
        net::{TcpListener, TcpStream},
    };

    type Error = Box<dyn std::error::Error + Send + Sync>;
    struct NoRpc;
    #[async_trait::async_trait]
    impl KaspaApiTrait for NoRpc {
        async fn get_block_template(&self, _: &str, _: &str, _: &str) -> Result<Block, Error> {
            panic!("unexpected template")
        }
        async fn submit_block(&self, _: Block) -> Result<kaspa_rpc_core::SubmitBlockResponse, Error> {
            panic!("unexpected submission")
        }
        async fn get_balances_by_addresses(&self, _: &[String]) -> Result<Vec<(String, u64)>, Error> {
            panic!("unexpected balances")
        }
        async fn get_current_block_color(&self, _: &str) -> Result<bool, Error> {
            panic!("unexpected color query")
        }
    }

    #[tokio::test]
    async fn submit_before_authorization_is_not_a_stale_job() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (accepted, client) = tokio::join!(listener.accept(), TcpStream::connect(listener.local_addr().unwrap()));
        let (server, peer) = accepted.unwrap();
        let ctx = StratumContext::new_owned("fixture".into(), peer.port(), server, Arc::new(MiningState::new()));
        let handler = ShareHandler::new("preauth-test".into());
        let mut reader = BufReader::new(client.unwrap());
        for (id, expected) in [(1, 24), (2, 21)] {
            if id == 2 {
                *ctx.wallet_addr.lock() = "fixture".into();
            }
            let event = JsonRpcEvent {
                jsonrpc: "2.0".into(),
                method: "mining.submit".into(),
                id: Some(Value::from(id)),
                params: vec![Value::from("fixture.worker"), Value::from(0), Value::from("ab")],
            };
            let outcome = handler.handle_submit(ctx.clone(), event, Arc::new(NoRpc)).await;
            assert_eq!(outcome.is_err(), expected == 24);
            let mut line = String::new();
            tokio::time::timeout(std::time::Duration::from_secs(2), reader.read_line(&mut line)).await.unwrap().unwrap();
            let reply: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(reply["id"], id);
            assert_eq!(reply["error"][0], expected);
        }
        assert_eq!(*handler.overall.shares_found.lock(), 0);
        assert_eq!(*handler.overall.invalid_shares.lock(), 0);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn old_future_and_zero_return_stale_on_loopback() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (accepted, client) = tokio::join!(listener.accept(), TcpStream::connect(addr));
        let (server, peer) = accepted.unwrap();
        assert!(peer.ip().is_loopback());
        let state = Arc::new(MiningState::new());
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let ctx = StratumContext::new("127.0.0.1".into(), peer.port(), server, state.clone(), tx);
        *ctx.wallet_addr.lock() = "fixture".into();
        let mut reader = BufReader::new(client.unwrap());
        let handler = ShareHandler::new("test-slot-reuse".into());
        let block = Block::from(&TESTNET_GENESIS);
        let capacity = u64::from(state.max_jobs());
        for _ in 0..=capacity {
            state.add_job(Job { block: block.clone(), pre_pow_hash: block.header.hash });
        }
        for (i, id) in [1, 1, 0, 2 * capacity + 1].into_iter().enumerate() {
            let event = JsonRpcEvent {
                jsonrpc: "2.0".into(),
                method: "mining.submit".into(),
                id: Some(Value::from(i)),
                params: vec![Value::from("fixture.test"), Value::from(id.to_string()), Value::from("0000000000000001")],
            };
            handler.handle_submit(ctx.clone(), event, Arc::new(NoRpc)).await.unwrap();
            let mut line = String::new();
            tokio::time::timeout(std::time::Duration::from_secs(2), reader.read_line(&mut line)).await.unwrap().unwrap();
            let reply: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(reply["id"], Value::from(i));
            assert_eq!(reply["error"][0], 21);
        }
        assert_eq!(*handler.overall.shares_found.lock(), 0);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn repeated_numeric_nonce_credits_only_one_share() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (accepted, client) = tokio::join!(listener.accept(), TcpStream::connect(addr));
        let (server, peer) = accepted.unwrap();
        assert!(peer.ip().is_loopback());
        let state = Arc::new(MiningState::new());
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let ctx = StratumContext::new("127.0.0.1".into(), peer.port(), server, state.clone(), tx);
        *ctx.wallet_addr.lock() = "fixture".into();
        *ctx.worker_name.lock() = "same-worker".into();
        let mut reader = BufReader::new(client.unwrap());
        let handler = ShareHandler::new("tn13-replay-test".into());
        let block = Block::from(&TESTNET_GENESIS);
        let nonce = 0xabu64;
        let (network, _) = kaspa_pow::State::new(&block.header).check_pow(nonce);
        assert!(!network, "fixture must be a non-block share");
        state.set_stratum_diff(crate::hasher::KaspaDiff {
            hash_value: 17.0,
            diff_value: 1.0,
            target_value: BigUint::from_bytes_be(&[255; 32]),
        });
        let job = state.add_job(Job { block: block.clone(), pre_pow_hash: block.header.hash });
        for (seq, text) in ["00000000000000ab", "AB", "ab", "0x00000000000000ab"].iter().enumerate() {
            let id = if seq % 2 == 0 { Value::from(job.to_string()) } else { Value::from(job) };
            let mut params = vec![Value::from("fixture.same-worker"), id];
            if seq >= 2 {
                params.extend([Value::from("00"), Value::from("00")]);
            }
            params.push(Value::from(*text));
            let event = JsonRpcEvent { jsonrpc: "2.0".into(), method: "mining.submit".into(), id: Some(Value::from(seq)), params };
            handler.handle_submit(ctx.clone(), event, Arc::new(NoRpc)).await.unwrap();
            let mut line = String::new();
            tokio::time::timeout(std::time::Duration::from_secs(2), reader.read_line(&mut line)).await.unwrap().unwrap();
            let reply: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(reply["id"], Value::from(seq));
            assert_eq!(reply["result"], true);
        }
        assert_eq!(*handler.overall.shares_found.lock(), 1);
        assert_eq!(*handler.overall.invalid_shares.lock(), 0);

        // A different nonce for the same job must still be credited.
        let next_nonce = nonce + 1;
        assert!(!kaspa_pow::State::new(&block.header).check_pow(next_nonce).0);
        let event = JsonRpcEvent {
            jsonrpc: "2.0".into(),
            method: "mining.submit".into(),
            id: Some(Value::from(5)),
            params: vec![Value::from("fixture.same-worker"), Value::from(job), Value::from(format!("{next_nonce:016x}"))],
        };
        handler.handle_submit(ctx.clone(), event, Arc::new(NoRpc)).await.unwrap();
        let mut line = String::new();
        tokio::time::timeout(std::time::Duration::from_secs(2), reader.read_line(&mut line)).await.unwrap().unwrap();
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reply["result"], true);
        assert_eq!(*handler.overall.shares_found.lock(), 2);
    }

    #[tokio::test]
    async fn reissued_work_credits_once_but_another_template_is_independent() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (accepted, client) = tokio::join!(listener.accept(), TcpStream::connect(addr));
        let (server, peer) = accepted.unwrap();
        assert!(peer.ip().is_loopback());
        let state = Arc::new(MiningState::new());
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let ctx = StratumContext::new("127.0.0.1".into(), peer.port(), server, state.clone(), tx);
        *ctx.wallet_addr.lock() = "fixture".into();
        *ctx.worker_name.lock() = "same-worker".into();
        let mut reader = BufReader::new(client.unwrap());
        let handler = ShareHandler::new("tn13-template-test".into());
        let mut block = Block::from(&TESTNET_GENESIS);
        state.set_stratum_diff(crate::hasher::KaspaDiff {
            hash_value: 17.0,
            diff_value: 1.0,
            target_value: BigUint::from_bytes_be(&[255; 32]),
        });
        for (seq, expected_credits) in [1, 1, 2].into_iter().enumerate() {
            if seq == 2 {
                let header = Arc::make_mut(&mut block.header);
                header.timestamp += 1;
                header.finalize();
            }
            assert!(!kaspa_pow::State::new(&block.header).check_pow(0xab).0);
            let job = state.add_job(Job { block: block.clone(), pre_pow_hash: block.header.hash });
            let event = JsonRpcEvent {
                jsonrpc: "2.0".into(),
                method: "mining.submit".into(),
                id: Some(Value::from(seq)),
                params: vec![Value::from("fixture.same-worker"), Value::from(job), Value::from("ab")],
            };
            handler.handle_submit(ctx.clone(), event, Arc::new(NoRpc)).await.unwrap();
            let mut line = String::new();
            tokio::time::timeout(std::time::Duration::from_secs(2), reader.read_line(&mut line)).await.unwrap().unwrap();
            let reply: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(reply["id"], Value::from(seq));
            assert_eq!(*handler.overall.shares_found.lock(), expected_credits, "submission {seq}");
            if seq == 1 {
                assert_eq!(reply["error"][0], 22);
            } else {
                assert_eq!(reply["result"], true);
            }
        }
    }
}

#[cfg(test)]
mod tn13_handler_qa {
    use super::*;
    use crate::{
        hasher::KaspaDiff,
        mining_state::{Job, MiningState},
    };
    use kaspa_consensus_core::{config::genesis::TESTNET_GENESIS, hashing::header};
    use kaspa_rpc_core::{SubmitBlockRejectReason, SubmitBlockReport, SubmitBlockResponse};
    use num_bigint::BigUint;
    use std::sync::atomic::AtomicUsize;
    use tokio::{
        io::{AsyncBufReadExt, BufReader},
        net::{TcpListener, TcpStream},
    };

    type TestError = Box<dyn std::error::Error + Send + Sync>;
    #[derive(Clone, Copy, Debug)]
    enum Reply {
        Accept,
        Invalid,
        Ibd,
        Full,
        Lost,
        Pending,
        Template,
    }

    struct FakeNode {
        reply: Reply,
        submits: AtomicUsize,
        observations: AtomicUsize,
        expected_hash: kaspa_hashes::Hash,
    }

    #[async_trait::async_trait]
    impl KaspaApiTrait for FakeNode {
        async fn get_block_template(&self, _: &str, _: &str, _: &str) -> Result<Block, TestError> {
            assert!(matches!(self.reply, Reply::Template));
            Ok(Block::from(&TESTNET_GENESIS))
        }
        async fn submit_block(&self, block: Block) -> Result<SubmitBlockResponse, TestError> {
            assert_eq!(block.header.hash, self.expected_hash);
            assert_eq!(header::hash(&block.header), self.expected_hash);
            self.submits.fetch_add(1, Ordering::Relaxed);
            let report = match self.reply {
                Reply::Pending => std::future::pending().await,
                Reply::Template => panic!("unexpected submission"),
                Reply::Accept => SubmitBlockReport::Success,
                Reply::Invalid => SubmitBlockReport::Reject(SubmitBlockRejectReason::BlockInvalid),
                Reply::Ibd => SubmitBlockReport::Reject(SubmitBlockRejectReason::IsInIBD),
                Reply::Full => SubmitBlockReport::Reject(SubmitBlockRejectReason::RouteIsFull),
                Reply::Lost => return Err(std::io::Error::other("fixture transport lost").into()),
            };
            Ok(SubmitBlockResponse { report })
        }
        async fn get_balances_by_addresses(&self, _: &[String]) -> Result<Vec<(String, u64)>, TestError> {
            panic!("fixture must never query a wallet");
        }
        async fn get_current_block_color(&self, _: &str) -> Result<bool, TestError> {
            assert!(matches!(self.reply, Reply::Accept));
            self.observations.fetch_add(1, Ordering::Relaxed);
            Ok(true)
        }
    }

    async fn session() -> (Arc<StratumContext>, BufReader<TcpStream>, Arc<MiningState>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        assert!(addr.ip().is_loopback());
        let (a, b) = tokio::join!(listener.accept(), TcpStream::connect(addr));
        let (server, peer) = a.unwrap();
        assert!(peer.ip().is_loopback());
        let state = Arc::new(MiningState::new());
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let ctx = StratumContext::new("127.0.0.1".into(), peer.port(), server, state.clone(), tx);
        *ctx.wallet_addr.lock() = "fixture".into();
        *ctx.worker_name.lock() = "tn13-offline-fixture".into();
        (ctx, BufReader::new(b.unwrap()), state)
    }
    fn register(state: &MiningState, block: &Block, credit: f64, target: BigUint) -> u64 {
        let job = Job { block: block.clone(), pre_pow_hash: header::hash_override_nonce_time(&block.header, 0, 0) };
        let pending = state.prepare_job(job, KaspaDiff { target_value: target, diff_value: 1.0, hash_value: credit }).unwrap();
        let id = pending.id();
        pending.commit();
        id
    }
    async fn submit(
        handler: &ShareHandler,
        ctx: &Arc<StratumContext>,
        reader: &mut BufReader<TcpStream>,
        api: &Arc<FakeNode>,
        request: u64,
        job: u64,
        nonce: u64,
    ) -> Value {
        let event = JsonRpcEvent {
            jsonrpc: "2.0".into(),
            method: "mining.submit".into(),
            id: Some(Value::from(request)),
            params: vec![Value::from("fixture.tn13-offline-fixture"), Value::from(job.to_string()), Value::from(format!("{nonce:016x}"))],
        };
        tokio::time::timeout(Duration::from_secs(6), handler.handle_submit(ctx.clone(), event, api.clone())).await.unwrap().unwrap();
        let mut line = String::new();
        let count = tokio::time::timeout(Duration::from_secs(2), reader.read_line(&mut line)).await.unwrap().unwrap();
        assert!(count > 0 && count < 8192);
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reply["id"], Value::from(request));
        reply
    }

    #[tokio::test(flavor = "current_thread")]
    async fn typed_node_outcomes_and_aliases_over_actual_loopback() {
        let _serial = crate::kgw_block_policy::CONFIRMATION_TEST_SERIAL.lock().await;
        // Only a known immutable proof is checked. No nonce search or real node.
        let block = Block::from(&TESTNET_GENESIS);
        let nonce = block.header.nonce;
        assert!(kaspa_pow::State::new(&block.header).check_pow(nonce).0);
        for mode in [Reply::Accept, Reply::Invalid, Reply::Ibd, Reply::Full, Reply::Lost] {
            let (ctx, mut reader, state) = session().await;
            let target = (BigUint::from(1u32) << 256usize) - BigUint::from(1u32);
            let first = register(&state, &block, 11.0, target.clone());
            let alias = register(&state, &block, 11.0, target);
            let handler = ShareHandler::new("tn13-local-qa".into());
            let api = Arc::new(FakeNode {
                reply: mode,
                submits: AtomicUsize::new(0),
                observations: AtomicUsize::new(0),
                expected_hash: block.header.hash,
            });
            let first_reply = submit(&handler, &ctx, &mut reader, &api, 1, first, nonce).await;
            let repeated = submit(&handler, &ctx, &mut reader, &api, 2, first, nonce).await;
            let alias_reply = submit(&handler, &ctx, &mut reader, &api, 3, alias, nonce).await;
            if matches!(mode, Reply::Accept) {
                assert_eq!(first_reply["result"], true);
                assert_eq!(repeated["result"], true);
                assert_eq!(alias_reply["error"][0], 22);
                tokio::time::timeout(Duration::from_secs(2), async {
                    while *handler.overall.blocks_found.lock() != 1 {
                        tokio::task::yield_now().await;
                    }
                })
                .await
                .unwrap();
                assert_eq!(api.observations.load(Ordering::Relaxed), 1);
            } else {
                assert_eq!(first_reply["error"][0], 20);
                assert_eq!(repeated["error"][0], 20);
                assert_eq!(alias_reply["error"][0], if matches!(mode, Reply::Invalid) { 22 } else { 20 });
                assert_eq!(api.observations.load(Ordering::Relaxed), 0);
                assert_eq!(*handler.overall.blocks_found.lock(), 0);
            }
            assert_eq!(api.submits.load(Ordering::Relaxed), 1);
            assert_eq!(*handler.overall.shares_found.lock(), i64::from(matches!(mode, Reply::Accept)));
            assert_eq!(*handler.overall.invalid_shares.lock(), i64::from(matches!(mode, Reply::Invalid)));
            assert_eq!(*handler.overall.stale_shares.lock(), 0);
            ctx.disconnect();
            println!("TYPED_HANDLER_PASS {mode:?}");
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn expired_job_cannot_claim_credit_after_slot_reuse() {
        let block = Block::from(&TESTNET_GENESIS);
        let nonce = block.header.nonce.wrapping_add(1);
        let (network, pow) = kaspa_pow::State::new(&block.header).check_pow(nonce);
        assert!(!network, "fixed fixture is a non-block share");
        let exact = BigUint::from_bytes_be(&pow.to_be_bytes());
        let (ctx, mut reader, state) = session().await;
        let first = register(&state, &block, 17.0, exact.clone());

        state.set_stratum_diff(KaspaDiff { target_value: BigUint::from(1u32), diff_value: 99.0, hash_value: 99.0 });
        let handler = ShareHandler::new("tn13-local-vardiff-qa".into());
        let api = Arc::new(FakeNode {
            reply: Reply::Lost,
            submits: AtomicUsize::new(0),
            observations: AtomicUsize::new(0),
            expected_hash: block.header.hash,
        });
        let capacity = u64::from(state.max_jobs());
        let mut latest = first;
        for _ in 0..capacity {
            latest = register(&state, &block, 23.0, exact.clone());
        }
        assert_eq!(latest, first + capacity);
        assert!(state.get_job_with_difficulty(first).is_none());
        assert!(state.get_job_with_difficulty(latest).is_some());
        // Exercise the stale path before and after the replacement has received credit.
        for seq in 1..=1000 {
            assert_eq!(submit(&handler, &ctx, &mut reader, &api, seq, first, nonce).await["error"][0], 21);
        }
        assert_eq!(*handler.overall.invalid_shares.lock(), 0);
        assert_eq!(*handler.overall.shares_found.lock(), 0);
        assert_eq!(submit(&handler, &ctx, &mut reader, &api, 1001, latest, nonce).await["result"], true);
        assert_eq!(submit(&handler, &ctx, &mut reader, &api, 1002, latest, nonce).await["result"], true);
        assert_eq!(submit(&handler, &ctx, &mut reader, &api, 1003, first, nonce).await["error"][0], 21);
        assert_eq!(*handler.overall.shares_found.lock(), 1);
        assert_eq!(*handler.get_create_stats(&ctx).shares_diff.lock(), 23.0);
        assert_eq!(api.submits.load(Ordering::Relaxed), 0);
        ctx.disconnect();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn issued_target_and_credit_survive_vardiff_and_wire_replay() {
        let block = Block::from(&TESTNET_GENESIS);
        let nonce = block.header.nonce.wrapping_add(1);
        let (network, pow) = kaspa_pow::State::new(&block.header).check_pow(nonce);
        assert!(!network, "fixed fixture is a non-block share");
        let exact = BigUint::from_bytes_be(&pow.to_be_bytes());
        let (ctx, mut reader, state) = session().await;
        let first = register(&state, &block, 17.0, exact.clone());
        let alias = register(&state, &block, 17.0, exact);
        state.set_stratum_diff(KaspaDiff { target_value: BigUint::from(1u32), diff_value: 99.0, hash_value: 99.0 });
        let handler = ShareHandler::new("tn13-local-vardiff-qa".into());
        let api = Arc::new(FakeNode {
            reply: Reply::Lost,
            submits: AtomicUsize::new(0),
            observations: AtomicUsize::new(0),
            expected_hash: block.header.hash,
        });
        assert_eq!(submit(&handler, &ctx, &mut reader, &api, 1, first, nonce).await["result"], true);
        assert_eq!(submit(&handler, &ctx, &mut reader, &api, 2, first, nonce).await["result"], true);
        assert_eq!(submit(&handler, &ctx, &mut reader, &api, 3, alias, nonce).await["error"][0], 22);
        assert_eq!(submit(&handler, &ctx, &mut reader, &api, 4, first + 300, nonce).await["error"][0], 21);
        assert_eq!(submit(&handler, &ctx, &mut reader, &api, 5, first + 300, nonce).await["error"][0], 21);
        assert_eq!(*handler.overall.shares_found.lock(), 1);
        assert_eq!(*handler.overall.invalid_shares.lock(), 0);
        let stats = handler.get_create_stats(&ctx);
        assert_eq!(*stats.shares_diff.lock(), 17.0);
        assert_eq!(api.submits.load(Ordering::Relaxed), 0);
        ctx.disconnect();
        println!("VARDIFF_HANDLER_WIRE_PASS");
    }

    fn mock(reply: Reply, block: &Block) -> Arc<FakeNode> {
        Arc::new(FakeNode { reply, submits: AtomicUsize::new(0), observations: AtomicUsize::new(0), expected_hash: block.header.hash })
    }

    #[tokio::test(flavor = "current_thread")]
    async fn pending_and_cancelled_work_never_acknowledges_success() {
        let (ctx, mut reader, state) = session().await;
        let block = Block::from(&TESTNET_GENESIS);
        let nonce = block.header.nonce;
        let job = register(&state, &block, 17.0, BigUint::from(1u32));
        let alias = register(&state, &block, 17.0, BigUint::from(1u32));
        let handler = ShareHandler::new("tn13-cancel".into());
        let api = mock(Reply::Pending, &block);
        let event = JsonRpcEvent {
            jsonrpc: "2.0".into(),
            method: "mining.submit".into(),
            id: Some(Value::from(1)),
            params: vec![Value::from("fixture.tn13-offline-fixture"), Value::from(job), Value::from(format!("{nonce:016x}"))],
        };
        let mut first = Box::pin(handler.handle_submit(ctx.clone(), event, api.clone()));
        // Poll the first request to the fake RPC wait without sleeping.
        tokio::select! {
            biased;
            _ = &mut first => panic!("blocked RPC must remain pending"),
            _ = std::future::ready(()) => {}
        }
        assert_eq!(api.submits.load(Ordering::Relaxed), 1);
        for (seq, id) in [(2, job), (3, alias)] {
            assert_eq!(submit(&handler, &ctx, &mut reader, &api, seq, id, nonce).await["error"][0], 22);
        }
        drop(first);
        for (seq, id) in [(4, job), (5, alias)] {
            let reply = submit(&handler, &ctx, &mut reader, &api, seq, id, nonce).await;
            assert_eq!(reply["error"][0], 20);
            assert!(reply["error"][1].as_str().unwrap().contains("unknown"));
        }
        assert_eq!(api.submits.load(Ordering::Relaxed), 1);
        assert_eq!(*handler.overall.shares_found.lock(), 0);
        assert_eq!(*handler.overall.invalid_shares.lock(), 0);
        assert_eq!(*handler.overall.blocks_found.lock(), 0);
        ctx.disconnect();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn node_timeout_returns_unknown_without_another_rpc() {
        let (ctx, mut reader, state) = session().await;
        let block = Block::from(&TESTNET_GENESIS);
        let job = register(&state, &block, 17.0, BigUint::from(1u32));
        let handler = ShareHandler::new("tn13-timeout".into());
        let api = mock(Reply::Pending, &block);
        for seq in 1..=2 {
            let reply = submit(&handler, &ctx, &mut reader, &api, seq, job, block.header.nonce).await;
            assert_eq!(reply["error"][0], 20);
            assert!(reply["error"][1].as_str().unwrap().contains("unknown"));
        }
        assert_eq!(api.submits.load(Ordering::Relaxed), 1);
        assert_eq!(*handler.overall.shares_found.lock(), 0);
        assert_eq!(*handler.overall.invalid_shares.lock(), 0);
        ctx.disconnect();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn difficulty_precedes_notify_and_matches_retained_target() {
        for miner in ["IceRiverMiner", "Bitmain", "BzMiner"] {
            let (ctx, mut reader, state) = session().await;
            *ctx.remote_app.lock() = miner.into();
            let block = Block::from(&TESTNET_GENESIS);
            let api = mock(Reply::Template, &block);
            let shares = Arc::new(ShareHandler::new("tn13-order".into()));
            let client = crate::client_handler::ClientHandler::new(shares, 8192.0, 2, "tn13-order".into());
            client.send_immediate_job_to_client(ctx.clone(), api.clone()).await;
            for method in ["mining.set_difficulty", "mining.notify"] {
                let mut line = String::new();
                let n = tokio::time::timeout(Duration::from_secs(3), reader.read_line(&mut line)).await.unwrap().unwrap();
                assert!(n > 0 && n < 8192);
                let msg: Value = serde_json::from_str(&line).unwrap();
                assert_eq!(msg["method"], method, "miner {miner}");
                if method == "mining.set_difficulty" {
                    assert_eq!(msg["params"][0].as_f64(), Some(8192.0));
                } else {
                    let job = msg["params"][0].as_str().unwrap().parse::<u64>().unwrap();
                    let (issued, diff) = state.get_job_with_difficulty(job).unwrap();
                    assert_eq!(issued.block.header.hash, block.header.hash);
                    assert_eq!(diff.diff_value, 8192.0);
                    assert_eq!(diff.target_value, state.stratum_diff().unwrap().target_value);
                }
            }
            assert_eq!(api.submits.load(Ordering::Relaxed), 0);
            ctx.disconnect();
        }
    }
}

#[cfg(test)]
mod printer_lifecycle {
    use super::*;

    #[tokio::test]
    async fn independent_registrations_do_not_retain_closed_sessions() {
        let first = ShareHandler::new("first".into());
        let other = ShareHandler::new("other".into());
        let a = Arc::downgrade(&first.stats);
        let b = Arc::downgrade(&other.stats);
        let (stop, rx) = watch::channel(false);
        let (keep, rx2) = watch::channel(false);
        first.start_print_stats_thread_with_shutdown(20, rx);
        other.start_print_stats_thread_with_shutdown(20, rx2);
        drop(first);
        drop(other);
        drop(stop);
        tokio::time::timeout(Duration::from_secs(2), async {
            while a.upgrade().is_some() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(b.upgrade().is_some());
        keep.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(2), keep.closed()).await.unwrap();
        tokio::task::yield_now().await;
        assert!(b.upgrade().is_none());
    }
}
