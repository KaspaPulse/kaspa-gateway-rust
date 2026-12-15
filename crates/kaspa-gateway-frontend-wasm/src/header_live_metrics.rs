use js_sys::{Array, Date, Function, Intl::NumberFormat, Object, Promise, Reflect};
use std::cell::RefCell;
use wasm_bindgen::{JsCast, closure::Closure, prelude::*};
use wasm_bindgen_futures::{JsFuture, spawn_local};

const LIVE_METRICS_REFRESH_MS: f64 = 15_000.0;
const HEADER_CLOCK_TICK_MS: f64 = 1_000.0;
const R81C_OWNER: &str = "KGW_HEADER_PRICE_SELECTED_CURRENCY_OWNER_R81C";
const R85B_OWNER: &str = "KGW_HEADER_SELECTED_CURRENCY_CANONICAL_WRITER_R85B";
const RESOLVE_INVOKE: &str = "__kgwHeaderRustResolveInvoke";

struct UiInterval {
    handle: JsValue,
    // Own the closure for exactly as long as the browser owns the interval.
    _callback: Closure<dyn FnMut()>,
}

thread_local! {
    static LIVE_STARTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static BOOT_PENDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static CLOCK_TIMER: RefCell<Option<UiInterval>> = const { RefCell::new(None) };
    static METRICS_TIMER: RefCell<Option<UiInterval>> = const { RefCell::new(None) };
}

const MAX_METRIC_AGE_MS: f64 = 600_000.0;
const FX_FRESH_AGE_MS: f64 = 60_000.0;

#[derive(Clone)]
struct MetricSample {
    value: String,
    source: String,
    epoch_ms: f64,
}

#[derive(Clone)]
struct FxSample {
    prices: JsValue,
    source: String,
    epoch_ms: f64,
}

thread_local! {
    static LAST_GOOD: RefCell<std::collections::BTreeMap<String, MetricSample>> =
        RefCell::new(std::collections::BTreeMap::new());
    static FX_SAMPLE: RefCell<Option<FxSample>> = const { RefCell::new(None) };
    static METRIC_IN_FLIGHT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FX_IN_FLIGHT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static PUBLISHED_USD: std::cell::Cell<Option<f64>> = const { std::cell::Cell::new(None) };
}

