//! KCV relationship presentation only. The existing Tauri lookup/claim verification
//! remains authoritative and unchanged. All displayed links require explicit source
//! fields and user clicks. No HTML injection, hidden API calls, or lineage inference.
use js_sys::{Array, Function};
use wasm_bindgen::{JsCast, JsValue, closure::Closure};

use super::{element, get, navigate_to, put};

fn text(target: &JsValue, value: &str) {
    put(target, "textContent", &JsValue::from_str(value));
}
fn create(tag: &str) -> JsValue {
    let doc = get(&get(&js_sys::global(), "window"), "document");
    get(&doc, "createElement")
        .dyn_into::<Function>()
        .ok()
        .and_then(|f| f.call1(&doc, &JsValue::from_str(tag)).ok())
        .unwrap_or(JsValue::NULL)
}
fn append(parent: &JsValue, child: &JsValue) {
    if let Ok(f) = get(parent, "appendChild").dyn_into::<Function>() {
        let _ = f.call1(parent, child);
    }
}
fn attr(target: &JsValue, name: &str, value: &str) {
    if let Ok(f) = get(target, "setAttribute").dyn_into::<Function>() {
        let _ = f.call2(target, &JsValue::from_str(name), &JsValue::from_str(value));
    }
}
fn field(object: &JsValue, names: &[&str]) -> Option<String> {
    names.iter().find_map(|name| {
        let value = get(object, name);
        if let Some(text) = value.as_string() {
            return (!text.is_empty()).then_some(text);
        }
        value.as_f64().map(|number| number.to_string())
    })
}
fn hex64(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}
fn address(value: &str) -> bool {
    (value.starts_with("kaspa:")
        || value.starts_with("kaspatest:")
        || value.starts_with("kaspadev:"))
        && value.len() <= 256
        && value.is_ascii()
        && !value.bytes().any(|b| b.is_ascii_whitespace())
}
fn rows(value: &JsValue, possible_keys: &[&str]) -> Option<Vec<JsValue>> {
    if Array::is_array(value) {
        return Some(Array::from(value).iter().take(50).collect());
    }
    for key in possible_keys {
        let candidate = get(value, key);
        if Array::is_array(&candidate) {
            return Some(Array::from(&candidate).iter().take(50).collect());
        }
    }
    None
}
fn cell(row: &JsValue, value: &str) {
    let td = create("td");
    text(&td, value);
    if value.chars().count() > 30 {
        attr(&td, "title", value);
    }
    append(row, &td);
}
fn linked(row: &JsValue, label: &str, kind: &str, value: &str) {
    let td = create("td");
    let valid = match kind {
        "address" => address(value),
        "transaction" | "covenant" => hex64(value),
        "outputs" => true,
        _ => false,
    };
    if valid {
        let button = create("button");
        put(&button, "className", &JsValue::from_str("kgw-kcv-link"));
        attr(&button, "type", "button");
        attr(&button, "data-kcv-kind", kind);
        attr(&button, "data-kcv-value", value);
        attr(&button, "title", value);
        attr(&button, "aria-label", &format!("Explore {kind}: {value}"));
        text(&button, label);
        append(&td, &button);
    } else {
        text(
            &td,
            if value.is_empty() {
                "Not supplied"
            } else {
                label
            },
        );
    }
    append(row, &td);
}
fn short(value: &str) -> String {
    if value.chars().count() > 30 {
        format!(
            "{}…{}",
            value.chars().take(14).collect::<String>(),
            value
                .chars()
                .rev()
                .take(10)
                .collect::<String>()
                .chars()
                .rev()
                .collect::<String>()
        )
    } else {
        value.to_owned()
    }
}
fn table(target: &str, headers: &[&str]) -> JsValue {
    let holder = element(target);
    text(&holder, "");
    let table = create("table");
    put(&table, "className", &JsValue::from_str("kgw-kcv-table"));
    let head = create("thead");
    let tr = create("tr");
    for label in headers {
        let th = create("th");
        text(&th, label);
        append(&tr, &th);
    }
    append(&head, &tr);
    append(&table, &head);
    let tbody = create("tbody");
    append(&table, &tbody);
    append(&holder, &table);
    tbody
}
fn empty(target: &str, message: &str) {
    let holder = element(target);
    text(&holder, "");
    let box_node = create("div");
    put(&box_node, "className", &JsValue::from_str("kgw-kcv-empty"));
    text(&box_node, message);
    append(&holder, &box_node);
}
fn stat(holder: &JsValue, label: &str, value: &str) {
    let card = create("div");
    put(&card, "className", &JsValue::from_str("kgw-kcv-stat"));
    let title = create("div");
    put(
        &title,
        "className",
        &JsValue::from_str("kgw-kcv-stat-label"),
    );
    text(&title, label);
    append(&card, &title);
    let body = create("div");
    put(&body, "className", &JsValue::from_str("kgw-kcv-stat-value"));
    text(&body, value);
    append(&card, &body);
    append(holder, &card);
}
pub(super) fn clear_results() {
    for id in [
        "kcvSummaryGrid",
        "kcvTransactionsTable",
        "kcvOutputsTable",
        "kcvCovenantLinks",
    ] {
        text(&element(id), "");
    }
}
pub(super) fn render(result: &JsValue) {
    clear_results();
    let kind = field(result, &["kind"]).unwrap_or_default();
    let payload = get(result, "payload");
    let txs = if kind == "transaction" {
        Some(vec![payload.clone()])
    } else if kind == "covenant" {
        rows(&payload, &["events"])
    } else {
        rows(
            &get(&payload, "transactions"),
            &["transactions", "items", "results", "data"],
        )
    };
    let outputs = rows(&payload, &["outputs", "utxos"]).or_else(|| {
        rows(
            &get(&payload, "outputs"),
            &["outputs", "items", "results", "data"],
        )
    });
    let covenants = rows(
        &get(&payload, "results"),
        &["results", "items", "covenants"],
    );
    // Only explicit valid covenant IDs supplied by the selected data source are linked.
    // A source-reported ID is NOT consensus/lineage verification.
    let mut source_refs: Vec<(String, String)> = Vec::new();
    if let Some(items) = &covenants {
        for item in items.iter().take(50) {
            if let Some(id) = field(item, &["covenant_id", "covenantId"]) {
                if hex64(&id) && !source_refs.iter().any(|(_, existing)| existing == &id) {
                    source_refs.push(("Third-party index record (unverified)".into(), id));
                }
            }
        }
    }
    if let Some(items) = &outputs {
        for (position, item) in items.iter().take(50).enumerate() {
            if let Some(id) = field(item, &["covenant_id", "covenantId"]) {
                if hex64(&id) && !source_refs.iter().any(|(_, existing)| existing == &id) {
                    let output = field(item, &["index", "output_index", "outputIndex"])
                        .unwrap_or_else(|| position.to_string());
                    source_refs.push((format!("Source output #{output} (unverified)"), id));
                }
            }
        }
    }
    let has_outputs = outputs.as_ref().is_some_and(|items| !items.is_empty());
    let has_covenants = !source_refs.is_empty();
    let has_technical = !payload.is_undefined() && !payload.is_null();
    let overview = element("kcvSummaryGrid");
    let ar = super::ui_lang_ar();
    stat(
        &overview,
        if ar {
            "نوع البحث"
        } else {
            "Search type"
        },
        match kind.as_str() {
            "address" => {
                if ar {
                    "عنوان كاسبا"
                } else {
                    "Kaspa address"
                }
            }
            "transaction" => {
                if ar {
                    "معاملة"
                } else {
                    "Transaction"
                }
            }
            "covenant" => {
                if ar {
                    "عهد"
                } else {
                    "Covenant"
                }
            }
            _ => {
                if ar {
                    "غير معروف"
                } else {
                    "Unknown"
                }
            }
        },
    );
    stat(
        &overview,
        if ar {
            "التحقق المستقل"
        } else {
            "Independent verification"
        },
        if ar {
            "غير مثبت"
        } else {
            "Not established"
        },
    );
    if let Some(source) = field(result, &["source"]) {
        stat(
            &overview,
            if ar {
                "مصدر البيانات"
            } else {
                "Data source"
            },
            &source,
        );
    }
    if let Some(name) = field(&payload, &["name"]) {
        stat(
            &overview,
            if ar {
                "اسم العهد (من الفهرس)"
            } else {
                "Covenant name (indexer)"
            },
            &name,
        );
    }
    if let Some(state) = field(&payload, &["status"]) {
        stat(
            &overview,
            if ar {
                "الحالة حسب المصدر"
            } else {
                "Source-reported state"
            },
            &state,
        );
    }
    if let Some(count) = field(&payload, &["event_count"]) {
        stat(
            &overview,
            if ar {
                "عدد الأحداث حسب المصدر"
            } else {
                "Source-reported events"
            },
            &count,
        );
    }
    let events_truncated = get(&payload, "events_truncated").as_bool() == Some(true);
    let utxos_truncated = get(&payload, "utxos_truncated").as_bool() == Some(true);
    let returned_events = rows(&payload, &["events"]).map_or(0, |v| v.len());
    let returned_utxos = rows(&payload, &["utxos"]).map_or(0, |v| v.len());
    let total_events = field(&payload, &["event_count"]).unwrap_or_default();
    let total_outputs = field(&payload, &["utxo_count"]).unwrap_or_default();
    let partial = events_truncated || utxos_truncated;
    let warning = if partial {
        if ar {
            format!(
                "بيانات جزئية من المصدر: {returned_events}/{total_events} حدثًا و{returned_utxos}/{total_outputs} مخرجًا؛ نعرض 50 بكل صفحة. بقية المخرجات غير متاحة من هذا المسار."
            )
        } else {
            format!(
                "Partial source snapshot: {returned_events}/{total_events} events, {returned_utxos}/{total_outputs} outputs. Displaying 50 per page; remaining outputs have no supported pagination endpoint."
            )
        }
    } else {
        String::new()
    };
    text(&element("kcvCoverageWarning"), &warning);
    put(
        &element("kcvCoverageWarning"),
        "hidden",
        &JsValue::from_bool(!partial),
    );
    let lineage = get(&payload, "lineage_complete");
    if let Some(is_complete) = lineage.as_bool() {
        stat(
            &overview,
            if ar {
                "اكتمال السجل بحسب الفهرس"
            } else {
                "Indexer history coverage"
            },
            if is_complete {
                if ar {
                    "يدّعي الفهرس اكتمال النسب؛ لا يثبت اكتمال البيانات المحمّلة"
                } else {
                    "Indexer claims lineage complete; not full loaded data"
                }
            } else if ar {
                "السجل غير مكتمل"
            } else {
                "History is incomplete"
            },
        );
    }
    if let Some(count) = field(&payload, &["live_utxos"]) {
        stat(
            &overview,
            if ar {
                "مخرجات حية (بحسب الفهرس)"
            } else {
                "Live UTXOs (indexer claim)"
            },
            &count,
        );
    }
    if let Some(daa) = field(&payload, &["genesis_daa"]) {
        stat(
            &overview,
            if ar {
                "DAA الإنشاء (المصدر)"
            } else {
                "Genesis DAA (source)"
            },
            &daa,
        );
    }
    if let Some(daa) = field(&payload, &["last_activity_daa"]) {
        stat(
            &overview,
            if ar {
                "DAA آخر نشاط (المصدر)"
            } else {
                "Last activity DAA (source)"
            },
            &daa,
        );
    }
    if let Some(genesis) = field(&payload, &["genesis_txid"]) {
        stat(
            &overview,
            if ar {
                "معاملة إنشاء العهد"
            } else {
                "Genesis transaction (source)"
            },
            &short(&genesis),
        );
    }
    stat(
        &overview,
        if ar {
            "المعاملات/الأحداث الظاهرة في الصفحة"
        } else {
            "Transactions / events shown this page"
        },
        &txs.as_ref()
            .map(|a| a.len().to_string())
            .unwrap_or_else(|| "Not supplied".into()),
    );
    stat(
        &overview,
        if ar {
            "المخرجات الظاهرة في الصفحة"
        } else {
            "Outputs shown this page"
        },
        &outputs
            .as_ref()
            .map(|a| a.len().to_string())
            .unwrap_or_else(|| "Not supplied".into()),
    );
    if let Some(balance) = field(&payload, &["balance"]) {
        stat(
            &overview,
            if ar {
                "بيانات الرصيد من المصدر"
            } else {
                "Balance reported by source"
            },
            &balance,
        );
    }
    if let Some(items) = txs {
        render_event_page(&items, &kind);
    } else {
        empty(
            "kcvTransactionsTable",
            if ar {
                "لا توجد معاملات أو أحداث ضمن هذه الاستجابة المحدودة."
            } else {
                "No transactions or events in this limited response."
            },
        );
    }
    if let Some(items) = outputs {
        render_output_page(&items);
    } else {
        empty(
            "kcvOutputsTable",
            if ar {
                "لم يُرجع المصدر مخرجات. غيابها لا يثبت وجود رصيد غير مصروف."
            } else {
                "No outputs were returned. Missing outputs do not prove unspent funds."
            },
        );
    }
    if has_covenants {
        let body = table(
            "kcvCovenantLinks",
            &["Source record", "Explicit covenant ID"],
        );
        for (description, covenant) in source_refs.iter().take(50) {
            let row = create("tr");
            cell(&row, description);
            linked(&row, &short(covenant), "covenant", covenant);
            append(&body, &row);
        }
    } else {
        empty(
            "kcvCovenantLinks",
            "No explicit covenant relationships in this source response.",
        );
    }
    super::subtab_ui::set_available(has_outputs, has_covenants, has_technical);
}

