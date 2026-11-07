//! Rust-owned Explorer transaction selection and KCV hand-off.
//! No side effects beyond the UI, no API request until the owner clicks search/inspect.
use js_sys::{Function, Reflect};
use wasm_bindgen::{JsCast, closure::Closure, prelude::*};

fn prop(target: &JsValue, name: &str) -> JsValue {
    Reflect::get(target, &JsValue::from_str(name)).unwrap_or(JsValue::UNDEFINED)
}
fn set(target: &JsValue, name: &str, val: &str) {
    let _ = Reflect::set(target, &JsValue::from_str(name), &JsValue::from_str(val));
}
fn document() -> JsValue {
    prop(&js_sys::global(), "document")
}
fn window() -> JsValue {
    prop(&js_sys::global(), "window")
}
fn call1(target: &JsValue, method: &str, arg: &str) -> JsValue {
    prop(target, method)
        .dyn_into::<Function>()
        .ok()
        .and_then(|f| f.call1(target, &JsValue::from_str(arg)).ok())
        .unwrap_or(JsValue::UNDEFINED)
}
fn id(value: &str) -> JsValue {
    call1(&document(), "getElementById", value)
}
fn valid_txid(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|c| c.is_ascii_hexdigit())
}
fn selected_txid() -> String {
    prop(&id("explorerSelectedTxId"), "textContent")
        .as_string()
        .unwrap_or_default()
}
fn open_kcv() {
    let txid = selected_txid();
    if !valid_txid(&txid) {
        return;
    }
    set(&window(), "__kgwKcvPendingTxid", &txid);
    let _ = call1(&window(), "kgwOpenTab", "kcv");
}
fn toggle_full() {
    let pane = id("explorerTransactionDetails");
    let list = prop(&pane, "classList");
    let _ = call1(&list, "toggle", "kgw-explorer-detail-wide");
}
fn close() {
    let pane = id("explorerTransactionDetails");
    let _ = Reflect::set(&pane, &JsValue::from_str("hidden"), &JsValue::TRUE);
}
fn row_clicked(event: JsValue) {
    let target = prop(&event, "target");
    let row = call1(&target, "closest", "tr.kgw-transaction-row");
    if row.is_null() || row.is_undefined() {
        return;
    }
    let cell = call1(&row, "querySelector", "td:nth-child(2)");
    let txid = prop(&cell, "textContent")
        .as_string()
        .unwrap_or_default()
        .trim()
        .to_owned();
    if !valid_txid(&txid) {
        return;
    }
    set(&id("explorerSelectedTxId"), "textContent", &txid);
    for (target, nth) in [
        ("explorerDetailDate", 1),
        ("explorerDetailDirection", 3),
        ("explorerDetailAmount", 4),
        ("explorerDetailType", 6),
    ] {
        let cell = call1(&row, "querySelector", &format!("td:nth-child({nth})"));
        let value = prop(&cell, "textContent").as_string().unwrap_or_default();
        set(&id(target), "textContent", value.trim());
    }
    let pane = id("explorerTransactionDetails");
    let _ = Reflect::set(&pane, &JsValue::from_str("hidden"), &JsValue::FALSE);
    set(&prop(&pane, "dataset"), "txid", &txid);
}
fn bind(id_name: &str, action: fn()) {
    let node = id(id_name);
    if node.is_null() || node.is_undefined() {
        return;
    }
    let marker = prop(&node, "dataset");
    if prop(&marker, "kgwKcvDetailBound").as_string().as_deref() == Some("true") {
        return;
    }
    let cb = Closure::<dyn FnMut(JsValue)>::new(move |_| action());
    if let Ok(add) = prop(&node, "addEventListener").dyn_into::<Function>() {
        if add
            .call2(
                &node,
                &JsValue::from_str("click"),
                cb.as_ref().unchecked_ref(),
            )
            .is_ok()
        {
            set(&marker, "kgwKcvDetailBound", "true");
            cb.forget();
        }
    }
}
pub fn install() {
    let tbody = id("explorerTransactionsBody");
    if !tbody.is_null() && !tbody.is_undefined() {
        let marker = prop(&tbody, "dataset");
        if prop(&marker, "kgwKcvSelectionBound").as_string().as_deref() != Some("true") {
            let cb = Closure::<dyn FnMut(JsValue)>::new(row_clicked);
            if let Ok(add) = prop(&tbody, "addEventListener").dyn_into::<Function>() {
                if add
                    .call2(
                        &tbody,
                        &JsValue::from_str("click"),
                        cb.as_ref().unchecked_ref(),
                    )
                    .is_ok()
                {
                    set(&marker, "kgwKcvSelectionBound", "true");
                    cb.forget();
                }
            }
        }
    }
    bind("explorerDetailsClose", close);
    bind("explorerDetailsExpand", toggle_full);
    bind("explorerDetailsVerifyKcv", open_kcv);
}
#[cfg(test)]
mod tests {
    use super::valid_txid;
    #[test]
    fn transaction_ids_are_strict() {
        assert!(valid_txid(&"0".repeat(64)));
        assert!(!valid_txid(&"z".repeat(64)));
    }
}