struct FlightGuard(&'static std::thread::LocalKey<std::cell::Cell<bool>>);

impl FlightGuard {
    fn acquire(key: &'static std::thread::LocalKey<std::cell::Cell<bool>>) -> Option<Self> {
        if key.with(|flag| flag.replace(true)) {
            None
        } else {
            Some(Self(key))
        }
    }
}

impl Drop for FlightGuard {
    fn drop(&mut self) {
        self.0.with(|flag| flag.set(false));
    }
}

fn recent_epoch(epoch: f64, now: f64, max_age: f64) -> bool {
    epoch.is_finite() && now.is_finite() && epoch > 0.0 && epoch <= now && now - epoch <= max_age
}

fn usable_metric(value: &str) -> bool {
    let value = value.trim();
    !value.is_empty()
        && !matches!(
            value.to_ascii_lowercase().as_str(),
            "error" | "loading" | "n/a" | "-" | "unknown"
        )
}

fn current_fx() -> Option<FxSample> {
    FX_SAMPLE.with(|slot| {
        slot.borrow()
            .as_ref()
            .filter(|sample| recent_epoch(sample.epoch_ms, Date::now(), MAX_METRIC_AGE_MS))
            .cloned()
    })
}

fn strict_usd_price(text: &str) -> Option<f64> {
    let value = text
        .trim()
        .strip_suffix(" USD")?
        .trim()
        .parse::<f64>()
        .ok()?;
    (value.is_finite() && value > 0.0).then_some(value)
}

fn choose_usd_at(now: f64, native: Option<(f64, f64)>, fx: Option<(f64, f64)>) -> Option<f64> {
    let valid = |(value, epoch): &(f64, f64)| {
        value.is_finite() && *value > 0.0 && recent_epoch(*epoch, now, MAX_METRIC_AGE_MS)
    };
    // The typed FX result wins ties; the native metric is a formatted string.
    match (native.filter(valid), fx.filter(valid)) {
        (Some(n), Some(f)) => Some(if n.1 > f.1 { n.0 } else { f.0 }),
        (Some(n), None) => Some(n.0),
        (None, Some(f)) => Some(f.0),
        (None, None) => None,
    }
}

pub(crate) fn current_usd_price() -> Option<f64> {
    let native = LAST_GOOD.with(|cache| {
        let cache = cache.borrow();
        let sample = cache.get("price")?;
        Some((strict_usd_price(&sample.value)?, sample.epoch_ms))
    });
    let fx = current_fx()
        .and_then(|sample| Some((numeric_price(&sample.prices, "USD")?, sample.epoch_ms)));
    choose_usd_at(Date::now(), native, fx)
}

fn metric_epoch(metric: &JsValue, field: &str) -> f64 {
    property(metric, field).as_f64().unwrap_or(0.0)
}

fn js_error(message: impl Into<String>) -> JsValue {
    JsValue::from_str(&message.into())
}
fn global() -> JsValue {
    js_sys::global().into()
}
fn window() -> JsValue {
    property(&global(), "window")
}
fn document() -> JsValue {
    property(&global(), "document")
}
fn property(target: &JsValue, name: &str) -> JsValue {
    if target.is_null() || target.is_undefined() {
        return JsValue::UNDEFINED;
    }
    Reflect::get(target, &JsValue::from_str(name)).unwrap_or(JsValue::UNDEFINED)
}
fn set_property(target: &JsValue, name: &str, value: &JsValue) -> Result<(), JsValue> {
    Reflect::set(target, &JsValue::from_str(name), value).map(|_| ())
}
fn function(target: &JsValue, name: &str) -> Result<Function, JsValue> {
    property(target, name)
        .dyn_into::<Function>()
        .map_err(|_| js_error(format!("missing JS method {name}")))
}
fn call1(target: &JsValue, name: &str, arg: &JsValue) -> Result<JsValue, JsValue> {
    function(target, name)?.call1(target, arg)
}
fn call2(target: &JsValue, name: &str, a: &JsValue, b: &JsValue) -> Result<JsValue, JsValue> {
    function(target, name)?.call2(target, a, b)
}
fn call3(
    target: &JsValue,
    name: &str,
    a: &JsValue,
    b: &JsValue,
    c: &JsValue,
) -> Result<JsValue, JsValue> {
    function(target, name)?.call3(target, a, b, c)
}
fn is_present(value: &JsValue) -> bool {
    !value.is_null() && !value.is_undefined()
}
fn truthy(value: &JsValue) -> bool {
    value
        .as_bool()
        .unwrap_or_else(|| is_present(value) && crate::js_boolean(value))
}
fn raw_string(value: &JsValue) -> String {
    if is_present(value) {
        crate::js_string_owned(value)
    } else {
        String::new()
    }
}
fn truthy_text(value: &JsValue) -> String {
    if truthy(value) {
        raw_string(value)
    } else {
        String::new()
    }
}
fn dataset(target: &JsValue) -> JsValue {
    property(target, "dataset")
}
fn set_dataset(target: &JsValue, name: &str, value: &str) -> Result<(), JsValue> {
    set_property(&dataset(target), name, &JsValue::from_str(value))
}
fn set_attr(target: &JsValue, name: &str, value: &str) -> Result<(), JsValue> {
    call2(
        target,
        "setAttribute",
        &JsValue::from_str(name),
        &JsValue::from_str(value),
    )
    .map(|_| ())
}
fn remove_attr(target: &JsValue, name: &str) {
    let _ = call1(target, "removeAttribute", &JsValue::from_str(name));
}
fn query(target: &JsValue, selector: &str) -> JsValue {
    call1(target, "querySelector", &JsValue::from_str(selector)).unwrap_or(JsValue::UNDEFINED)
}
fn get_by_id(id: &str) -> JsValue {
    call1(&document(), "getElementById", &JsValue::from_str(id)).unwrap_or(JsValue::UNDEFINED)
}
fn set_text(target: &JsValue, value: &str) -> Result<(), JsValue> {
    set_property(target, "textContent", &JsValue::from_str(value))
}
fn console_log(message: &str) {
    let console = property(&global(), "console");
    if let Ok(log) = property(&console, "log").dyn_into::<Function>() {
        let _ = log.call1(&console, &JsValue::from_str(message));
    }
}
fn trace(owner: &str, phase: &str, details: &[(&str, JsValue)]) {
    let payload = Object::new();
    let _ = set_property(payload.as_ref(), "scope", &JsValue::from_str("header"));
    let _ = set_property(payload.as_ref(), "owner", &JsValue::from_str(owner));
    let _ = set_property(payload.as_ref(), "phase", &JsValue::from_str(phase));
    for (key, value) in details {
        let _ = set_property(payload.as_ref(), key, value);
    }
    let callback = property(&global(), "kgwUiTrace");
    if let Ok(callback) = callback.dyn_into::<Function>() {
        let _ = callback.call1(&global(), payload.as_ref());
    }
}
fn log_message(message: &str) {
    let callback = property(&window(), "kgwLog");
    if let Ok(callback) = callback.dyn_into::<Function>() {
        let _ = callback.call2(
            &window(),
            &JsValue::from_str("frontend:shell"),
            &JsValue::from_str(message),
        );
    } else {
        console_log(&format!("[KGW][header-live-metrics] {message}"));
    }
}

fn pad2(value: u32) -> String {
    format!("{value:02}")
}
fn date_parts(date: &Date) -> (String, String, String) {
    let year = date.get_full_year();
    let month = pad2(date.get_month() + 1);
    let day = pad2(date.get_date());
    let hours = pad2(date.get_hours());
    let minutes = pad2(date.get_minutes());
    let seconds = pad2(date.get_seconds());
    (
        format!("{hours}:{minutes}:{seconds}"),
        format!("{year}-{month}-{day}"),
        format!("{year}-{month}-{day} {hours}:{minutes}:{seconds}"),
    )
}
fn format_local_datetime(epoch_ms: f64) -> String {
    if epoch_ms == 0.0 || !epoch_ms.is_finite() {
        return "غير معروف".to_owned();
    }
    let date = Date::new(&JsValue::from_f64(epoch_ms));
    if !date.get_time().is_finite() {
        return "غير معروف".to_owned();
    }
    date_parts(&date).2
}
fn now_parts() -> (String, String, String) {
    date_parts(&Date::new_0())
}
fn first_positive_decimal(text: &str) -> f64 {
    let normalized = text.replace(',', "");
    let bytes = normalized.as_bytes();
    for start in 0..bytes.len() {
        if !bytes[start].is_ascii_digit() {
            continue;
        }
        let mut end = start + 1;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
        }
        if end + 1 < bytes.len() && bytes[end] == b'.' && bytes[end + 1].is_ascii_digit() {
            end += 2;
            while end < bytes.len() && bytes[end].is_ascii_digit() {
                end += 1;
            }
        }
        let value = normalized[start..end].parse::<f64>().unwrap_or(0.0);
        return if value.is_finite() && value > 0.0 {
            value
        } else {
            0.0
        };
    }
    0.0
}
fn metric_ids(kind: &str) -> (String, String) {
    let mut chars = kind.chars();
    let cap = match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => String::new(),
    };
    (format!("kgwHeader{cap}"), format!("kgwHeader{cap}Box"))
}
fn format_currency(currency: &str, value: f64) -> String {
    let locales = Array::new();
    locales.push(&JsValue::from_str("en-US"));
    let options = Object::new();
    let _ = set_property(options.as_ref(), "style", &JsValue::from_str("currency"));
    let _ = set_property(options.as_ref(), "currency", &JsValue::from_str(currency));
    let _ = set_property(
        options.as_ref(),
        "maximumFractionDigits",
        &JsValue::from_f64(if value >= 1.0 { 4.0 } else { 8.0 }),
    );
    let formatter = NumberFormat::new(&locales, &options);
    formatter
        .format()
        .call1(&JsValue::UNDEFINED, &JsValue::from_f64(value))
        .map(|value| raw_string(&value))
        .unwrap_or_else(|_| format!("{currency} {value}"))
}
fn build_english_tooltip(label: &str, value: &str, updated_at: &str, source: &str) -> String {
    format!("{label}\nValue: {value}\nLast update: {updated_at}\nSource: {source}")
}

