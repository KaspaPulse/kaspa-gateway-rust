//! Rust/WASM-owned on-demand KCV user interface for KaspaGateway.
//! No scheduler, polling loop, background monitor, or implicit network request.
use std::cell::RefCell;

use js_sys::{Array, Function, JSON, Object, Promise, Reflect};
use wasm_bindgen::{JsCast, closure::Closure, prelude::*};
use wasm_bindgen_futures::{JsFuture, spawn_local};

#[path = "kcv_relation_ui.rs"]
mod relation_ui;
#[path = "kcv_result_ui.rs"]
mod result_ui;
#[path = "kcv_subtab_ui.rs"]
mod subtab_ui;

thread_local! {
    // The last user-selected search kind survives translation-driven select rewrites.
    // No persistence, background work or automatic network request.
    static KCV_SELECTED_KIND: RefCell<Option<String>> = const { RefCell::new(None) };
    static KCV_NAV_HISTORY: RefCell<Vec<(String, String)>> = const { RefCell::new(Vec::new()) };
}

fn set_selected_kind(kind: &str) {
    if !matches!(kind, "address" | "transaction" | "covenant") {
        return;
    }
    KCV_SELECTED_KIND.with(|selected| *selected.borrow_mut() = Some(kind.to_owned()));
    set_value("kcvLookupKind", kind);
    for (id, value) in [
        ("kcvKindAddress", "address"),
        ("kcvKindTransaction", "transaction"),
        ("kcvKindCovenant", "covenant"),
    ] {
        let button = element(id);
        if button.is_null() {
            continue;
        }
        let active = value == kind;
        put(
            &button,
            "className",
            &JsValue::from_str(if active {
                "kgw-kcv-kind-button active"
            } else {
                "kgw-kcv-kind-button"
            }),
        );
        if let Ok(attribute) = get(&button, "setAttribute").dyn_into::<Function>() {
            let _ = attribute.call2(
                &button,
                &JsValue::from_str("aria-pressed"),
                &JsValue::from_str(if active { "true" } else { "false" }),
            );
        }
    }
}
fn select_address() {
    set_selected_kind("address");
}
fn select_transaction() {
    set_selected_kind("transaction");
}
fn select_covenant() {
    set_selected_kind("covenant");
}

fn selected_kind_for_lookup() -> String {
    let observed = read_value("kcvLookupKind").trim().to_ascii_lowercase();
    let selected = KCV_SELECTED_KIND.with(|value| value.borrow().clone());
    if let Some(kind) = selected {
        // Reconcile visible select and the user's explicit choice before dispatch.
        if observed != kind {
            set_value("kcvLookupKind", &kind);
        }
        kind
    } else {
        observed
    }
}

fn get(target: &JsValue, key: &str) -> JsValue {
    Reflect::get(target, &JsValue::from_str(key)).unwrap_or(JsValue::UNDEFINED)
}

fn put(target: &JsValue, key: &str, value: &JsValue) {
    let _ = Reflect::set(target, &JsValue::from_str(key), value);
}

fn global_window() -> JsValue {
    get(&js_sys::global(), "window")
}

fn element(id: &str) -> JsValue {
    let document = get(&global_window(), "document");
    get(&document, "getElementById")
        .dyn_into::<Function>()
        .ok()
        .and_then(|function| function.call1(&document, &JsValue::from_str(id)).ok())
        .unwrap_or(JsValue::NULL)
}

fn read_value(id: &str) -> String {
    get(&element(id), "value").as_string().unwrap_or_default()
}

fn set_value(id: &str, value: &str) {
    put(&element(id), "value", &JsValue::from_str(value));
}

fn display(id: &str, message: &str) {
    put(&element(id), "textContent", &JsValue::from_str(message));
}

fn set_busy(id: &str, busy: bool) {
    put(&element(id), "disabled", &JsValue::from_bool(busy));
}

fn readable(value: &JsValue) -> String {
    if let Some(text) = value.as_string() {
        return text;
    }
    JSON::stringify(value)
        .ok()
        .map(String::from)
        .filter(|text| text.len() <= 32_768)
        .unwrap_or_else(|| "KCV returned a non-text error".to_owned())
}

