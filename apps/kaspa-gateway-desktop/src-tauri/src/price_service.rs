use crate::app_logger;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

const CACHE_TTL: Duration = Duration::from_secs(60);
const RETRY_BACKOFF: Duration = Duration::from_secs(15);
const MAX_QUOTE_AGE_MS: i128 = 600_000;
const DISPLAY_CURRENCIES: &[&str] = &[
    "usd", "sar", "eur", "gbp", "chf", "aud", "cad", "jpy", "krw", "rub", "cny", "try", "inr",
    "idr", "hkd", "sgd", "brl",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KaspaPriceSnapshot {
    pub prices: BTreeMap<String, f64>,
    pub source: String,
    // Legacy wire name: provider quote time where available, conservative
    // observation time otherwise. The latter is explicitly identified in source.
    pub fetched_at_ms: i128,
}

#[derive(Debug, Clone)]
struct CachedPrice {
    snapshot: KaspaPriceSnapshot,
    inserted_at: Instant,
}

#[derive(Default)]
struct PriceState {
    cached: Option<CachedPrice>,
    last_failure: Option<(Instant, String)>,
}

static PRICE_CACHE: OnceLock<Mutex<PriceState>> = OnceLock::new();

fn cache() -> &'static Mutex<PriceState> {
    PRICE_CACHE.get_or_init(|| Mutex::new(PriceState::default()))
}

fn now_ms() -> i128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i128)
        .unwrap_or_default()
}

fn valid_epoch(epoch: i128, now: i128) -> bool {
    epoch > 0 && epoch <= now && now - epoch <= MAX_QUOTE_AGE_MS
}

fn positive_number(value: Option<&Value>) -> Option<f64> {
    let number = value?.as_f64()?;
    (number.is_finite() && number > 0.0).then_some(number)
}

#[derive(Clone, Copy)]
enum Provider {
    CoinGecko,
    Kaspa,
}

impl Provider {
    fn source(self) -> &'static str {
        match self {
            Self::CoinGecko => "CoinGecko simple price",
            Self::Kaspa => "Kaspa API price (observation time; quote timestamp unavailable)",
        }
    }

    fn parse(
        self,
        json: &Value,
        observed_at_ms: i128,
        http_age_ms: i128,
    ) -> Result<KaspaPriceSnapshot, String> {
        let mut prices = BTreeMap::new();
        let epoch = match self {
            Self::CoinGecko => {
                let coin = json.get("kaspa").ok_or("missing kaspa object")?;
                for &currency in DISPLAY_CURRENCIES {
                    if let Some(value) = positive_number(coin.get(currency)) {
                        prices.insert(currency.to_owned(), value);
                    }
                }
                i128::from(
                    coin.get("last_updated_at")
                        .and_then(Value::as_u64)
                        .ok_or("missing or invalid provider quote timestamp")?,
                ) * 1000
            }
            Self::Kaspa => {
                let usd = positive_number(json.get("price"))
                    .ok_or("missing or invalid explicit USD price")?;
                prices.insert("usd".to_owned(), usd);
                observed_at_ms
                    .checked_sub(http_age_ms)
                    .ok_or("invalid HTTP response age")?
            }
        };
        if !prices.contains_key("usd") {
            return Err("missing or invalid positive USD price".to_owned());
        }
        if http_age_ms < 0 || http_age_ms > MAX_QUOTE_AGE_MS || !valid_epoch(epoch, observed_at_ms)
        {
            return Err("expired, invalid or future price evidence".to_owned());
        }
        Ok(KaspaPriceSnapshot {
            prices,
            source: self.source().to_owned(),
            fetched_at_ms: epoch,
        })
    }
}

async fn fetch_json(client: &reqwest::Client, url: &str) -> Result<(Value, i128, i128), String> {
    let start = Instant::now();
    let response = client
        .get(url)
        .header("accept", "application/json")
        .send()
        .await
        .map_err(|error| format!("{url}: request failed: {error}"))?;
    let status = response.status();
    let age_ms = match response.headers().get(reqwest::header::AGE) {
        Some(age) => {
            let seconds = age
                .to_str()
                .ok()
                .and_then(|s| s.parse::<u64>().ok())
                .ok_or_else(|| format!("{url}: invalid HTTP Age"))?;
            i128::from(seconds) * 1000
        }
        None => 0,
    };
    let text = response
        .text()
        .await
        .map_err(|error| format!("{url}: failed reading response body: {error}"))?;
    if !status.is_success() {
        return Err(format!("{url}: HTTP {status}"));
    }
    let json = serde_json::from_str::<Value>(&text)
        .map_err(|error| format!("{url}: invalid JSON: {error}"))?;
    Ok((json, now_ms(), age_ms + start.elapsed().as_millis() as i128))
}