fn selected_currency() -> String {
    let select = query(&document(), "#shellCurrencySelect");
    let raw = if is_present(&select) {
        truthy_text(&property(&select, "value"))
    } else {
        String::new()
    };
    let normalized = if raw.is_empty() {
        "USD".to_owned()
    } else {
        raw
    };
    let normalized = normalized.trim().to_uppercase();
    if normalized.is_empty() {
        "USD".to_owned()
    } else {
        normalized
    }
}
fn numeric_price(prices: &JsValue, currency: &str) -> Option<f64> {
    let lower = currency.to_lowercase();
    let upper = lower.to_uppercase();
    let mut raw = property(prices, &lower);
    if !is_present(&raw) {
        raw = property(prices, &upper);
    }
    let value = raw.as_f64()?;
    (value.is_finite() && value > 0.0).then_some(value)
}
fn price_snapshot() -> JsValue {
    current_fx()
        .map(|sample| sample.prices)
        .unwrap_or_else(|| Object::new().into())
}
fn find_price_element() -> JsValue {
    for selector in [
        "#kgwHeaderPrice",
        "[data-kgw-metric='price']",
        "[data-metric='price']",
        "[data-header-metric='price']",
    ] {
        let element = query(&document(), selector);
        if is_present(&element) {
            return element;
        }
    }
    JsValue::UNDEFINED
}
fn render_selected_currency_price(reason: &str, failed: bool) -> bool {
    let currency = selected_currency();
    let sample = current_fx();
    trace(
        R81C_OWNER,
        "r81c-price-selected-currency",
        &[
            ("currency", JsValue::from_str(&currency)),
            (
                "hasValue",
                JsValue::from_bool(
                    sample
                        .as_ref()
                        .is_some_and(|s| numeric_price(&s.prices, &currency).is_some()),
                ),
            ),
            ("reason", JsValue::from_str(reason)),
        ],
    );
    let usd_prior = if currency == "USD" {
        LAST_GOOD.with(|cache| {
            cache
                .borrow()
                .get("price")
                .filter(|s| recent_epoch(s.epoch_ms, Date::now(), MAX_METRIC_AGE_MS))
                .cloned()
        })
    } else {
        None
    };
    if let Some(prior) = usd_prior.filter(|prior| {
        sample
            .as_ref()
            .is_none_or(|fx| prior.epoch_ms > fx.epoch_ms)
    }) {
        let formatted = format_currency("USD", strict_usd_price(&prior.value).unwrap_or(0.0));
        write_metric(
            "price",
            &formatted,
            "stale",
            &prior.source,
            prior.epoch_ms,
            "Last confirmed USD sample",
        );
        return true;
    }
    let Some(sample) = sample else {
        write_metric(
            "price",
            "-",
            "error",
            "Unknown",
            0.0,
            "No verified selected-currency quote",
        );
        return false;
    };
    let Some(value) = numeric_price(&sample.prices, &currency) else {
        write_metric(
            "price",
            "-",
            "error",
            &sample.source,
            0.0,
            "Selected-currency quote unavailable",
        );
        return false;
    };
    let formatted = format_currency(&currency, value);
    let status = if failed || !recent_epoch(sample.epoch_ms, Date::now(), FX_FRESH_AGE_MS) {
        "stale"
    } else {
        "ok"
    };
    write_metric(
        "price",
        &formatted,
        status,
        &sample.source,
        sample.epoch_ms,
        if failed { "Price refresh failed" } else { "" },
    );
    true
}

