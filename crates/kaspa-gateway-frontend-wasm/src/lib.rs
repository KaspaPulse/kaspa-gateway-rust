mod bridge_command_builder;
mod bridge_command_options;
mod bridge_frontend_helpers;
mod bridge_instance_settings;
mod bridge_independent_miner_ui;
mod bridge_instance_ui;
mod bridge_port_core;
mod bridge_port_orchestration;
mod bridge_port_ui;
mod bridge_port_validation;
mod bridge_raw_log;
mod bridge_render;
mod bridge_runtime_core;
mod bridge_start_trace;
mod bridge_tab;
mod explorer_addresses;
mod explorer_calendar;
mod explorer_controls;
mod explorer_export;
mod explorer_filters;
mod explorer_force_ui;
mod explorer_kcv_bridge;
mod explorer_live_core;
mod explorer_microscope;
mod explorer_render;
mod explorer_results;
mod explorer_runtime;
mod explorer_state;
mod explorer_summary;
mod explorer_tab;
mod header_live_metrics;
mod kcv_tab;
mod local_raw_log;
mod log_tab;
mod memory_pressure;
mod node_frontend_helpers;
mod node_path_helpers;
mod node_settings_owner;
mod node_start_trace;
mod node_tab;
mod scoped_miner_evidence;
mod settings_addresses;
mod settings_contract;
mod settings_database;
mod settings_diagnostics;
mod settings_layout;
mod settings_paths;
mod settings_persistence;
mod settings_profiles;
mod settings_runtime;
mod settings_schema;
mod settings_state;
mod settings_ui;
mod shell_aux;
mod shell_display;
mod shell_i18n;
mod shell_logger;
mod shell_runtime;
mod startup_evidence;
mod startup_request_gate;
mod top_addresses;

use js_sys::{Array, Date, Function, Intl::NumberFormat, JsString, Object, Reflect};
use wasm_bindgen::{JsCast, prelude::*};

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_name = String)]
    fn js_string(value: &JsValue) -> JsString;

    #[wasm_bindgen(js_name = Number)]
    fn js_number(value: &JsValue) -> f64;

    #[wasm_bindgen(js_name = Boolean)]
    fn js_boolean(value: &JsValue) -> bool;
}

fn nullish_to_empty(value: &JsValue) -> JsValue {
    if value.is_null() || value.is_undefined() {
        JsValue::from_str("")
    } else {
        value.clone()
    }
}

fn js_string_owned(value: &JsValue) -> String {
    String::from(js_string(&nullish_to_empty(value)))
}

fn to_english_digits_text(value: &str) -> String {
    value
        .chars()
        .map(|ch| match ch {
            '٠' | '۰' => '0',
            '١' | '۱' => '1',
            '٢' | '۲' => '2',
            '٣' | '۳' => '3',
            '٤' | '۴' => '4',
            '٥' | '۵' => '5',
            '٦' | '۶' => '6',
            '٧' | '۷' => '7',
            '٨' | '۸' => '8',
            '٩' | '۹' => '9',
            other => other,
        })
        .collect()
}

fn html_escape_text(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#039;"),
            other => escaped.push(other),
        }
    }
    escaped
}

#[wasm_bindgen(js_name = toEnglishDigits)]
pub fn to_english_digits(value: JsValue) -> String {
    to_english_digits_text(&js_string_owned(&value))
}

#[wasm_bindgen(js_name = pick)]
pub fn pick(values: Array) -> JsValue {
    for index in 0..values.length() {
        let value = values.get(index);
        let is_empty_primitive_string = value.as_string().is_some_and(|text| text.is_empty());
        if !value.is_null() && !value.is_undefined() && !is_empty_primitive_string {
            return value;
        }
    }
    JsValue::NULL
}

#[wasm_bindgen(js_name = toNumber)]
pub fn to_number(value: JsValue, fallback: f64) -> f64 {
    let number = js_number(&value);
    if number.is_finite() { number } else { fallback }
}

#[wasm_bindgen(js_name = kgwClean2SafeText)]
pub fn kgw_clean2_safe_text(value: JsValue) -> String {
    html_escape_text(&js_string_owned(&value))
}