async fn fetch_kaspa_prices_uncached() -> Result<KaspaPriceSnapshot, String> {
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(4))
        .timeout(Duration::from_secs(12))
        .user_agent("KaspaGateway/0.1.0 price-service")
        .build()
        .map_err(|error| format!("failed to build price HTTP client: {error}"))?;
    let sources = [
        (
            Provider::CoinGecko,
            "https://api.coingecko.com/api/v3/simple/price?ids=kaspa&vs_currencies=usd,sar,eur,gbp,chf,aud,cad,jpy,krw,rub,cny,try,inr,idr,hkd,sgd,brl&include_last_updated_at=true",
        ),
        (Provider::Kaspa, "https://api.kaspa.org/info/price"),
    ];
    let mut errors = Vec::new();
    for (provider, url) in sources {
        let result = match fetch_json(&client, url).await {
            Ok((json, observed_at, age)) => provider.parse(&json, observed_at, age),
            Err(error) => Err(error),
        };
        match result {
            Ok(snapshot) => {
                app_logger::log_info(
                    "price",
                    &format!(
                        "kaspa price fetched source={} quote_epoch_ms={} currencies={}",
                        snapshot.source,
                        snapshot.fetched_at_ms,
                        snapshot.prices.len()
                    ),
                );
                return Ok(snapshot);
            }
            Err(error) => errors.push(format!("{}: {error}", provider.source())),
        }
    }
    Err(errors.join(" | "))
}

pub async fn get_kaspa_prices() -> Result<KaspaPriceSnapshot, String> {
    get_cached_with(cache(), fetch_kaspa_prices_uncached).await
}

async fn get_cached_with<F, Fut>(
    state: &Mutex<PriceState>,
    fetch: F,
) -> Result<KaspaPriceSnapshot, String>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<KaspaPriceSnapshot, String>>,
{
    // One fetch at a time; all concurrent callers observe the same validated
    // snapshot or bounded failure backoff, not independent provider requests.
    let mut guard = state.lock().await;
    if let Some(cached) = guard.cached.as_ref()
        && cached.inserted_at.elapsed() < CACHE_TTL
        && valid_epoch(cached.snapshot.fetched_at_ms, now_ms())
    {
        return Ok(cached.snapshot.clone());
    }
    if let Some((at, error)) = guard.last_failure.as_ref()
        && at.elapsed() < RETRY_BACKOFF
    {
        return Err(error.clone());
    }
    match fetch().await {
        Ok(snapshot) => {
            if let Some(old) = guard.cached.as_ref()
                && old.snapshot.source == snapshot.source
                && old.snapshot.fetched_at_ms > snapshot.fetched_at_ms
                && valid_epoch(old.snapshot.fetched_at_ms, now_ms())
            {
                let error = "provider returned an older quote".to_owned();
                guard.last_failure = Some((Instant::now(), error.clone()));
                return Err(error);
            }
            guard.cached = Some(CachedPrice {
                snapshot: snapshot.clone(),
                inserted_at: Instant::now(),
            });
            guard.last_failure = None;
            Ok(snapshot)
        }
        Err(error) => {
            guard.last_failure = Some((Instant::now(), error.clone()));
            Err(error)
        }
    }
}