fn selected_currency_metric_value(metric_value: &str, _current_text: &str) -> String {
    let currency = selected_currency();
    let selected = if currency == "USD" {
        strict_usd_price(metric_value)
    } else {
        numeric_price(&price_snapshot(), &currency)
    };
    selected
        .map(|value| format_currency(&currency, value))
        .unwrap_or_else(|| "-".to_owned())
}

fn own_metric_value_element(kind: &str, element: &JsValue) {
    if !is_present(element) {
        return;
    }
    remove_attr(element, "data-i18n");
    let _ = set_attr(element, "data-kgw-no-i18n", "true");
    let _ = set_dataset(element, "kgwLiveMetricValue", kind);
}
fn publish_current_usd_price() {
    let price = current_usd_price();
    if PUBLISHED_USD.with(|last| last.replace(price)) == price {
        return;
    }
    let win = window();
    let detail = Object::new();
    let _ = set_property(
        detail.as_ref(),
        "priceUsd",
        &JsValue::from_f64(price.unwrap_or(0.0)),
    );
    let _ = set_property(
        detail.as_ref(),
        "available",
        &JsValue::from_bool(price.is_some()),
    );
    let options = Object::new();
    let _ = set_property(options.as_ref(), "detail", detail.as_ref());
    if let Ok(constructor) = property(&global(), "CustomEvent").dyn_into::<Function>() {
        let args = Array::new();
        args.push(&JsValue::from_str("kgw:kaspa-price-updated"));
        args.push(options.as_ref());
        if let Ok(event) = Reflect::construct(&constructor, &args) {
            let _ = call1(&win, "dispatchEvent", event.as_ref());
        }
    }
}
fn write_metric(kind: &str, value: &str, status: &str, source: &str, epoch_ms: f64, error: &str) {
    let (value_id, box_id) = metric_ids(kind);
    let value_element = get_by_id(&value_id);
    if !is_present(&value_element) {
        return;
    }
    own_metric_value_element(kind, &value_element);
    let updated_at = if epoch_ms > 0.0 {
        format_local_datetime(epoch_ms)
    } else {
        "Unknown".to_owned()
    };
    let _ = set_text(&value_element, value);
    for key in ["kgwSource", "source"] {
        let _ = set_dataset(&value_element, key, source);
    }
    let _ = set_dataset(&value_element, "kgwUpdatedAt", &updated_at);
    let _ = set_dataset(&value_element, "kgwSampleEpochMs", &epoch_ms.to_string());
    let _ = set_dataset(&value_element, "liveStatus", status);
    if kind == "price" {
        let _ = set_dataset(&value_element, "kgwSelectedCurrency", &selected_currency());
        let _ = set_dataset(&value_element, "kgwPriceWriter", R85B_OWNER);
    }
    let title = format!(
        "Status: {}\nValue: {value}\nLast update: {updated_at}\nSource: {source}{}",
        status.to_ascii_uppercase(),
        if error.is_empty() {
            String::new()
        } else {
            format!("\nError: {error}")
        }
    );
    let _ = set_property(&value_element, "title", &JsValue::from_str(&title));
    let box_element = get_by_id(&box_id);
    if is_present(&box_element) {
        remove_attr(&box_element, "data-i18n-title");
        let _ = set_dataset(&box_element, "liveStatus", status);
        let _ = set_property(&box_element, "title", &JsValue::from_str(&title));
    }
}

