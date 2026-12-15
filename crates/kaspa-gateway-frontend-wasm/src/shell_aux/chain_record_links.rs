//! Single Rust owner for typed chain-record links. The native command remains
//! responsible for URL construction and validation; never accept arbitrary URLs.
use super::{
    by_id, call0, call1, class_call, closest, console, dataset, document, func, global,
    invoke, present, property, query_all, remove_attr, set, set_attr, truthy, window,
};
use js_sys::{Array, JSON, Object, Reflect};
use std::cell::Cell;
use wasm_bindgen::{JsCast, closure::Closure, prelude::*};
use wasm_bindgen_futures::spawn_local;

const STYLE: &str = "kgw-chain-record-link";
const SNAPSHOT: &str = "__kgwChainLinkOriginalV1";
const GENESIS_EN: &str = "Genesis transaction (source)";
const GENESIS_AR: &str = "معاملة إنشاء العهد";
const SHORT_SEPARATOR: &str = "…";
thread_local! {
    static QUEUED: Cell<bool> = const { Cell::new(false) };
}

fn hex64(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn valid(kind: &str, value: &str) -> bool {
    match kind {
        "transaction" | "block" | "covenant" => hex64(value),
        "address" => value.strip_prefix("kaspa:").is_some_and(|address| {
            (18..=154).contains(&address.len())
                && address
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        }),
        "outpoint" => value.split_once(':').is_some_and(|(hash, index)| {
            hex64(hash)
                && !index.is_empty()
                && index.len() <= 5
                && index.bytes().all(|byte| byte.is_ascii_digit())
                && index.parse::<u16>().is_ok()
        }),
        _ => false,
    }
}

type Record = (String, String);

fn record(kind: &str, value: &str) -> Option<Record> {
    let value = value.trim();
    valid(kind, value).then(|| (kind.to_owned(), value.to_owned()))
}

fn field(node: &JsValue, key: &str) -> String {
    property(node, key).as_string().unwrap_or_default()
}

fn query(node: &JsValue, selector: &str) -> JsValue {
    call1(node, "querySelector", &JsValue::from_str(selector))
}

fn raw_payload() -> JsValue {
    let raw = field(&by_id("kcvLookupRaw"), "textContent");
    if raw.is_empty() || raw.len() > 1_500_000 {
        return JsValue::NULL;
    }
    JSON::parse(&raw).unwrap_or(JsValue::NULL)
}

fn is_genesis(label: &str) -> bool {
    matches!(label.trim(), GENESIS_EN | GENESIS_AR)
}

fn kcv_record(target: &JsValue) -> Option<Record> {
    let tagged = closest(target, "button.kgw-kcv-link[data-kcv-kind][data-kcv-value]");
    if present(&tagged) {
        let data = dataset(&tagged);
        let kind = field(&data, "kcvKind");
        return if matches!(kind.as_str(), "transaction" | "address" | "covenant") {
            record(&kind, &field(&data, "kcvValue"))
        } else {
            None
        };
    }
    if present(&closest(target, "#kcvSearchCompactLabel")) {
        return record(
            &field(&by_id("kcvLookupKind"), "value"),
            &field(&by_id("kcvLookupValue"), "value"),
        );
    }
    let stat = closest(target, "#kcvSummaryGrid .kgw-kcv-stat-value");
    if present(&stat) {
        let label = query(&property(&stat, "parentElement"), ".kgw-kcv-stat-label");
        if is_genesis(&field(&label, "textContent")) {
            return record("transaction", &field(&raw_payload(), "genesis_txid"));
        }
    }
    let output = closest(target, "#kcvOutputsTable tbody tr td:first-child");
    if !present(&output) {
        return None;
    }
    let row = closest(&output, "tr");
    let children = property(&property(&row, "parentElement"), "children");
    if !present(&children) {
        return None;
    }
    let rows = Array::from(&children);
    let index = rows.index_of(&row, 0);
    if index < 0 {
        return None;
    }
    let payload = raw_payload();
    let mut items = property(&payload, "utxos");
    if !present(&items) {
        items = property(&payload, "outputs");
    }
    if !Array::is_array(&items) {
        return None;
    }
    let value = field(&Array::from(&items).get(index as u32), "outpoint");
    if !valid("outpoint", &value) {
        return None;
    }
    let display = field(&output, "textContent");
    let display = display.trim().strip_prefix('#').unwrap_or(display.trim());
    // The identifier is ASCII after validation; these byte slices are safe.
    let short = format!(
        "{}{}{}",
        &value[..14],
        SHORT_SEPARATOR,
        &value[value.len() - 10..]
    );
    (display == value || display == short).then(|| ("outpoint".to_owned(), value))
}

fn record_at(target: &JsValue) -> Option<Record> {
    if present(&closest(target, "#kcv")) {
        return kcv_record(target);
    }
    for (selector, kind) in [
        ("#explorerSelectedTxId", "transaction"),
        (
            "#explorerTransactionsBody tr.kgw-transaction-row td:nth-child(2)",
            "transaction",
        ),
        ("#taTableBody tr td:nth-child(3)", "address"),
        ("#settingsAddressRows tr td:nth-child(2)", "address"),
    ] {
        let cell = closest(target, selector);
        if present(&cell) {
            return record(kind, &field(&cell, "textContent"));
        }
    }
    let tagged = closest(target, "[data-kgw-chain-kind][data-kgw-chain-value]");
    if present(&tagged) {
        let data = dataset(&tagged);
        return record(
            &field(&data, "kgwChainKind"),
            &field(&data, "kgwChainValue"),
        );
    }
    None
}

fn allowed_event(event: &JsValue, keyboard: bool) -> bool {
    if property(event, "isTrusted").as_bool() != Some(true)
        || [
            "defaultPrevented",
            "altKey",
            "metaKey",
            "ctrlKey",
            "shiftKey",
        ]
        .iter()
        .any(|key| truthy(&property(event, key)))
        || truthy(&property(&window(), "__kgwExplorerTransactionEngineBusy"))
        || truthy(&property(&window(), "__kgwExplorerFetchBusy"))
    {
        return false;
    }
    if keyboard {
        field(event, "key") == "Enter" && !truthy(&property(event, "repeat"))
    } else {
        property(event, "button").as_f64() == Some(0.0)
    }
}

fn activate(event: JsValue, keyboard: bool) {
    if !allowed_event(&event, keyboard) {
        return;
    }
    let source = property(&event, "target");
    let target = if keyboard {
        closest(
            &source,
            "#explorerSelectedTxId,#kcvSearchCompactLabel,.kgw-chain-record-link",
        )
    } else {
        closest(&source, "button,td,div,span,strong,a")
    };
    if !present(&target) {
        return;
    }
    let Some((kind, value)) = record_at(&target) else {
        return;
    };
    let _ = call0(&event, "preventDefault");
    let _ = call0(&event, "stopImmediatePropagation");
    let args = Object::new();
    set(args.as_ref(), "kind", &JsValue::from_str(&kind));
    set(args.as_ref(), "value", &JsValue::from_str(&value));
    spawn_local(async move {
        if invoke("kgw_open_chain_record_v1", args.as_ref())
            .await
            .is_err()
        {
            set(
                &target,
                "title",
                &JsValue::from_str("Unable to open external browser"),
            );
            console("warn", "[KGW chain links] browser launch rejected");
        }
    });
}

fn attr(node: &JsValue, name: &str) -> JsValue {
    call1(node, "getAttribute", &JsValue::from_str(name))
}

fn decorate_link(node: &JsValue, title: Option<&str>) {
    if !present(node) {
        return;
    }
    let saved = property(node, SNAPSHOT);
    if let Some(title) = title {
        if !present(&saved) {
            let snapshot = Object::new();
            for key in ["role", "tabindex", "title"] {
                set(snapshot.as_ref(), key, &attr(node, key));
            }
            set(
                snapshot.as_ref(),
                "hadClass",
                &call1(
                    &property(node, "classList"),
                    "contains",
                    &JsValue::from_str(STYLE),
                ),
            );
            set(node, SNAPSHOT, snapshot.as_ref());
        }
        for (key, value) in [("role", "link"), ("tabindex", "0"), ("title", title)] {
            if attr(node, key).as_string().as_deref() != Some(value) {
                set_attr(node, key, value);
            }
        }
        class_call(node, "add", STYLE);
    } else if present(&saved) {
        for key in ["role", "tabindex", "title"] {
            if let Some(value) = property(&saved, key).as_string() {
                set_attr(node, key, &value);
            } else {
                remove_attr(node, key);
            }
        }
        if !truthy(&property(&saved, "hadClass")) {
            class_call(node, "remove", STYLE);
        }
        set(node, SNAPSHOT, &JsValue::UNDEFINED);
    }
}

fn decorate() {
    let selected = by_id("explorerSelectedTxId");
    decorate_link(
        &selected,
        record_at(&selected)
            .is_some()
            .then_some("Open transaction in browser"),
    );
    let compact = by_id("kcvSearchCompactLabel");
    decorate_link(
        &compact,
        record_at(&compact)
            .is_some()
            .then_some("Open record in browser"),
    );
    for cell in query_all("#kcvSummaryGrid .kgw-kcv-stat-value") {
        decorate_link(
            &cell,
            record_at(&cell)
                .is_some()
                .then_some("Open genesis transaction in browser"),
        );
    }
}

fn schedule() {
    if QUEUED.with(|flag| flag.replace(true)) {
        return;
    }
    let callback = Closure::once_into_js(|| {
        QUEUED.set(false);
        decorate();
    });
    if let Some(frame) = func(&window(), "requestAnimationFrame") {
        if frame.call1(&window(), &callback).is_ok() {
            return;
        }
    }
    QUEUED.set(false);
    decorate();
}

#[wasm_bindgen(js_name = chainRecordLinksInstall)]
pub fn install() -> Result<(), JsValue> {
    if truthy(&property(&window(), "__kgwChainRecordLinksRustInstalled")) {
        return Ok(());
    }
    let doc = document();
    let add = func(&doc, "addEventListener")
        .ok_or_else(|| JsValue::from_str("document event API unavailable"))?;
    for (name, keyboard) in [("click", false), ("keydown", true)] {
        let cb = Closure::<dyn FnMut(JsValue)>::new(move |event| activate(event, keyboard));
        add.call3(&doc, &JsValue::from_str(name), cb.as_ref(), &JsValue::TRUE)?;
        cb.forget();
    }
    let input = Closure::<dyn FnMut(JsValue)>::new(|event| {
        let id = field(&property(&event, "target"), "id");
        if matches!(id.as_str(), "kcvLookupValue" | "kcvLookupKind") {
            schedule();
        }
    });
    for name in ["input", "change"] {
        add.call3(
            &doc,
            &JsValue::from_str(name),
            input.as_ref(),
            &JsValue::TRUE,
        )?;
    }
    input.forget();
    let root = by_id("kgwMain");
    if present(&root) {
        if let Ok(ctor) = property(&global(), "MutationObserver").dyn_into::<js_sys::Function>() {
            let cb = Closure::<dyn FnMut(JsValue, JsValue)>::new(|_, _| schedule());
            let args = Array::new();
            args.push(cb.as_ref());
            let observer = Reflect::construct(&ctor, &args)?;
            let options = Object::new();
            for key in ["childList", "subtree", "characterData"] {
                set(options.as_ref(), key, &JsValue::TRUE);
            }
            let attributes = Array::new();
            attributes.push(&JsValue::from_str("value"));
            set(options.as_ref(), "attributeFilter", attributes.as_ref());
            set(options.as_ref(), "attributes", &JsValue::TRUE);
            func(&observer, "observe")
                .ok_or_else(|| JsValue::from_str("MutationObserver.observe unavailable"))?
                .call2(&observer, &root, options.as_ref())?;
            cb.forget();
            set(&window(), "__kgwChainRecordLinksObserver", &observer);
        }
    }
    set(
        &window(),
        "__kgwChainRecordLinksRustInstalled",
        &JsValue::TRUE,
    );
    decorate();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn typed_record_identifiers_are_bounded_and_mainnet_only() {
        let id = "a".repeat(64);
        for kind in ["transaction", "block", "covenant"] {
            assert!(valid(kind, &id));
            assert!(!valid(kind, "https://example.org"));
        }
        assert!(valid("outpoint", &format!("{id}:65535")));
        assert!(!valid("outpoint", &format!("{id}:65536")));
        assert!(!valid("outpoint", &format!("{id}:1:2")));
        assert!(valid("address", &format!("kaspa:{}", "q".repeat(18))));
        assert!(!valid("address", &format!("kaspatest:{}", "q".repeat(18))));
        assert!(!valid("address", "kaspa:../../x"));
        assert!(!valid("unknown", &id));
    }
}