fn pretty(value: &JsValue) -> String {
    JSON::stringify_with_replacer_and_space(value, &JsValue::NULL, &JsValue::from_f64(2.0))
        .ok()
        .map(String::from)
        .filter(|text| text.len() <= 1_500_000)
        .unwrap_or_else(|| "KCV result too large or unavailable".to_owned())
}

async fn invoke(command: &str, data: &JsValue) -> Result<JsValue, JsValue> {
    let tauri = get(&global_window(), "__TAURI__");
    let candidates = [
        get(&get(&tauri, "core"), "invoke"),
        get(&get(&tauri, "tauri"), "invoke"),
        get(&tauri, "invoke"),
        get(&global_window(), "__TAURI_INVOKE__"),
    ];
    let function = candidates
        .into_iter()
        .find_map(|candidate| candidate.dyn_into::<Function>().ok())
        .ok_or_else(|| JsValue::from_str("KGW Tauri API unavailable"))?;
    let returned = function.call2(&JsValue::UNDEFINED, &JsValue::from_str(command), data)?;
    JsFuture::from(Promise::resolve(&returned)).await
}

fn bind_click(id: &str, action: fn()) {
    let button = element(id);
    if button.is_null() || button.is_undefined() {
        return;
    }
    let dataset = get(&button, "dataset");
    if get(&dataset, "kcvBound").as_string().as_deref() == Some("true") {
        return;
    }
    let closure = Closure::<dyn FnMut(JsValue)>::new(move |_event| action());
    if let Ok(add) = get(&button, "addEventListener").dyn_into::<Function>()
        && add
            .call2(
                &button,
                &JsValue::from_str("click"),
                closure.as_ref().unchecked_ref(),
            )
            .is_ok()
    {
        put(&dataset, "kcvBound", &JsValue::from_str("true"));
        closure.forget();
    }
}

fn hex64(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn numeric_index(value: &str) -> Result<u32, &'static str> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err("Authorizing index must be a non-negative integer");
    }
    value
        .parse::<u32>()
        .map_err(|_| "Authorizing index outside u32 range")
}

fn property_text(target: &JsValue, camel: &str, snake: &str) -> String {
    get(target, camel)
        .as_string()
        .or_else(|| get(target, snake).as_string())
        .unwrap_or_default()
}

fn property_number(target: &JsValue, camel: &str, snake: &str) -> Option<f64> {
    get(target, camel)
        .as_f64()
        .or_else(|| get(target, snake).as_f64())
}

fn normalize_authorized_outputs(text: &str) -> Result<Array, String> {
    if text.len() > 2_000_000 {
        return Err("Authorized outputs exceed the 2 MB UI limit".to_owned());
    }
    let parsed =
        JSON::parse(text).map_err(|_| "Authorized outputs must be valid JSON".to_owned())?;
    if !Array::is_array(&parsed) {
        return Err("Authorized outputs must be a JSON array".to_owned());
    }
    let source = Array::from(&parsed);
    if source.length() == 0 {
        return Err("At least one authorized output is required".to_owned());
    }
    let normalized = Array::new();
    for position in 0..source.length() {
        let item = source.get(position);
        let index = property_number(&item, "index", "index")
            .ok_or_else(|| format!("Output {position}: index is required"))?;
        let value = property_number(&item, "value", "value")
            .ok_or_else(|| format!("Output {position}: value is required"))?;
        let version = property_number(&item, "scriptPublicKeyVersion", "script_public_key_version")
            .ok_or_else(|| format!("Output {position}: scriptPublicKeyVersion is required"))?;
        let script_hex = property_text(&item, "scriptHex", "script_hex");

        if !index.is_finite() || index < 0.0 || index.fract() != 0.0 || index > u32::MAX as f64 {
            return Err(format!("Output {position}: index is outside u32 range"));
        }
        if !value.is_finite() || value < 0.0 || value.fract() != 0.0 {
            return Err(format!(
                "Output {position}: value must be a non-negative integer"
            ));
        }
        if !version.is_finite()
            || version < 0.0
            || version.fract() != 0.0
            || version > u16::MAX as f64
        {
            return Err(format!(
                "Output {position}: scriptPublicKeyVersion is outside u16 range"
            ));
        }
        if script_hex.is_empty()
            || !script_hex.is_ascii()
            || !script_hex.len().is_multiple_of(2)
            || !script_hex.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(format!(
                "Output {position}: scriptHex must be even-length hexadecimal"
            ));
        }

        let output = Object::new();
        put(output.as_ref(), "index", &JsValue::from_f64(index));
        put(output.as_ref(), "value", &JsValue::from_f64(value));
        put(
            output.as_ref(),
            "scriptPublicKeyVersion",
            &JsValue::from_f64(version),
        );
        put(
            output.as_ref(),
            "scriptHex",
            &JsValue::from_str(&script_hex.to_ascii_lowercase()),
        );
        normalized.push(output.as_ref());
    }
    Ok(normalized)
}