#[tauri::command]
pub async fn kgw_get_kaspa_prices() -> Result<KaspaPriceSnapshot, String> {
    get_kaspa_prices().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    const NOW: i128 = 1_800_000_000_000;

    fn sample_now() -> KaspaPriceSnapshot {
        KaspaPriceSnapshot {
            prices: BTreeMap::from([("usd".to_owned(), 0.02)]),
            source: Provider::CoinGecko.source().to_owned(),
            fetched_at_ms: now_ms(),
        }
    }

    #[test]
    fn concurrent_callers_share_single_fetch() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        rt.block_on(async {
            let state = Mutex::new(PriceState::default());
            let count = std::cell::Cell::new(0);
            let fetch = || async {
                count.set(count.get() + 1);
                tokio::task::yield_now().await;
                Ok(sample_now())
            };
            let (a, b) = tokio::join!(
                get_cached_with(&state, fetch),
                get_cached_with(&state, fetch)
            );
            assert_eq!(a.unwrap().fetched_at_ms, b.unwrap().fetched_at_ms);
            assert_eq!(count.get(), 1);
        });
    }

    #[test]
    fn failed_fetch_has_bounded_retry_backoff() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        rt.block_on(async {
            let state = Mutex::new(PriceState::default());
            let count = std::cell::Cell::new(0);
            let fetch = || async {
                count.set(count.get() + 1);
                Err("test provider unavailable".to_owned())
            };
            assert!(get_cached_with(&state, fetch).await.is_err());
            assert!(get_cached_with(&state, fetch).await.is_err());
            assert_eq!(count.get(), 1);
            state.lock().await.last_failure =
                Some((Instant::now() - RETRY_BACKOFF, "previous error".to_owned()));
            assert!(get_cached_with(&state, fetch).await.is_err());
            assert_eq!(count.get(), 2);
        });
    }

    #[test]
    fn older_provider_quote_does_not_replace_newer_evidence() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        rt.block_on(async {
            let original = sample_now();
            let mut older = original.clone();
            older.fetched_at_ms -= 1000;
            let state = Mutex::new(PriceState {
                cached: Some(CachedPrice {
                    snapshot: original.clone(),
                    inserted_at: Instant::now() - CACHE_TTL,
                }),
                last_failure: None,
            });
            assert!(
                get_cached_with(&state, || async { Ok(older) })
                    .await
                    .is_err()
            );
            assert_eq!(
                state
                    .lock()
                    .await
                    .cached
                    .as_ref()
                    .unwrap()
                    .snapshot
                    .fetched_at_ms,
                original.fetched_at_ms
            );
        });
    }

    #[test]
    fn coingecko_preserves_provider_epoch_and_currency_identity() {
        let snapshot = Provider::CoinGecko.parse(&json!({"kaspa":{"usd":0.023,"sar":0.086,"eur":0.021,"last_updated_at":1799999950}}), NOW, 0).unwrap();
        assert_eq!(snapshot.fetched_at_ms, NOW - 50_000);
        assert_eq!(snapshot.prices.get("sar"), Some(&0.086));
        assert!(!snapshot.prices.contains_key("gbp"));
    }

    #[test]
    fn coingecko_rejects_missing_future_old_and_malformed_timestamps() {
        for stamp in [
            json!(null),
            json!(1800000001),
            json!(1799999399),
            json!("1800000000"),
            json!(-1),
        ] {
            assert!(
                Provider::CoinGecko
                    .parse(
                        &json!({"kaspa":{"usd":0.02,"last_updated_at":stamp}}),
                        NOW,
                        0
                    )
                    .is_err()
            );
        }
    }

    #[test]
    fn coingecko_requires_positive_usd() {
        for usd in [json!(null), json!(0), json!(-1), json!("0.02"), json!(true)] {
            assert!(
                Provider::CoinGecko
                    .parse(
                        &json!({"kaspa":{"usd":usd,"sar":0.08,"last_updated_at":1800000000}}),
                        NOW,
                        0
                    )
                    .is_err()
            );
        }
    }

    #[test]
    fn fallback_requires_exact_price_field() {
        for payload in [
            json!({"market_cap":12345}),
            json!({"timestamp":1800000000}),
            json!({"nested":{"price":0.02}}),
            json!([0.02]),
            json!({"price":0}),
        ] {
            assert!(Provider::Kaspa.parse(&payload, NOW, 0).is_err());
        }
        let sample = Provider::Kaspa
            .parse(&json!({"price":0.02,"market_cap":12345}), NOW, 2500)
            .unwrap();
        assert_eq!(sample.prices.get("usd"), Some(&0.02));
        assert_eq!(sample.prices.len(), 1);
        assert_eq!(sample.fetched_at_ms, NOW - 2500);
        assert!(sample.source.contains("quote timestamp unavailable"));
    }

    #[test]
    fn freshness_bounds_include_http_age_and_reject_future_values() {
        assert!(valid_epoch(NOW - MAX_QUOTE_AGE_MS, NOW));
        assert!(!valid_epoch(NOW - MAX_QUOTE_AGE_MS - 1, NOW));
        assert!(!valid_epoch(NOW + 1, NOW));
        assert!(!valid_epoch(0, NOW));
        for age in [-1, MAX_QUOTE_AGE_MS + 1] {
            assert!(
                Provider::Kaspa
                    .parse(&json!({"price":0.02}), NOW, age)
                    .is_err()
            );
        }
    }
}
