//! Owner-approved compact search, bounded result categories and copy operations.
//! Presentation is Rust/WASM-owned; no background requests, no persistence.
use js_sys::{Function, Promise};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::{JsFuture, spawn_local};

use super::{bind_click, display, element, get, global_window, pretty, put, read_value, set_value};

fn toggle_hidden(id: &str, hidden: bool) {
    let target = element(id);
    if !target.is_null() {
        put(&target, "hidden", &JsValue::from_bool(hidden));
    }
}

fn attribute(id: &str, name: &str, value: &str) {
    let target = element(id);
    if let Ok(function) = get(&target, "setAttribute").dyn_into::<Function>() {
        let _ = function.call2(&target, &JsValue::from_str(name), &JsValue::from_str(value));
    }
}

fn panel_index(name: &str) -> Option<usize> {
    ["Summary", "Transactions", "Outputs"]
        .iter()
        .position(|candidate| candidate == &name)
}

pub(super) fn show_panel(name: &str) {
    if panel_index(name).is_none() {
        return;
    }
    for category in ["Summary", "Transactions", "Outputs"] {
        let active = category == name;
        toggle_hidden(&format!("kcvPanel{category}"), !active);
        let tab = format!("kcvTab{category}");
        put(
            &element(&tab),
            "className",
            &JsValue::from_str(if active {
                "kgw-kcv-result-tab active"
            } else {
                "kgw-kcv-result-tab"
            }),
        );
        attribute(&tab, "aria-selected", if active { "true" } else { "false" });
    }
}

fn show_summary() {
    show_panel("Summary");
}
fn show_transactions() {
    show_panel("Transactions");
}
fn show_outputs() {
    show_panel("Outputs");
}

fn toggle_search(collapse: bool) {
    toggle_hidden("kcvSearchCompact", !collapse);
    toggle_hidden("kcvSearchForm", collapse);
    if collapse {
        let kind = read_value("kcvLookupKind");
        let value = read_value("kcvLookupValue");
        let query: String = value.chars().take(75).collect();
        let ellipsis = if value.chars().count() > 75 {
            "…"
        } else {
            ""
        };
        display(
            "kcvSearchCompactLabel",
            &format!("{kind} · {query}{ellipsis}"),
        );
        attribute("kcvSearchCompactLabel", "title", &value);
    }
}

fn expand_search() {
    toggle_search(false);
}

pub(super) fn on_lookup_started() {
    super::export_ui::reset();
    toggle_hidden("kcvRefreshExternal", true);
    show_panel("Summary");
    display("kcvCopyStatus", "");
    super::relation_ui::clear_results();
    super::subtab_ui::reset();
    put(&element("kcvCoverageWarning"), "hidden", &JsValue::TRUE);
    display("kcvCoverageWarning", "");
    display(
        "kcvVerificationResult",
        super::ui_text("Waiting for independent evidence.", "بانتظار أدلة مستقلة."),
    );
    display("kcvLookupTransactions", "No transaction data loaded.");
    display("kcvLookupOutputs", "No output data loaded.");
    display(
        "kcvCovenantIndexNote",
        "No independent covenant proof has been established.",
    );
}