fn lookup_on_demand() {
    let kind = selected_kind_for_lookup();
    let value = read_value("kcvLookupValue").trim().to_owned();
    if value.is_empty() || value.len() > 256 {
        display("kcvLookupSummary", "Enter a valid address or identifier.");
        return;
    }

    let request = Object::new();
    put(request.as_ref(), "kind", &JsValue::from_str(&kind));
    put(request.as_ref(), "value", &JsValue::from_str(&value));
    put(request.as_ref(), "limit", &JsValue::from_f64(20.0));
    let opted_in = kind == "covenant"
        && get(&element("kcvUsePublicIndexer"), "checked").as_bool() == Some(true);
    put(
        request.as_ref(),
        "use_public_indexer",
        &JsValue::from_bool(opted_in),
    );
    let args = Object::new();
    put(args.as_ref(), "request", request.as_ref());

    set_busy("kcvLookupRun", true);
    result_ui::on_lookup_started();
    display("kcvLookupSummary", "Searching on demand...");
    display("kcvLookupResults", "");
    display("kcvLookupRaw", "");

    spawn_local(async move {
        match invoke("kgw_kcv_lookup_v1", args.as_ref()).await {
            Ok(result) => {
                let status = get(&result, "status").as_string().unwrap_or_default();
                let verification = get(&result, "verification_status")
                    .as_string()
                    .unwrap_or_else(|| "NOT_VERIFIED".to_owned());
                let coverage = get(&result, "coverage").as_string().unwrap_or_default();
                display(
                    "kcvLookupSummary",
                    &format!("{status} · {verification} · {coverage}"),
                );
                display(
                    "kcvLookupResults",
                    "Source data loaded. Verification remains separate.",
                );
                display("kcvLookupRaw", &pretty(&get(&result, "payload")));
                result_ui::on_lookup_completed(&result);
            }
            Err(error) => {
                display(
                    "kcvLookupSummary",
                    &format!("KCV_LOOKUP_ERROR: {}", readable(&error)),
                );
                result_ui::on_lookup_error();
            }
        }
        set_busy("kcvLookupRun", false);
    });
}

pub fn consume_pending_lookup() {
    let window = global_window();
    let pending = get(&window, "__kgwKcvPendingTxid")
        .as_string()
        .unwrap_or_default();
    if !hex64(&pending) || element("kcvLookupValue").is_null() {
        return;
    }
    put(&window, "__kgwKcvPendingTxid", &JsValue::UNDEFINED);
    set_selected_kind("transaction");
    set_value("kcvLookupValue", &pending);
    lookup_on_demand();
}

// Navigation is explicit per user click. The configured backend alone validates
// queries; the UI must neither infer a covenant proof nor initiate auto-fetches.
pub(super) fn navigate_to(kind: &str, value: &str) {
    if kind == "outputs" {
        result_ui::show_panel("Outputs");
        subtab_ui::show("Outputs");
        return;
    }
    if !matches!(kind, "address" | "transaction" | "covenant") {
        return;
    }
    if value.trim().is_empty() || value.len() > 256 {
        return;
    }
    if matches!(kind, "transaction" | "covenant") && !hex64(value) {
        return;
    }
    let previous_kind = selected_kind_for_lookup();
    let previous_value = read_value("kcvLookupValue").trim().to_owned();
    if (previous_kind.as_str(), previous_value.as_str()) == (kind, value) {
        return;
    }
    if !previous_value.is_empty() {
        KCV_NAV_HISTORY.with(|trail| {
            let mut trail = trail.borrow_mut();
            if trail.len() == 12 {
                trail.remove(0);
            }
            trail.push((previous_kind, previous_value));
        });
    }
    put(&element("kcvGoBack"), "hidden", &JsValue::FALSE);
    set_selected_kind(kind);
    set_value("kcvLookupValue", value);
    lookup_on_demand();
}

