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
fn show_covenants() {
    show_panel("Covenants");
}
fn show_raw() {
    show_panel("Raw");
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
    show_panel("Summary");
    display("kcvCopyStatus", "");
    super::relation_ui::clear_results();
    super::subtab_ui::reset();
    display("kcvVerificationResult", "Awaiting inputs.");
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
    let source = get(result, "source").as_string().unwrap_or_default();
    let coverage = get(result, "coverage").as_string().unwrap_or_default();
    let verification = get(result, "verification_status")
        .as_string()
        .unwrap_or_else(|| "NOT_VERIFIED".to_string());
    display(
        "kcvLookupResults",
        &format!("Source: {source}\nCoverage: {coverage}\nVerification: {verification}"),
    );
    let payload = get(result, "payload");
    if kind == "address" {
        let transactions = get(&payload, "transactions");
        if !transactions.is_undefined() && !transactions.is_null() {
            display("kcvLookupTransactions", &pretty(&transactions));
        }
    } else if kind == "transaction" {
        display("kcvLookupTransactions", &pretty(&payload));
    }
    let outputs = get(&payload, "outputs");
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
}

pub(super) fn on_lookup_error() {
    // Keep the form available for correction; no misleading success or automatic retries.
    toggle_search(false);
    show_panel("Summary");
    super::relation_ui::clear_results();
    super::subtab_ui::reset();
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