fn set_metric(kind: &str, metric: &JsValue) {
    let status_raw = truthy_text(&property(metric, "status"));
    let raw = truthy_text(&property(metric, "value"));
    let source_raw = truthy_text(&property(metric, "source"));
    let source = if source_raw.is_empty() {
        "Rust backend".to_owned()
    } else {
        source_raw
    };
    let epoch = metric_epoch(metric, "updated_at_epoch_ms");
    let error = truthy_text(&property(metric, "error"));
    let now = Date::now();
    let valid_sample = matches!(status_raw.as_str(), "ok" | "stale")
        && recent_epoch(epoch, now, MAX_METRIC_AGE_MS)
        && usable_metric(&raw)
        && (kind != "price" || strict_usd_price(&raw).is_some());
    let (sample, status) = if valid_sample {
        let incoming = MetricSample {
            value: raw,
            source,
            epoch_ms: epoch,
        };
        let prior = LAST_GOOD.with(|cache| cache.borrow().get(kind).cloned());
        if let Some(previous) =
            prior.filter(|p| p.epoch_ms > epoch && recent_epoch(p.epoch_ms, now, MAX_METRIC_AGE_MS))
        {
            (Some(previous), "stale")
        } else {
            // Preserve the backend's observation timestamp, never the time of a DOM write.
            LAST_GOOD.with(|cache| {
                cache.borrow_mut().insert(kind.to_owned(), incoming.clone());
            });
            (
                Some(incoming),
                if status_raw == "ok" { "ok" } else { "stale" },
            )
        }
    } else if source == "Tauri invoke" {
        (
            LAST_GOOD.with(|cache| {
                cache
                    .borrow()
                    .get(kind)
                    .filter(|sample| recent_epoch(sample.epoch_ms, now, MAX_METRIC_AGE_MS))
                    .cloned()
            }),
            "stale",
        )
    } else {
        (None, "error")
    };
    let Some(sample) = sample else {
        write_metric(kind, "Error", "error", "Unknown", 0.0, &error);
        return;
    };
    if kind == "price" && selected_currency() != "USD" {
        // USD samples and selected-currency quotes have independent provenance.
        // Never relabel USD or the previously selected currency as another currency.
        let currency = selected_currency();
        let Some(fx) = current_fx() else {
            write_metric(
                kind,
                "-",
                "error",
                "Unknown",
                0.0,
                "Selected-currency quote unavailable",
            );
            return;
        };
        let Some(value) = numeric_price(&fx.prices, &currency) else {
            write_metric(
                kind,
                "-",
                "error",
                &fx.source,
                0.0,
                "Selected-currency quote unavailable",
            );
            return;
        };
        let fx_status = if status == "stale" || !recent_epoch(fx.epoch_ms, now, FX_FRESH_AGE_MS) {
            "stale"
        } else {
            "ok"
        };
        write_metric(
            kind,
            &format_currency(&currency, value),
            fx_status,
            &fx.source,
            fx.epoch_ms,
            &error,
        );
    } else {
        let value = if kind == "price" {
            selected_currency_metric_value(&sample.value, "")
        } else {
            sample.value.clone()
        };
        write_metric(
            kind,
            &value,
            status,
            &sample.source,
            sample.epoch_ms,
            &error,
        );
    }
}
fn set_invoke_error(message: &str) {
    for kind in ["price", "hashrate", "difficulty"] {
        let metric = Object::new();
        let _ = set_property(metric.as_ref(), "value", &JsValue::from_str("Error"));
        let _ = set_property(metric.as_ref(), "status", &JsValue::from_str("error"));
        let _ = set_property(
            metric.as_ref(),
            "source",
            &JsValue::from_str("Tauri invoke"),
        );
        let _ = set_property(
            metric.as_ref(),
            "updated_at_epoch_ms",
            &JsValue::from_f64(Date::now()),
        );
        let _ = set_property(metric.as_ref(), "error", &JsValue::from_str(message));
        set_metric(kind, metric.as_ref());
    }
}
#[wasm_bindgen(js_name = headerLiveMetricsApplySnapshot)]
pub fn apply_snapshot(snapshot: &JsValue) {
    set_metric("price", &property(snapshot, "price"));
    set_metric("hashrate", &property(snapshot, "hashrate"));
    set_metric("difficulty", &property(snapshot, "difficulty"));
    publish_current_usd_price();
}

async fn resolve_invoke() -> Result<Function, JsValue> {
    let resolver = property(&global(), RESOLVE_INVOKE)
        .dyn_into::<Function>()
        .map_err(|_| js_error("Tauri invoke resolver is not available"))?;
    let result = resolver.call0(&global())?;
    let resolved = JsFuture::from(Promise::resolve(&result)).await?;
    resolved
        .dyn_into::<Function>()
        .map_err(|_| js_error("Tauri invoke API is not available"))
}
async fn invoke(command: &str) -> Result<JsValue, JsValue> {
    let callback = resolve_invoke().await?;
    let result = callback.call1(&JsValue::UNDEFINED, &JsValue::from_str(command))?;
    JsFuture::from(Promise::resolve(&result)).await
}
async fn refresh_header_metrics(force: bool) {
    let Some(_flight) = FlightGuard::acquire(&METRIC_IN_FLIGHT) else {
        return;
    };
    let command = if force {
        "kgw_live_metrics_refresh_now"
    } else {
        "kgw_live_metrics_snapshot"
    };
    match invoke(command).await {
        Ok(snapshot) => apply_snapshot(&snapshot),
        Err(error) => {
            let message = raw_string(&property(&error, "message"));
            let message = if message.is_empty() {
                raw_string(&error)
            } else {
                message
            };
            set_invoke_error(&message);
            log_message(&format!("live metrics invoke failed :: {message}"));
        }
    }
    // Keep selected-currency evidence refreshed independently of the USD metric.
    // A cached response is never allowed to extend its original sample time.
    if !document_hidden()
        && selected_currency() != "USD"
        && current_fx()
            .is_none_or(|sample| !recent_epoch(sample.epoch_ms, Date::now(), FX_FRESH_AGE_MS))
    {
        spawn_local(async {
            refresh_selected_currency_price(JsValue::from_str("periodic-fx")).await;
        });
    }
}

fn document_hidden() -> bool {
    property(&document(), "hidden").as_bool().unwrap_or(false)
}