fn normalize_date_input_text(value: &str) -> String {
    let clean: String = to_english_digits_text(value)
        .chars()
        .filter(|ch| ch.is_ascii_digit() || *ch == '-')
        .collect();
    let compact: String = clean.chars().filter(|ch| *ch != '-').collect();

    if compact.len() == 8 && compact.bytes().all(|byte| byte.is_ascii_digit()) {
        return format!("{}-{}-{}", &compact[0..4], &compact[4..6], &compact[6..8]);
    }

    clean.chars().take(10).collect()
}

fn date_pattern_is_valid(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(index, byte)| matches!(index, 4 | 7) || byte.is_ascii_digit())
}

fn date_to_epoch_seconds(text: &str) -> JsValue {
    let date = Date::new(&JsValue::from_str(text));
    let millis = date.get_time();
    if millis.is_finite() {
        JsValue::from_f64((millis / 1000.0).floor())
    } else {
        JsValue::NULL
    }
}

fn first_truthy_property(row: &JsValue, names: &[&str]) -> JsValue {
    if row.is_null() || row.is_undefined() {
        return JsValue::UNDEFINED;
    }

    for name in names {
        let key = JsValue::from_str(name);
        let value = Reflect::get(row, &key).unwrap_or(JsValue::UNDEFINED);
        if js_boolean(&value) {
            return value;
        }
    }
    JsValue::UNDEFINED
}

fn first_ascii_date(text: &str) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    chars.windows(10).find_map(|window| {
        let valid = window[4] == '-'
            && window[7] == '-'
            && window
                .iter()
                .enumerate()
                .all(|(index, ch)| matches!(index, 4 | 7) || ch.is_ascii_digit());
        valid.then(|| window.iter().collect())
    })
}

fn js_number_or_zero(value: JsValue) -> f64 {
    let source = if js_boolean(&value) {
        value
    } else {
        JsValue::from_f64(0.0)
    };
    js_number(&source)
}

fn format_three_fraction_digits(number: f64) -> String {
    let locales = Array::new();
    locales.push(&JsValue::from_str("en-US"));
    let options = Object::new();
    let _ = Reflect::set(
        options.as_ref(),
        &JsValue::from_str("minimumFractionDigits"),
        &JsValue::from_f64(3.0),
    );
    let _ = Reflect::set(
        options.as_ref(),
        &JsValue::from_str("maximumFractionDigits"),
        &JsValue::from_f64(3.0),
    );
    let formatter = NumberFormat::new(&locales, &options);
    let value = formatter
        .format()
        .call1(&JsValue::UNDEFINED, &JsValue::from_f64(number))
        .unwrap_or(JsValue::UNDEFINED);
    js_string_owned(&value)
}

#[wasm_bindgen(js_name = normalizeDateInputValue)]
pub fn normalize_date_input_value(value: JsValue) -> String {
    normalize_date_input_text(&js_string_owned(&value))
}

#[wasm_bindgen(js_name = parseDateSeconds)]
pub fn parse_date_seconds(value: JsValue, end_of_day: bool) -> JsValue {
    let normalized = normalize_date_input_value(value);
    if !date_pattern_is_valid(&normalized) {
        return JsValue::NULL;
    }
    let suffix = if end_of_day { "T23:59:59" } else { "T00:00:00" };
    date_to_epoch_seconds(&format!("{normalized}{suffix}"))
}

fn utc_day_to_epoch_seconds(value: JsValue, end_of_day: bool) -> JsValue {
    let day = String::from(js_string(&value));
    let result = date_to_epoch_seconds(&format!("{day}T00:00:00Z"));
    let Some(base) = result.as_f64() else {
        return JsValue::NULL;
    };
    JsValue::from_f64(if end_of_day { base + 86_399.0 } else { base })
}

#[wasm_bindgen(js_name = kgwDayToEpochSeconds)]
pub fn kgw_day_to_epoch_seconds(value: JsValue, end_of_day: bool) -> JsValue {
    utc_day_to_epoch_seconds(value, end_of_day)
}

#[wasm_bindgen(js_name = kgwTxDayToEpochSeconds)]
pub fn kgw_tx_day_to_epoch_seconds(value: JsValue, end_of_day: bool) -> JsValue {
    utc_day_to_epoch_seconds(value, end_of_day)
}

#[wasm_bindgen(js_name = kgwClean2DayToSeconds)]
pub fn kgw_clean2_day_to_seconds(value: JsValue, end_of_day: bool) -> JsValue {
    utc_day_to_epoch_seconds(value, end_of_day)
}

