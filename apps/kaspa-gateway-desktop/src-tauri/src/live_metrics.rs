use crate::app_logger;
use crate::price_service;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::Mutex;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveMetric {
    pub value: String,
    pub status: String,
    pub source: String,
    pub updated_at_epoch_ms: i128,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveMetricsSnapshot {
    pub price: LiveMetric,
    pub hashrate: LiveMetric,
    pub difficulty: LiveMetric,
    pub status: String,
}

// The UI ticks every 15 seconds. Network refreshes are deliberately serialized,
// and closely spaced calls share the same fully resolved snapshot.
const MIN_REFRESH_AGE: Duration = Duration::from_secs(30);
const MAX_STALE_AGE_MS: i128 = 10 * 60 * 1000;
const METRICS_LOG_INTERVAL: Duration = Duration::from_secs(5 * 60);

#[derive(Default)]
struct MetricsState {
    snapshot: Option<LiveMetricsSnapshot>,
    last_attempt: Option<Instant>,
    last_log_at: Option<Instant>,
    last_status_signature: String,
}
static METRICS_STATE: OnceLock<Mutex<MetricsState>> = OnceLock::new();

fn state() -> &'static Mutex<MetricsState> {
    METRICS_STATE.get_or_init(|| Mutex::new(MetricsState::default()))
}

fn healthy(metric: &LiveMetric) -> bool {
    metric.status == "ok"
}

fn status_for(price: &LiveMetric, hashrate: &LiveMetric, difficulty: &LiveMetric) -> String {
    let metrics = [price, hashrate, difficulty];
    if metrics.iter().all(|metric| healthy(metric)) {
        "ok".to_string()
    } else if metrics.iter().all(|metric| metric.status == "error") {
        "error".to_string()
    } else {
        "partial".to_string()
    }
}

// On failure show *the last confirmed sample time*, never the attempt time.
// Age is capped so an old number cannot appear indefinitely as a live metric.
fn fallback_metric(failed: LiveMetric, previous: Option<&LiveMetric>, now: i128) -> LiveMetric {
    if healthy(&failed) {
        return failed;
    }
    if let Some(previous) = previous
        && matches!(previous.status.as_str(), "ok" | "stale")
        && previous.updated_at_epoch_ms > 0
        && previous.updated_at_epoch_ms <= now
        && now - previous.updated_at_epoch_ms <= MAX_STALE_AGE_MS
        && !previous.value.is_empty()
        && previous.value != "Error"
    {
        return LiveMetric {
            value: previous.value.clone(),
            status: "stale".to_string(),
            source: previous.source.clone(),
            updated_at_epoch_ms: previous.updated_at_epoch_ms,
            error: failed.error,
        };
    }
    failed
}

fn recover_snapshot(
    current: LiveMetricsSnapshot,
    prior: Option<&LiveMetricsSnapshot>,
) -> LiveMetricsSnapshot {
    let now = now_ms();
    let price = fallback_metric(current.price, prior.map(|s| &s.price), now);
    let hashrate = fallback_metric(current.hashrate, prior.map(|s| &s.hashrate), now);
    let difficulty = fallback_metric(current.difficulty, prior.map(|s| &s.difficulty), now);
    LiveMetricsSnapshot {
        status: status_for(&price, &hashrate, &difficulty),
        price,
        hashrate,
        difficulty,
    }
}

fn failure_details(s: &LiveMetricsSnapshot) -> String {
    [
        ("price", &s.price),
        ("hashrate", &s.hashrate),
        ("difficulty", &s.difficulty),
    ]
    .iter()
    .filter(|(_, m)| m.status != "ok")
    .map(|(name, m)| {
        format!(
            "{name}:status={} source={} last_good_ms={} cause={}",
            m.status,
            m.source,
            m.updated_at_epoch_ms,
            m.error.as_deref().unwrap_or("unknown")
        )
    })
    .collect::<Vec<_>>()
    .join(" | ")
}

fn now_ms() -> i128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i128)
        .unwrap_or_default()
}

fn ok_metric_at(value: String, source: &str, fetched_at_ms: i128) -> LiveMetric {
    LiveMetric {
        value,
        status: "ok".to_string(),
        source: source.to_string(),
        updated_at_epoch_ms: fetched_at_ms,
        error: None,
    }
}

fn ok_metric(value: String, source: &str) -> LiveMetric {
    ok_metric_at(value, source, now_ms())
}

fn error_metric(source: &str, error: String) -> LiveMetric {
    LiveMetric {
        value: "Error".to_string(),
        status: "error".to_string(),
        source: source.to_string(),
        updated_at_epoch_ms: now_ms(),
        error: Some(error),
    }
}