fn start_interval(
    slot: &'static std::thread::LocalKey<RefCell<Option<UiInterval>>>,
    millis: f64,
    callback: impl FnMut() + 'static,
) {
    if slot.with(|timer| timer.borrow().is_some()) {
        return;
    }
    let callback = Closure::<dyn FnMut()>::new(callback);
    let handle = call2(
        &window(),
        "setInterval",
        callback.as_ref(),
        &JsValue::from_f64(millis),
    );
    if let Ok(handle) = handle
        && is_present(&handle)
    {
        slot.with(|timer| {
            *timer.borrow_mut() = Some(UiInterval {
                handle,
                _callback: callback,
            });
        });
    } else {
        log_message("unable to install header UI interval");
    }
}

fn stop_interval(slot: &'static std::thread::LocalKey<RefCell<Option<UiInterval>>>) {
    if let Some(timer) = slot.with(|timer| timer.borrow_mut().take()) {
        let _ = call1(&window(), "clearInterval", &timer.handle);
        // Drop the callback only after clearing its interval.
    }
}

fn synchronize_currency() {
    let current = find_price_element();
    if raw_string(&property(&dataset(&current), "kgwSelectedCurrency")) != selected_currency() {
        render_selected_currency_price("currency-sync", false);
    }
}

fn metrics_tick(force: bool) {
    if document_hidden() {
        return;
    }
    expire_samples();
    synchronize_currency();
    spawn_local(async move {
        refresh_header_metrics(force).await;
    });
}

fn reconcile_visibility(force: bool) {
    if document_hidden() {
        stop_interval(&CLOCK_TIMER);
        stop_interval(&METRICS_TIMER);
        return;
    }
    let starting = CLOCK_TIMER.with(|timer| timer.borrow().is_none())
        || METRICS_TIMER.with(|timer| timer.borrow().is_none());
    if !starting {
        return;
    }
    render_header_clock();
    start_interval(&CLOCK_TIMER, HEADER_CLOCK_TICK_MS, || {
        if !document_hidden() {
            render_header_clock();
        }
    });
    start_interval(&METRICS_TIMER, LIVE_METRICS_REFRESH_MS, || {
        metrics_tick(false)
    });
    metrics_tick(force);
}

fn ensure_header_clock_dom() -> Option<(JsValue, JsValue, JsValue)> {
    let root = get_by_id("kgwHeaderClock");
    if !is_present(&root) {
        return None;
    }
    let mut time_element = get_by_id("kgwHeaderClockTime");
    let mut date_element = get_by_id("kgwHeaderClockDate");
    if !is_present(&time_element) || !is_present(&date_element) {
        let _ = set_property(
            &root,
            "innerHTML",
            &JsValue::from_str(
                "<div id=\"kgwHeaderClockTime\"></div><div id=\"kgwHeaderClockDate\"></div>",
            ),
        );
        time_element = get_by_id("kgwHeaderClockTime");
        date_element = get_by_id("kgwHeaderClockDate");
    }
    if property(&root, "hidden").as_bool() == Some(true) {
        let _ = set_property(&root, "hidden", &JsValue::FALSE);
    }
    let style = property(&root, "style");
    for (key, value) in [
        ("display", "flex"),
        ("visibility", "visible"),
        ("opacity", "1"),
    ] {
        if raw_string(&property(&style, key)) != value {
            let _ = set_property(&style, key, &JsValue::from_str(value));
        }
    }
    Some((root, time_element, date_element))
}
fn render_header_clock() {
    let Some((root, time_element, date_element)) = ensure_header_clock_dom() else {
        return;
    };
    let (time, date, stamp) = now_parts();
    for (element, value) in [(&time_element, &time), (&date_element, &date)] {
        if raw_string(&property(element, "textContent")) != *value {
            let _ = set_text(element, value);
        }
    }
    let title = format!("Local time: {stamp}");
    if raw_string(&property(&root, "title")) != title {
        let _ = set_property(&root, "title", &JsValue::from_str(&title));
    }
}
#[wasm_bindgen(js_name = headerLiveMetricsExpireSamples)]
pub fn expire_samples() {
    let now = Date::now();
    for kind in ["price", "hashrate", "difficulty"] {
        let (id, _) = metric_ids(kind);
        let element = get_by_id(&id);
        let data = dataset(&element);
        let status = raw_string(&property(&data, "liveStatus"));
        let epoch = raw_string(&property(&data, "kgwSampleEpochMs"))
            .parse::<f64>()
            .unwrap_or(0.0);
        if matches!(status.as_str(), "ok" | "stale") && !recent_epoch(epoch, now, MAX_METRIC_AGE_MS)
        {
            write_metric(kind, "Error", "error", "Unknown", 0.0, "Sample expired");
        }
    }
    publish_current_usd_price();
}