#[wasm_bindgen(js_name = kgwTransactionDateKey)]
pub fn kgw_transaction_date_key(row: JsValue) -> String {
    let raw = first_truthy_property(&row, &["date", "day", "datetime", "timestamp", "time"]);
    let source = if js_boolean(&raw) {
        raw
    } else {
        JsValue::from_str("")
    };
    first_ascii_date(&String::from(js_string(&source))).unwrap_or_else(|| "Unknown Date".to_owned())
}

#[wasm_bindgen(js_name = formatKas)]
pub fn format_kas(value: JsValue) -> String {
    let number = js_number_or_zero(value);
    if !number.is_finite() || number == 0.0 {
        String::new()
    } else {
        format_three_fraction_digits(number)
    }
}

#[wasm_bindgen(js_name = formatUsd)]
pub fn format_usd(value: JsValue) -> String {
    format_three_fraction_digits(js_number_or_zero(value))
}

#[wasm_bindgen(js_name = kgwSummaryFormatKas)]
pub fn kgw_summary_format_kas(value: JsValue) -> String {
    format_kas(value)
}

#[wasm_bindgen(js_name = kgwSummaryFormatUsd)]
pub fn kgw_summary_format_usd(value: JsValue) -> String {
    let number = js_number_or_zero(value);
    if !number.is_finite() || number <= 0.0 {
        String::new()
    } else {
        format_three_fraction_digits(number)
    }
}

#[wasm_bindgen(js_name = kgwClean2Kas)]
pub fn kgw_clean2_kas(value: JsValue) -> String {
    let number = js_number(&value);
    if !number.is_finite() {
        return "N/A".to_owned();
    }
    // A zero net total is a real value. Sompi has eight decimal places:
    // do not hide zero or round small transfers to three decimals.
    let locales = Array::new();
    locales.push(&JsValue::from_str("en-US"));
    let options = Object::new();
    for option in ["minimumFractionDigits", "maximumFractionDigits"] {
        let _ = Reflect::set(
            options.as_ref(),
            &JsValue::from_str(option),
            &JsValue::from_f64(2.0),
        );
    }
    let formatter = NumberFormat::new(&locales, &options);
    formatter
        .format()
        .call1(&JsValue::UNDEFINED, &JsValue::from_f64(number))
        .ok()
        .map(|v| js_string_owned(&v))
        .unwrap_or_else(|| format!("{number:.2}"))
}

#[wasm_bindgen(js_name = kgwClean2Usd)]
pub fn kgw_clean2_usd(value: JsValue) -> String {
    // Explorer's visual currency formatting is deliberately two decimals.
    // The ledger stores exact Sompi/amounts; no database rounding takes place.
    kgw_clean2_kas(value)
}

fn normalize_status_text(value: &str) -> String {
    let mut normalized = String::new();
    let mut pending_space = false;
    for ch in value.trim().to_lowercase().chars() {
        if ch == '_' || ch == '-' || ch.is_whitespace() {
            if !normalized.is_empty() {
                pending_space = true;
            }
            continue;
        }
        if pending_space {
            normalized.push(' ');
            pending_space = false;
        }
        normalized.push(ch);
    }
    normalized
}

fn status_tone_text(value: &str) -> &'static str {
    match normalize_status_text(value).as_str() {
        "running" | "active" | "enabled" | "healthy" | "ok" | "success" | "hashing"
        | "synchronized" | "synced" => "positive",
        "stopped" | "disabled" | "error" | "failed" | "offline" | "unavailable"
        | "disconnected" | "not connected" | "not ready" => "negative",
        "ready" | "available" | "connected" | "verified" | "validated" | "complete"
        | "completed" => "ready",
        "warning"
        | "warn"
        | "degraded"
        | "partial"
        | "starting"
        | "stopping"
        | "syncing"
        | "synchronizing"
        | "not synchronized"
        | "not synced"
        | "waiting for node sync"
        | "awaiting telemetry"
        | "awaiting sync"
        | "pending"
        | "loading"
        | "busy"
        | "fetching"
        | "validating"
        | "reconciling"
        | "waiting for work"
        | "no recent hashing reported" => "warning",
        _ => "neutral",
    }
}

fn status_tone_from_js(value: &JsValue) -> &'static str {
    let source = if js_boolean(value) {
        value.clone()
    } else {
        JsValue::from_str("")
    };
    status_tone_text(&String::from(js_string(&source)))
}