pub(super) fn on_lookup_completed(result: &JsValue) {
    let kind = get(result, "kind").as_string().unwrap_or_default();
    if matches!(kind.as_str(), "address" | "transaction" | "covenant") {
        // The completed result must agree with the compact search type shown to the user.
        set_value("kcvLookupKind", &kind);
    }
    let status = get(result, "status").as_string().unwrap_or_default();
    // Only saved, source-reconciled local snapshots offer manual refresh.
    toggle_hidden("kcvRefreshExternal", status != "FOUND_LOCAL_ARCHIVE");
    put(&element("kcvRefreshExternal"), "disabled", &JsValue::FALSE);
    let source = get(result, "source").as_string().unwrap_or_default();
    let coverage = get(result, "coverage").as_string().unwrap_or_default();
    let verification = get(result, "verification_status")
        .as_string()
        .unwrap_or_else(|| "NOT_VERIFIED".to_string());
    let message = match status.as_str() {
        "FOUND_SOURCE_DATA" => super::ui_text(
            "Source information loaded. It is not an independent covenant proof.",
            "تم جلب المعلومات من المصدر؛ ليست إثباتًا مستقلًا للعهد.",
        ),
        "PARTIAL_SOURCE_DATA" => super::ui_text(
            "Partial information: the transaction page is unavailable or incomplete.",
            "المعلومات جزئية: صفحة المعاملات غير متاحة أو غير مكتملة.",
        ),
        "FOUND_LOCAL_ARCHIVE" => super::ui_text(
            "Saved local covenant history opened without contacting public sources. Snapshot is not live.",
            "فُتح سجل العهد المحفوظ محليًا دون الاتصال بمصادر خارجية. هذه لقطة وليست حالة لحظية.",
        ),
        "FOUND_PARTIAL_FALLBACK" => super::ui_text(
            "KaspaCom free fallback: partial indexed actions and active outputs only. History is NOT complete.",
            "مصدر KaspaCom المجاني الاحتياطي: إجراءات مفهرسة ومخرجات نشطة جزئية فقط؛ التاريخ ليس مكتملًا.",
        ),
        "FOUND_EXTERNAL_INDEX_DATA" => super::ui_text(
            "Public indexer record found. The indexer's claims are not independently verified.",
            "وجد الفهرس العام سجلًا. ادعاءات الفهرس لم تُتحقق بصورة مستقلة.",
        ),
        "EXTERNAL_INDEX_NO_RECORD" => super::ui_text(
            "No public record found. This does not prove that the covenant is absent.",
            "لم يجد الفهرس سجلًا. هذا لا يثبت عدم وجود العهد.",
        ),
        "COVENANT_INDEX_NOT_CONFIGURED" => super::ui_text(
            "External search is off. To search a covenant ID, enable it under Data source & privacy.",
            "البحث الخارجي معطل. للبحث بمعرّف عهد، فعّله من «مصدر البيانات والخصوصية».",
        ),
        _ => super::ui_text(
            "Search complete. Check the source and coverage.",
            "اكتمل البحث؛ راجع المصدر ونطاق البيانات.",
        ),
    };
    display("kcvLookupSummary", message);
    if kind == "covenant" {
        let id = get(result, "query").as_string().unwrap_or_default();
        if super::hex64(&id) {
            super::set_value("kcvExpectedId", &id);
        }
        // Do not guess the authorizing outpoint or script list from indexer metadata.
    }
    let payload = get(result, "payload");
    let events_total = get(&payload, "event_count").as_f64();
    let outputs_total = get(&payload, "utxo_count").as_f64();
    let event_count_loaded = get(&payload, "events");
    let output_count_loaded = get(&payload, "utxos");
    let events_loaded = if js_sys::Array::is_array(&event_count_loaded) {
        Some(js_sys::Array::from(&event_count_loaded).length())
    } else {
        None
    };
    let outputs_loaded = if js_sys::Array::is_array(&output_count_loaded) {
        Some(js_sys::Array::from(&output_count_loaded).length())
    } else {
        None
    };
    let truncated_events = get(&payload, "events_truncated").as_bool() == Some(true);
    let truncated_outputs = get(&payload, "utxos_truncated").as_bool() == Some(true);
    let snapshot_daa = get(&payload, "snapshot_last_activity_daa")
        .as_f64()
        .filter(|n| n.is_finite() && *n >= 0.0)
        .map(|n| n as u64);
    let source_details = format!(
        "Source: {source}\nCoverage: {coverage}\nVerification: {verification}\nSaved snapshot DAA: {snapshot_daa:?} (not live)\nEvents/actions in response: {events_loaded:?} / reported {events_total:?}, truncated={truncated_events}\nOutputs in response: {outputs_loaded:?} / reported {outputs_total:?}, truncated={truncated_outputs}\nSource claims are not independent proof of consensus or full lineage."
    );
    display("kcvLookupResults", &source_details);
    if kind == "address" {
        let transactions = get(&payload, "transactions");
        if !transactions.is_undefined() && !transactions.is_null() {
            display("kcvLookupTransactions", &pretty(&transactions));
        }
    } else if kind == "transaction" {
        display("kcvLookupTransactions", &pretty(&payload));
    } else if kind == "covenant" {
        display("kcvLookupTransactions", &pretty(&get(&payload, "events")));
    }
    let outputs = if kind == "covenant" {
        get(&payload, "utxos")
    } else {
        get(&payload, "outputs")
    };
    if !outputs.is_undefined() && !outputs.is_null() {
        display("kcvLookupOutputs", &pretty(&outputs));
    } else {
        display(
            "kcvLookupOutputs",
            "This bounded source response has no separate UTXO/output list. No unspent claim is made.",
        );
    }
    if kind == "covenant" {
        display(
            "kcvCovenantIndexNote",
            &format!(
                "{status} · {verification}. Direct index data are not independent on-chain verification."
            ),
        );
    }
    show_panel("Summary");
    toggle_search(false);
    super::relation_ui::render(result);
    super::export_ui::accept(result);
}