fn normalize_prices(result: &JsValue) -> JsValue {
    if !result.is_object() {
        return Object::new().into();
    }
    let prices = property(result, "prices");
    if prices.is_object() {
        prices
    } else {
        result.clone()
    }
}
#[wasm_bindgen(js_name = headerLiveMetricsRefreshSelectedCurrencyPrice)]
pub async fn refresh_selected_currency_price(reason: JsValue) -> bool {
    let currency = selected_currency();
    let reason = {
        let value = truthy_text(&reason);
        if value.is_empty() {
            "manual".to_owned()
        } else {
            value
        }
    };
    trace(
        R81C_OWNER,
        "r81c-currency-price-refresh",
        &[
            ("currency", JsValue::from_str(&currency)),
            ("reason", JsValue::from_str(&reason)),
        ],
    );
    // Clear a previous currency immediately, not after a slow native response.
    let current = find_price_element();
    if raw_string(&property(&dataset(&current), "kgwSelectedCurrency")) != currency {
        render_selected_currency_price("currency-switch", false);
    }
    let Some(_flight) = FlightGuard::acquire(&FX_IN_FLIGHT) else {
        return false;
    };
    match invoke("kgw_get_kaspa_prices").await {
        Ok(result) => {
            let prices = normalize_prices(&result);
            let epoch_ms = metric_epoch(&result, "fetched_at_ms");
            let source = truthy_text(&property(&result, "source"));
            if !recent_epoch(epoch_ms, Date::now(), MAX_METRIC_AGE_MS)
                || source.is_empty()
                || numeric_price(&prices, "USD").is_none()
            {
                return render_selected_currency_price("invalid-price-evidence", true);
            }
            let accepted = FX_SAMPLE.with(|slot| {
                let mut slot = slot.borrow_mut();
                if slot.as_ref().is_some_and(|old| {
                    old.epoch_ms > epoch_ms
                        && recent_epoch(old.epoch_ms, Date::now(), MAX_METRIC_AGE_MS)
                }) {
                    return false;
                }
                *slot = Some(FxSample {
                    prices: prices.clone(),
                    source,
                    epoch_ms,
                });
                true
            });
            publish_current_usd_price();
            render_selected_currency_price(&reason, !accepted)
        }
        Err(error) => {
            log_message(&format!(
                "selected currency price refresh failed :: {}",
                raw_string(&error)
            ));
            render_selected_currency_price("price-refresh-failed", true)
        }
    }
}
fn install_document_handlers() {
    // Capture the one canonical control even if other shell handlers stop bubbling.
    // Delegation also survives a replacement of the select element.
    let change = Closure::<dyn FnMut(JsValue)>::new(|event| {
        let target = property(&event, "target");
        let select = query(&document(), "#shellCurrencySelect");
        if !is_present(&select) || !Object::is(&target, &select) || document_hidden() {
            return;
        }
        synchronize_currency();
        spawn_local(async {
            refresh_selected_currency_price(JsValue::from_str("shell-currency-change")).await;
        });
    });
    if call3(
        &document(),
        "addEventListener",
        &JsValue::from_str("change"),
        change.as_ref(),
        &JsValue::TRUE,
    )
    .is_ok()
    {
        change.forget();
    } else {
        log_message("unable to install header currency handler");
    }
    let visibility = Closure::<dyn FnMut(JsValue)>::new(|_| reconcile_visibility(false));
    if call2(
        &document(),
        "addEventListener",
        &JsValue::from_str("visibilitychange"),
        visibility.as_ref(),
    )
    .is_ok()
    {
        visibility.forget();
    } else {
        log_message("unable to install header visibility handler");
    }
}

fn start_header() {
    if LIVE_STARTED.with(|started| started.replace(true)) {
        return;
    }
    install_document_handlers();
    reconcile_visibility(true);
    log_message("header metrics installed: one clock and one visible-only metrics interval");
}

#[wasm_bindgen(js_name = headerLiveMetricsInit)]
pub fn init_header_live_metrics() {
    install_module();
}

#[wasm_bindgen(js_name = headerLiveMetricsInstallModule)]
pub fn install_module() {
    if LIVE_STARTED.with(|started| started.get()) {
        return;
    }
    if raw_string(&property(&document(), "readyState")) != "loading" {
        start_header();
        return;
    }
    if BOOT_PENDING.with(|pending| pending.replace(true)) {
        return;
    }
    let callback = Closure::<dyn FnMut(JsValue)>::new(|_| {
        BOOT_PENDING.with(|pending| pending.set(false));
        start_header();
    });
    let options = Object::new();
    let _ = set_property(options.as_ref(), "once", &JsValue::TRUE);
    if call3(
        &document(),
        "addEventListener",
        &JsValue::from_str("DOMContentLoaded"),
        callback.as_ref(),
        options.as_ref(),
    )
    .is_ok()
    {
        callback.forget();
    } else {
        BOOT_PENDING.with(|pending| pending.set(false));
        log_message("unable to defer header initialization");
    }
}