fn get_property(target: &JsValue, name: &str) -> Result<JsValue, JsValue> {
    Reflect::get(target, &JsValue::from_str(name))
}

fn set_property(target: &JsValue, name: &str, value: &JsValue) -> Result<(), JsValue> {
    Reflect::set(target, &JsValue::from_str(name), value).map(|_| ())
}

fn method(target: &JsValue, name: &str) -> Result<Function, JsValue> {
    get_property(target, name)?.dyn_into::<Function>()
}

fn call_method0(target: &JsValue, name: &str) -> Result<JsValue, JsValue> {
    method(target, name)?.call0(target)
}

fn call_method1(target: &JsValue, name: &str, argument: &JsValue) -> Result<JsValue, JsValue> {
    method(target, name)?.call1(target, argument)
}

pub(crate) fn apply_status_tone_js(element: JsValue, state: JsValue) -> Result<(), JsValue> {
    if !js_boolean(&element) {
        return Ok(());
    }

    let dataset = get_property(&element, "dataset")?;
    let key = get_property(&dataset, "i18n")?;
    if js_boolean(&key) {
        let global = js_sys::global();
        let translate = get_property(&global, "kgwT")?;
        if let Some(function) = translate.dyn_ref::<Function>() {
            let translated = function.call1(&global, &key)?;
            let current_text = get_property(&element, "textContent")?;
            if current_text != translated {
                let _ = call_method1(&element, "removeAttribute", &JsValue::from_str("data-i18n"))?;
            }
        }
    }

    set_property(
        &dataset,
        "statusTone",
        &JsValue::from_str(status_tone_from_js(&state)),
    )
}

#[derive(Debug, Clone, Eq, PartialEq)]
struct StatusSummaryPart {
    label: String,
    value: String,
    tone: &'static str,
}

fn status_summary_parts(text: &str) -> Vec<StatusSummaryPart> {
    text.split(" | ")
        .map(|part| {
            let split = part.find(": ");
            let (label, value) = if let Some(index) = split {
                (part[..index + 2].to_owned(), part[index + 2..].to_owned())
            } else {
                (String::new(), part.to_owned())
            };
            let tone = if label == "RPC error: " {
                status_tone_text("error")
            } else {
                status_tone_text(&value)
            };
            StatusSummaryPart { label, value, tone }
        })
        .collect()
}

#[wasm_bindgen(js_name = statusTone)]
pub fn status_tone(state: JsValue) -> String {
    status_tone_from_js(&state).to_owned()
}

#[wasm_bindgen(js_name = applyStatusTone)]
pub fn apply_status_tone(element: JsValue, state: JsValue) -> Result<(), JsValue> {
    apply_status_tone_js(element, state)
}

#[wasm_bindgen(js_name = renderStatusSummary)]
pub fn render_status_summary(element: JsValue, text: JsValue) -> Result<(), JsValue> {
    if !js_boolean(&element) {
        return Ok(());
    }

    let dataset = get_property(&element, "dataset")?;
    let is_bridge = js_boolean(&call_method1(&element, "closest", &JsValue::from_str("#kaspa-bridge"))?);
    let lang = get_property(&get_property(&get_property(&js_sys::global(), "document")?, "documentElement")?, "lang")?;
    if let (Some(current), Some(requested)) = (
        get_property(&dataset, "statusSummary")?.as_string(),
        text.as_string(),
    ) && current == requested && (!is_bridge || get_property(&dataset,"summaryLanguage")? == lang)
    {
        let existing = call_method1(
            &element,
            "querySelector",
            &JsValue::from_str(".kgw-status-value"),
        )?;
        if js_boolean(&existing) {
            return Ok(());
        }
    }

    let rendered_text = String::from(js_string(&text));
    let global = js_sys::global();
    let document = get_property(&global, "document")?;
    let content = call_method0(&document, "createDocumentFragment")?;

    for (index, part) in status_summary_parts(&rendered_text).iter().enumerate() {
        if index > 0 {
            let separator = call_method1(&document, "createTextNode", &JsValue::from_str(" | "))?;
            let _ = call_method1(&content, "appendChild", &separator)?;
        }

        let item = call_method1(&document, "createElement", &JsValue::from_str("span"))?;
        set_property(&item, "className", &JsValue::from_str("kgw-status-item"))?;

        let shown_label = if is_bridge {
            part.label.strip_suffix(": ").map(|key| format!("{}: ",bridge_frontend_helpers::bridge_copy(key))).unwrap_or_else(||part.label.clone())
        } else {part.label.clone()};
        let label = call_method1(&document, "createTextNode", &JsValue::from_str(&shown_label))?;
        let _ = call_method1(&item, "appendChild", &label)?;

        let badge = call_method1(&document, "createElement", &JsValue::from_str("span"))?;
        set_property(&badge, "className", &JsValue::from_str("kgw-status-value"))?;
        let shown_value = if is_bridge {bridge_frontend_helpers::bridge_copy(&part.value)} else {part.value.clone()};
        set_property(&badge, "textContent", &JsValue::from_str(&shown_value))?;
        apply_status_tone_js(
            badge.clone(),
            JsValue::from_str(if part.label == "RPC error: " {
                "error"
            } else {
                &part.value
            }),
        )?;
        let _ = call_method1(&item, "appendChild", &badge)?;
        let _ = call_method1(&content, "appendChild", &item)?;
    }

    let _ = call_method1(&element, "replaceChildren", &content)?;
    set_property(&dataset, "summaryLanguage", &lang)?;
    set_property(&dataset, "statusSummary", &text)
}