fn as_f64(value: Option<&Value>) -> f64 {
    match value {
        Some(Value::Number(number)) => number.as_f64().unwrap_or_default(),
        Some(Value::String(text)) => text.replace(',', "").parse::<f64>().unwrap_or_default(),
        _ => 0.0,
    }
}

fn trim_number(value: f64, decimals: usize) -> String {
    let mut text = format!("{value:.decimals$}");

    while text.contains('.') && text.ends_with('0') {
        text.pop();
    }

    if text.ends_with('.') {
        text.pop();
    }

    text
}

fn format_hashrate_from_api(raw_hashrate: f64) -> String {
    // api.kaspa.org/info/hashrate returns a value matching TH/s.
    // Example: 389724 TH/s => 389.72 PH/s.
    let ph = raw_hashrate / 1_000.0;

    if ph >= 1_000.0 {
        format!("{} EH/s", trim_number(ph / 1_000.0, 2))
    } else {
        format!("{} PH/s", trim_number(ph, 2))
    }
}

fn format_difficulty(raw: f64) -> String {
    let units = [
        ("E", 1e18_f64),
        ("P", 1e15_f64),
        ("T", 1e12_f64),
        ("G", 1e9_f64),
        ("M", 1e6_f64),
        ("K", 1e3_f64),
    ];

    for (unit, factor) in units {
        if raw.abs() >= factor {
            return format!("{}{}", trim_number(raw / factor, 2), unit);
        }
    }

    trim_number(raw, 2)
}

async fn fetch_json(client: &reqwest::Client, url: &str) -> Result<Value, String> {
    let response = client
        .get(url)
        .header("accept", "application/json")
        .send()
        .await
        .map_err(|error| format!("{url}: request failed: {error}"))?;

    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|error| format!("{url}: failed reading response: {error}"))?;

    if !status.is_success() {
        return Err(format!(
            "{url}: HTTP {status}: {}",
            text.chars().take(160).collect::<String>()
        ));
    }

    serde_json::from_str::<Value>(&text).map_err(|error| {
        format!(
            "{url}: invalid JSON: {error}; sample={}",
            text.chars().take(160).collect::<String>()
        )
    })
}

async fn fetch_price_metric() -> LiveMetric {
    match price_service::get_kaspa_prices().await {
        Ok(snapshot) => {
            let usd = snapshot.prices.get("usd").copied().unwrap_or_default();
            if !usd.is_finite() || usd <= 0.0 {
                error_metric(
                    &snapshot.source,
                    "missing or invalid positive USD price".to_string(),
                )
            } else {
                ok_metric_at(
                    format!("{usd:.4} USD"),
                    &snapshot.source,
                    snapshot.fetched_at_ms,
                )
            }
        }
        Err(error) => error_metric("price_service", error),
    }
}

async fn fetch_hashrate_metric(client: &reqwest::Client) -> LiveMetric {
    match fetch_json(client, "https://api.kaspa.org/info/hashrate").await {
        Ok(json) => {
            let raw = as_f64(json.get("hashrate"));
            if !raw.is_finite() || raw <= 0.0 {
                error_metric(
                    "api.kaspa.org/info/hashrate",
                    format!("invalid nonpositive hashrate: {raw}"),
                )
            } else {
                ok_metric(format_hashrate_from_api(raw), "api.kaspa.org/info/hashrate")
            }
        }
        Err(error) => error_metric("api.kaspa.org/info/hashrate", error),
    }
}

async fn fetch_difficulty_metric(client: &reqwest::Client) -> LiveMetric {
    match fetch_json(client, "https://api.kaspa.org/info/blockdag").await {
        Ok(json) => {
            let raw = as_f64(json.get("difficulty"));
            if !raw.is_finite() || raw <= 0.0 {
                error_metric(
                    "api.kaspa.org/info/blockdag",
                    format!("invalid nonpositive difficulty: {raw}"),
                )
            } else {
                ok_metric(format_difficulty(raw), "api.kaspa.org/info/blockdag")
            }
        }
        Err(error) => error_metric("api.kaspa.org/info/blockdag", error),
    }
}

async fn build_snapshot() -> LiveMetricsSnapshot {
    let client = match reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(4))
        .timeout(Duration::from_secs(10))
        .user_agent("KaspaGateway/0.1.6 live-metrics")
        .build()
    {
        Ok(client) => client,
        Err(error) => {
            let error = format!("failed to build HTTP client: {error}");
            return LiveMetricsSnapshot {
                price: error_metric("live_metrics", error.clone()),
                hashrate: error_metric("live_metrics", error.clone()),
                difficulty: error_metric("live_metrics", error),
                status: "partial".to_string(),
            };
        }
    };

    // Independent metrics run concurrently; slow providers no longer multiply
    // response latency. A shared async lock prevents stacked refreshes.
    let (price, hashrate, difficulty) = tokio::join!(
        fetch_price_metric(),
        fetch_hashrate_metric(&client),
        fetch_difficulty_metric(&client)
    );
    LiveMetricsSnapshot {
        status: status_for(&price, &hashrate, &difficulty),
        price,
        hashrate,
        difficulty,
    }
}