#[wasm_bindgen(js_name = headerLiveMetricsExtractUsdPrice)]
pub fn extract_usd_price(value: JsValue) -> f64 {
    first_positive_decimal(&raw_string(&value))
}
#[wasm_bindgen(js_name = headerLiveMetricsFormatLocalDateTime)]
pub fn exported_format_local_datetime(epoch_ms: f64) -> String {
    format_local_datetime(epoch_ms)
}
#[wasm_bindgen(js_name = headerLiveMetricsFormatEnglishTime)]
pub fn format_english_time(epoch_ms: f64) -> String {
    date_parts(&Date::new(&JsValue::from_f64(epoch_ms))).0
}
#[wasm_bindgen(js_name = headerLiveMetricsFormatEnglishDate)]
pub fn format_english_date(epoch_ms: f64) -> String {
    date_parts(&Date::new(&JsValue::from_f64(epoch_ms))).1
}
#[wasm_bindgen(js_name = headerLiveMetricsFormatEnglishStamp)]
pub fn format_english_stamp(epoch_ms: f64) -> String {
    date_parts(&Date::new(&JsValue::from_f64(epoch_ms))).2
}
#[wasm_bindgen(js_name = headerLiveMetricsMetricIds)]
pub fn exported_metric_ids(kind: String) -> JsValue {
    let (value_id, box_id) = metric_ids(&kind);
    let output = Object::new();
    let _ = set_property(output.as_ref(), "valueId", &JsValue::from_str(&value_id));
    let _ = set_property(output.as_ref(), "boxId", &JsValue::from_str(&box_id));
    output.into()
}
#[wasm_bindgen(js_name = headerLiveMetricsNumericPrice)]
pub fn exported_numeric_price(prices: JsValue, currency: String) -> JsValue {
    numeric_price(&prices, &currency)
        .map(JsValue::from_f64)
        .unwrap_or(JsValue::NULL)
}
#[wasm_bindgen(js_name = headerLiveMetricsFormatCurrency)]
pub fn exported_format_currency(currency: String, value: f64) -> String {
    format_currency(&currency, value)
}
#[wasm_bindgen(js_name = headerLiveMetricsSelectedCurrencyValue)]
pub fn exported_selected_currency_value(metric_value: String, current_text: String) -> String {
    selected_currency_metric_value(&metric_value, &current_text)
}
#[wasm_bindgen(js_name = headerLiveMetricsBuildEnglishTooltip)]
pub fn exported_build_english_tooltip(
    label: String,
    value: String,
    updated_at: String,
    source: String,
) -> String {
    build_english_tooltip(&label, &value, &updated_at, &source)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimal_price_parser_matches_legacy_shape() {
        assert_eq!(first_positive_decimal("$0.12345678 USD"), 0.12345678);
        assert_eq!(first_positive_decimal("KAS 1,234.50 USD"), 1234.5);
        assert_eq!(first_positive_decimal("N/A"), 0.0);
        assert_eq!(first_positive_decimal("0 USD"), 0.0);
        assert_eq!(first_positive_decimal("12. USD"), 12.0);
    }

    #[test]
    fn metric_ids_preserve_shell_contract() {
        assert_eq!(
            metric_ids("price"),
            ("kgwHeaderPrice".to_owned(), "kgwHeaderPriceBox".to_owned())
        );
        assert_eq!(
            metric_ids("hashrate"),
            (
                "kgwHeaderHashrate".to_owned(),
                "kgwHeaderHashrateBox".to_owned()
            )
        );
    }

    #[test]
    fn strict_usd_price_rejects_foreign_currency_and_malformed_values() {
        assert_eq!(strict_usd_price("0.023456789 USD"), Some(0.023456789));
        for value in [
            "0.02 SAR",
            "$0.02",
            "-1 USD",
            "NaN USD",
            "inf USD",
            "0 USD",
            "prefix 2 USD",
        ] {
            assert_eq!(strict_usd_price(value), None, "{value}");
        }
    }

    #[test]
    fn canonical_usd_prefers_latest_fresh_typed_evidence() {
        let now = 1_000_000.0;
        assert_eq!(
            choose_usd_at(now, Some((0.02, now - 1.0)), Some((0.03, now))),
            Some(0.03)
        );
        assert_eq!(
            choose_usd_at(now, Some((0.02, now)), Some((0.03, now))),
            Some(0.03)
        );
        assert_eq!(
            choose_usd_at(now, Some((0.02, now)), Some((0.03, now + 1.0))),
            Some(0.02)
        );
        assert_eq!(
            choose_usd_at(now, Some((0.02, now - MAX_METRIC_AGE_MS - 1.0)), None),
            None
        );
        assert_eq!(
            choose_usd_at(now, Some((-1.0, now)), Some((f64::NAN, now))),
            None
        );
    }

    #[test]
    fn sample_freshness_rejects_future_missing_and_expired_evidence() {
        assert!(recent_epoch(1.0, 600001.0, MAX_METRIC_AGE_MS));
        assert!(!recent_epoch(1.0, 600002.0, MAX_METRIC_AGE_MS));
        assert!(!recent_epoch(0.0, 100.0, MAX_METRIC_AGE_MS));
        assert!(!recent_epoch(101.0, 100.0, MAX_METRIC_AGE_MS));
        assert!(!recent_epoch(f64::NAN, 100.0, MAX_METRIC_AGE_MS));
    }

    #[test]
    fn english_tooltip_shape_is_stable() {
        assert_eq!(
            build_english_tooltip("Price", "1.23", "2026-09-26 12:34:56", "Rust backend"),
            "Price\nValue: 1.23\nLast update: 2026-09-26 12:34:56\nSource: Rust backend"
        );
    }
}