pub(super) fn render_event_page(items: &[JsValue], kind: &str) {
    let ar = super::ui_lang_ar();
    let body = table(
        "kcvTransactionsTable",
        if ar {
            &["المعاملة", "النوع أو الحدث", "الروابط"]
        } else {
            &["Transaction", "Event / type", "Explore"]
        },
    );
    for item in items.iter().take(50) {
        let row = create("tr");
        let txid = field(
            item,
            &["transaction_id", "transactionId", "txid", "id", "hash"],
        )
        .unwrap_or_default();
        linked(&row, &short(&txid), "transaction", &txid);
        cell(
            &row,
            &field(item, &["kind", "subnetwork_id", "subnetworkId", "type"]).unwrap_or_else(|| {
                if ar {
                    "معاملة من المصدر".into()
                } else {
                    "Source transaction".into()
                }
            }),
        );
        let nested = rows(&get(item, "outputs"), &["outputs"])
            .map(|v| !v.is_empty())
            .unwrap_or(false);
        if kind == "transaction" && nested {
            linked(&row, "View outputs", "outputs", "");
        } else {
            cell(
                &row,
                if hex64(&txid) {
                    if ar {
                        "افتح المعاملة"
                    } else {
                        "Open transaction"
                    }
                } else if ar {
                    "المعرّف غير متاح"
                } else {
                    "ID unavailable"
                },
            );
        }
        append(&body, &row);
    }
}