async fn cached_snapshot(force: bool) -> LiveMetricsSnapshot {
    let mut guard = state().lock().await;
    if !force
        && let (Some(snapshot), Some(at)) = (&guard.snapshot, guard.last_attempt)
        && at.elapsed() < MIN_REFRESH_AGE
    {
        return snapshot.clone();
    }

    let current = build_snapshot().await;
    let merged = recover_snapshot(current, guard.snapshot.as_ref());
    let signature = format!(
        "{}/{}/{}",
        merged.price.status, merged.hashrate.status, merged.difficulty.status
    );
    let should_log = signature != guard.last_status_signature
        || guard
            .last_log_at
            .is_none_or(|at| at.elapsed() >= METRICS_LOG_INTERVAL);
    if should_log {
        let details = failure_details(&merged);
        app_logger::log_info(
            "live_metrics",
            &format!(
                "snapshot built status={} price={} hashrate={} difficulty={} details={}",
                merged.status,
                merged.price.value,
                merged.hashrate.value,
                merged.difficulty.value,
                if details.is_empty() { "none" } else { &details }
            ),
        );
        guard.last_log_at = Some(Instant::now());
        guard.last_status_signature = signature;
    }
    guard.snapshot = Some(merged.clone());
    guard.last_attempt = Some(Instant::now());
    merged
}

#[tauri::command]
pub async fn kgw_live_metrics_snapshot() -> Result<LiveMetricsSnapshot, String> {
    Ok(cached_snapshot(false).await)
}

#[tauri::command]
pub async fn kgw_live_metrics_refresh_now() -> Result<LiveMetricsSnapshot, String> {
    Ok(cached_snapshot(true).await)
}

#[cfg(test)]
mod stability_tests {
    use super::*;

    fn metric(value: &str, status: &str, updated: i128) -> LiveMetric {
        LiveMetric {
            value: value.to_string(),
            status: status.to_string(),
            source: "test-source".to_string(),
            updated_at_epoch_ms: updated,
            error: (status != "ok").then(|| "network timeout".to_string()),
        }
    }

    #[test]
    fn transient_error_preserves_last_good_with_real_timestamp() {
        let now = now_ms();
        let old = metric("355.31 PH/s", "ok", now - 25_000);
        let failure = metric("Error", "error", now);
        let retained = fallback_metric(failure, Some(&old), now);
        assert_eq!(retained.status, "stale");
        assert_eq!(retained.value, "355.31 PH/s");
        assert_eq!(retained.updated_at_epoch_ms, old.updated_at_epoch_ms);
        assert_eq!(retained.error.as_deref(), Some("network timeout"));
    }

    #[test]
    fn expired_data_is_never_masqueraded_as_live() {
        let now = now_ms();
        let old = metric("355.31 PH/s", "ok", now - MAX_STALE_AGE_MS - 1);
        let failure = metric("Error", "error", now);
        let result = fallback_metric(failure, Some(&old), now);
        assert_eq!(result.status, "error");
        assert_eq!(result.value, "Error");
    }

    #[test]
    fn successful_refresh_recovers_from_stale() {
        let now = now_ms();
        let stale = metric("355 PH/s", "stale", now - 300_000);
        let ok = metric("357 PH/s", "ok", now);
        let result = fallback_metric(ok, Some(&stale), now);
        assert_eq!(result.status, "ok");
        assert_eq!(result.value, "357 PH/s");
    }

    #[test]
    fn partial_snapshot_never_reports_all_ok() {
        let now = now_ms();
        assert_eq!(
            status_for(
                &metric("1", "ok", now),
                &metric("2", "stale", now),
                &metric("3", "ok", now)
            ),
            "partial"
        );
        assert_eq!(
            status_for(
                &metric("1", "ok", now),
                &metric("2", "ok", now),
                &metric("3", "ok", now)
            ),
            "ok"
        );
    }

    #[test]
    fn every_provider_failed_is_error_not_partial() {
        let now = now_ms();
        assert_eq!(
            status_for(
                &metric("1", "error", now),
                &metric("2", "error", now),
                &metric("3", "error", now)
            ),
            "error"
        );
    }

    #[test]
    fn invalid_or_missing_metrics_are_not_silent_zero() {
        assert_eq!(as_f64(None), 0.0);
        assert_eq!(as_f64(Some(&serde_json::json!("0"))), 0.0);
        assert!(as_f64(Some(&serde_json::json!("-100"))) <= 0.0);
    }
}