// The explorer uses only a validated USD sample held by the Rust header owner.
#[wasm_bindgen(js_name = parseHeaderUsdPrice)]
pub fn parse_header_usd_price() -> Result<f64, JsValue> {
    Ok(header_live_metrics::current_usd_price().unwrap_or(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arabic_and_persian_digits_are_normalized() {
        assert_eq!(to_english_digits_text("A١٢٣-۴۵۶-٧۸۹٠"), "A123-456-7890");
    }

    #[test]
    fn safe_text_preserves_escape_order() {
        assert_eq!(
            html_escape_text("A&B <tag> \"quote\" 'single'"),
            "A&amp;B &lt;tag&gt; &quot;quote&quot; &#039;single&#039;"
        );
    }

    #[test]
    fn plain_text_is_stable() {
        assert_eq!(to_english_digits_text("abc-123"), "abc-123");
        assert_eq!(html_escape_text("abc-123"), "abc-123");
    }

    #[test]
    fn status_tone_normalization_matches_frontend_contract() {
        for (input, expected) in [
            ("running", "positive"),
            (" Running ", "positive"),
            ("NOT_READY", "negative"),
            ("not-ready", "negative"),
            ("completed", "ready"),
            ("Validating", "warning"),
            ("waiting   for-work", "warning"),
            ("something else", "neutral"),
        ] {
            assert_eq!(status_tone_text(input), expected, "{input}");
        }
    }

    #[test]
    fn status_summary_parts_match_frontend_contract() {
        assert_eq!(
            status_summary_parts("Node: Running | RPC: Ready | Mining: hashing"),
            vec![
                StatusSummaryPart {
                    label: "Node: ".to_owned(),
                    value: "Running".to_owned(),
                    tone: "positive",
                },
                StatusSummaryPart {
                    label: "RPC: ".to_owned(),
                    value: "Ready".to_owned(),
                    tone: "ready",
                },
                StatusSummaryPart {
                    label: "Mining: ".to_owned(),
                    value: "hashing".to_owned(),
                    tone: "positive",
                },
            ]
        );
        assert_eq!(
            status_summary_parts("RPC error: timeout | Sync: unknown"),
            vec![
                StatusSummaryPart {
                    label: "RPC error: ".to_owned(),
                    value: "timeout".to_owned(),
                    tone: "negative",
                },
                StatusSummaryPart {
                    label: "Sync: ".to_owned(),
                    value: "unknown".to_owned(),
                    tone: "neutral",
                },
            ]
        );
        assert_eq!(
            status_summary_parts("Ready"),
            vec![StatusSummaryPart {
                label: String::new(),
                value: "Ready".to_owned(),
                tone: "ready",
            }]
        );
    }
}

// The native host opts in at document initialization. Never allocate a trace
// payload or make an IPC roundtrip during ordinary navigation.
fn ui_trace_enabled() -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        js_sys::Reflect::get(
            &js_sys::global(),
            &wasm_bindgen::JsValue::from_str("__KGW_UI_TRACE_ENABLED__"),
        )
        .ok()
        .and_then(|flag| flag.as_bool())
        .unwrap_or(false)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        false
    }
}