fn go_back() {
    let previous = KCV_NAV_HISTORY.with(|trail| trail.borrow_mut().pop());
    let Some((kind, value)) = previous else {
        put(&element("kcvGoBack"), "hidden", &JsValue::TRUE);
        return;
    };
    set_selected_kind(&kind);
    set_value("kcvLookupValue", &value);
    if KCV_NAV_HISTORY.with(|trail| trail.borrow().is_empty()) {
        put(&element("kcvGoBack"), "hidden", &JsValue::TRUE);
    }
    lookup_on_demand();
}

fn verify_genesis() {
    let expected = read_value("kcvExpectedId").trim().to_ascii_lowercase();
    let transaction = read_value("kcvAuthorizingTx").trim().to_ascii_lowercase();
    if !hex64(&expected) || !hex64(&transaction) {
        display(
            "kcvVerificationResult",
            "Both identifiers require exactly 64 hexadecimal characters.",
        );
        return;
    }
    let index = match numeric_index(read_value("kcvAuthorizingIndex").trim()) {
        Ok(value) => value,
        Err(message) => {
            display("kcvVerificationResult", message);
            return;
        }
    };
    let outputs = match normalize_authorized_outputs(&read_value("kcvAuthorizedOutputs")) {
        Ok(outputs) => outputs,
        Err(message) => {
            display("kcvVerificationResult", &message);
            return;
        }
    };

    let input = Object::new();
    put(
        input.as_ref(),
        "expectedCovenantId",
        &JsValue::from_str(&expected),
    );
    put(
        input.as_ref(),
        "authorizingTransactionId",
        &JsValue::from_str(&transaction),
    );
    put(
        input.as_ref(),
        "authorizingIndex",
        &JsValue::from_f64(f64::from(index)),
    );
    put(input.as_ref(), "authorizedOutputs", outputs.as_ref());

    let args = Object::new();
    put(args.as_ref(), "input", input.as_ref());
    set_busy("kcvVerifyGenesis", true);
    display(
        "kcvVerificationResult",
        "Verifying the supplied claim with the native KIP-20 engine...",
    );

    spawn_local(async move {
        match invoke("kgw_kcv_verify_native_genesis_v1", args.as_ref()).await {
            Ok(result) => display("kcvVerificationResult", &pretty(&result)),
            Err(error) => display(
                "kcvVerificationResult",
                &format!("KCV_VERIFICATION_REJECTED: {}", readable(&error)),
            ),
        }
        set_busy("kcvVerifyGenesis", false);
    });
}

#[wasm_bindgen(js_name = kcvInitTab)]
pub fn init_tab() {
    bind_click("kcvKindAddress", select_address);
    bind_click("kcvKindTransaction", select_transaction);
    bind_click("kcvKindCovenant", select_covenant);
    let current = KCV_SELECTED_KIND.with(|saved| saved.borrow().clone());
    set_selected_kind(current.as_deref().unwrap_or("address"));
    bind_click("kcvLookupRun", lookup_on_demand);
    bind_click("kcvGoBack", go_back);
    relation_ui::bind_table_navigation();
    subtab_ui::bind();
    bind_click("kcvVerifyGenesis", verify_genesis);
    result_ui::bind_result_ui();
    consume_pending_lookup();
}

#[cfg(test)]
mod tests {
    use super::{hex64, numeric_index};

    #[test]
    fn identifiers_and_indices_are_strict() {
        assert!(hex64(&"a".repeat(64)));
        assert!(!hex64(&"z".repeat(64)));
        assert_eq!(numeric_index("4294967295"), Ok(u32::MAX));
        assert!(numeric_index("-1").is_err());
        assert!(numeric_index("4294967296").is_err());
    }
}