pub(super) fn render_output_page(items: &[JsValue]) {
    let ar = super::ui_lang_ar();
    let body = table(
        "kcvOutputsTable",
        if ar {
            &[
                "المخرج",
                "القيمة (سومبي)",
                "الحالة (المصدر)",
                "العنوان",
                "العهد",
            ]
        } else {
            &[
                "Output",
                "Value (sompi)",
                "Source state",
                "Address",
                "Covenant",
            ]
        },
    );
    for (pos, item) in items.iter().take(50).enumerate() {
        let row = create("tr");
        let index = field(item, &["index", "output_index", "outputIndex"])
            .or_else(|| field(item, &["outpoint"]).map(|s| short(&s)))
            .unwrap_or_else(|| pos.to_string());
        cell(&row, &format!("#{index}"));
        cell(
            &row,
            &field(item, &["amount", "value"]).unwrap_or_else(|| "Not supplied".into()),
        );
        let live = get(item, "live").as_bool();
        cell(
            &row,
            match live {
                Some(true) => {
                    if ar {
                        "غير مصروف (بحسب الفهرس)"
                    } else {
                        "Unspent (indexer)"
                    }
                }
                Some(false) => {
                    if ar {
                        "مصروف (بحسب الفهرس)"
                    } else {
                        "Spent (indexer)"
                    }
                }
                None => {
                    if ar {
                        "غير معلوم"
                    } else {
                        "Unknown"
                    }
                }
            },
        );
        let addr = field(
            item,
            &[
                "script_public_key_address",
                "scriptPublicKeyAddress",
                "address",
                "owner_address",
            ],
        )
        .unwrap_or_default();
        linked(&row, &short(&addr), "address", &addr);
        let covenant = field(item, &["covenant_id", "covenantId"]).unwrap_or_default();
        linked(&row, &short(&covenant), "covenant", &covenant);
        append(&body, &row);
    }
}