pub(super) fn on_lookup_error() {
    super::export_ui::reset();
    toggle_hidden("kcvRefreshExternal", true);
    // Keep the form available for correction; no misleading success or automatic retries.
    toggle_search(false);
    show_panel("Summary");
    super::relation_ui::clear_results();
    super::subtab_ui::reset();
    put(&element("kcvCoverageWarning"), "hidden", &JsValue::TRUE);
    display("kcvCoverageWarning", "");
}

fn copy_section(id: &str, label: &str) {
    let value = get(&element(id), "textContent")
        .as_string()
        .unwrap_or_default();
    if value.trim().is_empty() || value.len() > 2_000_000 {
        display(
            "kcvCopyStatus",
            "Nothing bounded and loaded to copy from this section.",
        );
        return;
    }
    copy_text(format!("{label}\n{value}"));
}

fn copy_summary() {
    let s = get(&element("kcvLookupSummary"), "textContent")
        .as_string()
        .unwrap_or_default();
    let details = get(&element("kcvLookupResults"), "textContent")
        .as_string()
        .unwrap_or_default();
    copy_text(format!("Summary\n{s}\n{details}"));
}
fn copy_transactions() {
    copy_section("kcvLookupTransactions", "Transactions");
}
fn copy_outputs() {
    copy_section("kcvLookupOutputs", "Outputs (not verified UTXOs)");
}
fn copy_covenants() {
    copy_section("kcvVerificationResult", "Covenant claim verification");
}
fn copy_raw() {
    copy_section("kcvLookupRaw", "Raw source data");
}

fn copy_all() {
    let sections = [
        ("Summary", "kcvLookupSummary"),
        ("Source/coverage", "kcvLookupResults"),
        ("Transactions", "kcvLookupTransactions"),
        ("Outputs", "kcvLookupOutputs"),
        ("Covenant claim", "kcvVerificationResult"),
        ("Raw source data", "kcvLookupRaw"),
    ];
    let mut combined = String::new();
    for (name, id) in sections {
        let value = get(&element(id), "textContent")
            .as_string()
            .unwrap_or_default();
        if value.trim().is_empty()
            || value == "No search requested"
            || value == "No transaction data loaded."
            || value == "No output data loaded."
            || value == "Awaiting inputs."
        {
            continue;
        }
        if combined.len() + value.len() > 2_200_000 {
            display(
                "kcvCopyStatus",
                "Loaded data exceed copy limit; copy individual sections.",
            );
            return;
        }
        combined.push_str(&format!("\n## {name}\n{value}\n"));
    }
    if combined.is_empty() {
        display("kcvCopyStatus", "No loaded sections to copy.");
        return;
    }
    copy_text(combined);
}

fn copy_text(text: String) {
    if text.len() > 2_200_000 {
        display(
            "kcvCopyStatus",
            "Copy limit exceeded; use individual sections.",
        );
        return;
    }
    let navigator = get(&global_window(), "navigator");
    let clipboard = get(&navigator, "clipboard");
    let Ok(writer) = get(&clipboard, "writeText").dyn_into::<Function>() else {
        display("kcvCopyStatus", "Clipboard unavailable. No data copied.");
        return;
    };
    let Ok(operation) = writer.call1(&clipboard, &JsValue::from_str(&text)) else {
        display(
            "kcvCopyStatus",
            "Clipboard permission rejected. No data copied.",
        );
        return;
    };
    spawn_local(async move {
        if JsFuture::from(Promise::resolve(&operation)).await.is_ok() {
            display("kcvCopyStatus", "Loaded section copied.");
        } else {
            display(
                "kcvCopyStatus",
                "Clipboard permission rejected. No data copied.",
            );
        }
    });
}

pub(super) fn bind_result_ui() {
    bind_click("kcvSearchExpand", expand_search);
    bind_click("kcvTabSummary", show_summary);
    bind_click("kcvTabTransactions", show_transactions);
    bind_click("kcvTabOutputs", show_outputs);
    bind_click("kcvCopySummary", copy_summary);
    bind_click("kcvCopyTransactions", copy_transactions);
    bind_click("kcvCopyOutputs", copy_outputs);
    bind_click("kcvCopyCovenants", copy_covenants);
    bind_click("kcvCopyRaw", copy_raw);
    bind_click("kcvCopyAll", copy_all);
    show_panel("Summary");
}