fn delegated_click(event: JsValue) {
    let target = get(&event, "target");
    let dataset = get(&target, "dataset");
    let kind = get(&dataset, "kcvKind").as_string().unwrap_or_default();
    let value = get(&dataset, "kcvValue").as_string().unwrap_or_default();
    if kind == "outputs"
        || (matches!(kind.as_str(), "address" | "transaction" | "covenant") && !value.is_empty())
    {
        navigate_to(&kind, &value);
    }
}
pub(super) fn bind_table_navigation() {
    for id in [
        "kcvSummaryGrid",
        "kcvTransactionsTable",
        "kcvOutputsTable",
        "kcvCovenantLinks",
    ] {
        let container = element(id);
        if container.is_null() {
            continue;
        }
        let dataset = get(&container, "dataset");
        if get(&dataset, "kcvLinksBound").as_string().as_deref() == Some("true") {
            continue;
        }
        let closure = Closure::<dyn FnMut(JsValue)>::new(delegated_click);
        if let Ok(f) = get(&container, "addEventListener").dyn_into::<Function>()
            && f.call2(
                &container,
                &JsValue::from_str("click"),
                closure.as_ref().unchecked_ref(),
            )
            .is_ok()
        {
            put(&dataset, "kcvLinksBound", &JsValue::from_str("true"));
            closure.forget();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn relationships_are_not_guessed_from_arbitrary_text() {
        assert!(hex64(&"a".repeat(64)));
        assert!(!hex64(&"a".repeat(63)));
        assert!(address("kaspa:qtest"));
        assert!(!address("https://example.com"));
        assert!(!address("kaspa:a b"));
    }
}
