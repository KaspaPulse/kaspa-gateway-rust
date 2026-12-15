//! One manual action reconstructs a source-reconciled output archive.
//! Rust/WASM owns all UI state. No recurring task; sequential bounded Tauri
//! calls stop on cancellation, edit, privacy revocation, or a network error.
use super::{bind_click, display, element, get, invoke, put, read_value, ui_text};
use js_sys::{Array, Function, JSON, Object};
use std::cell::{Cell, RefCell};
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use wasm_bindgen_futures::spawn_local;

const OUTPUT_PAGE: usize = 50;
struct UiState {
    id: String,
    busy: bool,
    complete: bool,
    offset: usize,
    total: usize,
    filter: String,
}
thread_local! {
    static STATE: RefCell<Option<UiState>> = const {RefCell::new(None)};
    static STOP:Cell<bool> = const {Cell::new(false)};
}
fn show(id: &str, visible: bool) {
    put(&element(id), "hidden", &JsValue::from_bool(!visible));
}
fn disabled(id: &str, value: bool) {
    put(&element(id), "disabled", &JsValue::from_bool(value));
}
fn number(value: &JsValue, name: &str) -> usize {
    get(value, name)
        .as_f64()
        .filter(|n| n.is_finite() && *n >= 0.0)
        .map(|n| n as usize)
        .unwrap_or(0)
}
fn current_id() -> Option<String> {
    STATE.with(|s| s.borrow().as_ref().map(|v| v.id.clone()))
}
fn owns_view(id: &str) -> bool {
    current_id().as_deref() == Some(id) && read_value("kcvLookupValue").trim() == id
}
fn args_for(id: &str, consent: bool) -> JsValue {
    let args = Object::new();
    let request = Object::new();
    put(request.as_ref(), "covenant_id", &JsValue::from_str(id));
    put(
        request.as_ref(),
        "use_public_indexer",
        &JsValue::from_bool(consent),
    );
    put(args.as_ref(), "request", request.as_ref());
    args.into()
}
fn query_state(id: &str) -> JsValue {
    args_for(id, false)
}
fn consent_on() -> bool {
    get(&element("kcvUsePublicIndexer"), "checked").as_bool() == Some(true)
}
pub(super) fn reset() {
    STOP.with(|stop| stop.set(true));
    STATE.with(|s| *s.borrow_mut() = None);
    show("kcvArchiveControls", false);
    show("kcvArchiveStop", false);
    show("kcvArchivePager", false);
    show("kcvArchiveFilter", false);
    display("kcvArchiveProgress", "");
    display("kcvArchivePageInfo", "");
    disabled("kcvArchiveStart", false);
}
fn finish_busy() {
    STATE.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut() {
            st.busy = false;
        }
    });
    show("kcvArchiveStop", false);
    disabled("kcvArchiveStart", false);
}
fn stop_archive() {
    STOP.with(|stop| stop.set(true));
    display(
        "kcvArchiveProgress",
        ui_text(
            "Stopping after the current bounded request; checkpoint is retained.",
            "جارٍ الإيقاف بعد الطلب الحالي؛ ستبقى نقطة الاستئناف محفوظة.",
        ),
    );
}
fn error_hint(raw: &str) -> &'static str {
    if raw.contains("SOURCE_RATE_LIMITED") {
        return ui_text(
            "The public source is limiting requests. Resume manually later; progress is saved.",
            "المصدر يحدّ عدد الطلبات؛ يمكنك الاستئناف يدويًا لاحقًا دون فقد التقدم.",
        );
    }
    if raw.contains("SOURCE_MOVED") {
        return ui_text(
            "Covenant changed during replay. Snapshot was not marked complete.",
            "تغيّرت حالة العهد أثناء إعادة البناء؛ لم يُعتمد السجل على أنه مكتمل.",
        );
    }
    if raw.contains("CHECKSUM") || raw.contains("CACHE_CORRUPT") {
        return ui_text(
            "Saved cache integrity check failed; no data was trusted.",
            "فشل فحص سلامة النسخة المحفوظة؛ لم تُعتمد بياناتها.",
        );
    }
    if raw.contains("MISMATCH")
        || raw.contains("DIVERGENCE")
        || raw.contains("DOUBLE_SPEND")
        || raw.contains("OUTPOINT_NOT_SEEN")
    {
        return ui_text(
            "Reconstructed output history did not reconcile with its source; no full-history claim was made.",
            "لم تتطابق إعادة البناء مع بيانات المصدر؛ لم يُعلن اكتمال التاريخ.",
        );
    }
    if raw.contains("SOURCE") || raw.contains("HTTP") {
        return ui_text(
            "History source unavailable or inconsistent. Resume from the saved checkpoint.",
            "مصدر السجل غير متاح أو غير متسق؛ استأنف من آخر نقطة محفوظة.",
        );
    }
    ui_text(
        "Full-history operation halted without replacing the existing snapshot.",
        "توقفت عملية استعادة التاريخ دون استبدال اللقطة السابقة.",
    )
}
fn update_progress(value: &JsValue) {
    let n = number(value, "processed_events");
    let total = number(value, "indexed_events");
    let outputs = number(value, "reconstructed_outputs");
    let expected = number(value, "expected_outputs");
    let state = get(value, "state").as_string().unwrap_or_default();
    if state == "SOURCE_RECONCILED" {
        let daa = get(value, "snapshot_last_activity_daa")
            .as_f64()
            .filter(|n| n.is_finite() && *n >= 0.0)
            .map(|n| format!(" · DAA {}", n as u64))
            .unwrap_or_default();
        display(
            "kcvArchiveProgress",
            &format!(
                "{} {outputs}/{expected}{daa} · {}",
                ui_text(
                    "Saved indexer snapshot, not live",
                    "لقطة فهرس محفوظة، ليست بيانات لحظية"
                ),
                ui_text("Not independent consensus proof", "ليس إثباتًا مستقلًا للإجماع"),
            ),
        );
        display(
            "kcvCoverageWarning",
            ui_text(
                "Full historical output list rebuilt from source transactions. It is source-reconciled, not an independent proof of covenant safety.",
                "أُعيد بناء سجل المخرجات التاريخي كاملًا من معاملات المصدر، مع مطابقة الإجماليات؛ وليس إثباتًا مستقلًا لأمان العهد.",
            ),
        );
        STATE.with(|s| {
            if let Some(st) = s.borrow_mut().as_mut() {
                st.complete = true;
            }
        });
    } else {
        display(
            "kcvArchiveProgress",
            &format!(
                "{} {n}/{total} · {} {outputs}/{expected}",
                ui_text("Transactions checked", "المعاملات المفحوصة"),
                ui_text("outputs", "مخرجات"),
            ),
        );
    }
}
fn after_status(id: String, value: JsValue) {
    if !owns_view(&id) {
        return;
    }
    let state = get(&value, "state").as_string().unwrap_or_default();
    if state == "SOURCE_RECONCILED" {
        update_progress(&value);
        spawn_local(load_page(id));
    } else if state == "IN_PROGRESS" {
        update_progress(&value);
        show("kcvArchiveStart", true);
    } else {
        display(
            "kcvArchiveProgress",
            ui_text(
                "↻ Rebuild all output history (manual, locally cached)",
                "↻ إعادة بناء سجل المخرجات كاملًا (يدويًا وبذاكرة محلية)",
            ),
        );
    }
}
pub(super) fn after_lookup(result: &JsValue) {
    reset();
    if get(result, "kind").as_string().as_deref() != Some("covenant") {
        return;
    }
    let status = get(result, "status").as_string().unwrap_or_default();
    if !matches!(
        status.as_str(),
        "FOUND_EXTERNAL_INDEX_DATA" | "FOUND_LOCAL_ARCHIVE"
    ) {
        return;
    }
    let payload = get(result, "payload");
    if status != "FOUND_LOCAL_ARCHIVE" && get(&payload, "utxos_truncated").as_bool() != Some(true) {
        return;
    }
    let id = get(result, "query").as_string().unwrap_or_default();
    if id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return;
    }
    STATE.with(|s| {
        *s.borrow_mut() = Some(UiState {
            id: id.clone(),
            busy: false,
            complete: false,
            offset: 0,
            total: 0,
            filter: "all".into(),
        })
    });
    STOP.with(|stop| stop.set(false));
    show("kcvArchiveControls", true);
    disabled("kcvArchiveStart", false);
    display(
        "kcvArchiveProgress",
        ui_text(
            "↻ Rebuild full historical outputs when needed.",
            "↻ استعد سجل المخرجات التاريخي كاملًا عند الحاجة.",
        ),
    );
    spawn_local(async move {
        if let Ok(result) = invoke("kgw_kcv_archive_status_v1", &query_state(&id)).await {
            after_status(id, result);
        }
    });
}

async fn load_page(id: String) {
    if !owns_view(&id) {
        return;
    }
    let (offset, filter) = STATE
        .with(|state| {
            state
                .borrow()
                .as_ref()
                .map(|s| (s.offset, s.filter.clone()))
        })
        .unwrap_or((0, "all".to_owned()));
    let args = Object::new();
    let request = Object::new();
    put(request.as_ref(), "covenant_id", &JsValue::from_str(&id));
    put(
        request.as_ref(),
        "offset",
        &JsValue::from_f64(offset as f64),
    );
    put(request.as_ref(), "filter", &JsValue::from_str(&filter));
    put(args.as_ref(), "request", request.as_ref());
    match invoke("kgw_kcv_archive_page_v1", args.as_ref()).await {
        Ok(data) => {
            if !owns_view(&id) {
                return;
            }
            // A later page/filter change owns the visible table, not this reply.
            let still_current = STATE.with(|slot| {
                slot.borrow()
                    .as_ref()
                    .is_some_and(|s| s.offset == offset && s.filter == filter)
            });
            if !still_current {
                return;
            }
            let state = get(&data, "state").as_string().unwrap_or_default();
            if state != "SOURCE_RECONCILED" {
                display(
                    "kcvArchiveProgress",
                    ui_text(
                        "Rebuilt history is not yet reconciled with the source.",
                        "سجل المخرجات المعاد بناؤه لم يطابق المصدر بعد.",
                    ),
                );
                return;
            }
            let result_id = get(&data, "covenant_id").as_string().unwrap_or_default();
            let returned_offset = number(&data, "offset");
            if result_id != id || returned_offset != offset {
                display(
                    "kcvArchiveProgress",
                    ui_text(
                        "Mismatched output history page rejected.",
                        "رُفضت صفحة مخرجات لعدم مطابقة المعرّف.",
                    ),
                );
                return;
            }
            let rows = get(&data, "rows");
            if !Array::is_array(&rows) {
                return;
            }
            let page = Array::from(&rows);
            if page.length() as usize > OUTPUT_PAGE {
                return;
            }
            let total = number(&data, "total");
            if offset > total || page.length() as usize > total.saturating_sub(offset) {
                return;
            }
            STATE.with(|slot| {
                if let Some(s) = slot.borrow_mut().as_mut() {
                    s.complete = true;
                    s.total = total;
                }
            });
            super::relation_ui::render_output_page(&page.iter().collect::<Vec<_>>());
            let start = if total == 0 { 0 } else { offset + 1 };
            let end = offset + page.length() as usize;
            display(
                "kcvArchivePageInfo",
                &format!(
                    "{} {start}–{end} / {total} · {}",
                    ui_text("Historical outputs", "المخرجات التاريخية"),
                    ui_text("source-reconciled", "مطابقة لبيانات المصدر"),
                ),
            );
            // The legacy pager must never claim this is a 500-row index snapshot.
            show("kcvOutputPager", false);
            show("kcvArchivePager", true);
            show("kcvArchiveFilter", true);
            disabled("kcvArchivePrev", offset == 0);
            disabled("kcvArchiveNext", end >= total);
            // Copy is scoped to the displayed page, never silently a complete archive.
            if let Ok(text) = JSON::stringify(&rows) {
                display("kcvLookupOutputs", &text.as_string().unwrap_or_default());
            }
        }
        Err(_error) => {
            if owns_view(&id) {
                display(
                    "kcvArchiveProgress",
                    ui_text(
                        "Unable to read the local history page. Saved archive was not modified.",
                        "تعذرت قراءة صفحة السجل المحلي؛ لم تُغيّر النسخة المحفوظة.",
                    ),
                );
            }
        }
    }
}
fn browse(direction: i32) {
    let info = STATE.with(|slot| {
        let mut state = slot.borrow_mut();
        let s = state.as_mut()?;
        if !s.complete || s.busy {
            return None;
        }
        let next = if direction < 0 {
            s.offset.saturating_sub(OUTPUT_PAGE)
        } else {
            s.offset.saturating_add(OUTPUT_PAGE)
        };
        if next >= s.total && direction > 0 {
            return None;
        }
        if next == s.offset {
            return None;
        }
        s.offset = next;
        Some(s.id.clone())
    });
    if let Some(id) = info {
        spawn_local(load_page(id));
    }
}
fn prev() {
    browse(-1);
}
fn next() {
    browse(1);
}
fn start_archive() {
    if !consent_on() {
        display(
            "kcvArchiveProgress",
            ui_text(
                "Enable external covenant search in ⚙ to rebuild this archive.",
                "فعّل البحث الخارجي عن العهود من ⚙ لإعادة بناء السجل.",
            ),
        );
        return;
    }
    let Some(id) = current_id() else {
        return;
    };
    if !owns_view(&id) {
        return;
    }
    let admitted = STATE.with(|slot| {
        let mut state = slot.borrow_mut();
        let Some(s) = state.as_mut() else {
            return false;
        };
        if s.busy || s.complete {
            return false;
        }
        s.busy = true;
        true
    });
    if !admitted {
        return;
    }
    STOP.with(|stop| stop.set(false));
    show("kcvArchiveStop", true);
    disabled("kcvArchiveStart", true);
    // The user clicked once. Each await has explicit bounded network and
    // cancellable UI ownership; a stopped action retains the last checkpoint.
    spawn_local(async move {
        loop {
            if STOP.with(|stop| stop.get()) || !owns_view(&id) || !consent_on() {
                break;
            }
            match invoke("kgw_kcv_archive_advance_v1", &args_for(&id, true)).await {
                Ok(progress) => {
                    if STOP.with(|stop| stop.get()) || !owns_view(&id) {
                        break;
                    }
                    update_progress(&progress);
                    if get(&progress, "state").as_string().as_deref() == Some("SOURCE_RECONCILED") {
                        break;
                    }
                    if number(&progress, "processed_events") >= number(&progress, "indexed_events")
                    {
                        break;
                    }
                }
                Err(error) => {
                    if owns_view(&id) {
                        let raw = super::readable(&error);
                        display("kcvArchiveProgress", error_hint(&raw));
                    }
                    break;
                }
            }
        }
        if owns_view(&id) {
            finish_busy();
            let is_complete = STATE.with(|slot| slot.borrow().as_ref().is_some_and(|s| s.complete));
            if is_complete {
                load_page(id).await;
            }
        }
    });
}
fn apply_filter() {
    let Some(id) = current_id() else {
        return;
    };
    let selected = read_value("kcvArchiveFilter");
    if !matches!(selected.as_str(), "all" | "live" | "spent") {
        return;
    }
    STATE.with(|slot| {
        if let Some(s) = slot.borrow_mut().as_mut() {
            s.offset = 0;
            s.filter = selected;
        }
    });
    spawn_local(load_page(id));
}
pub(super) fn bind() {
    bind_click("kcvArchiveStart", start_archive);
    bind_click("kcvArchiveStop", stop_archive);
    bind_click("kcvArchivePrev", prev);
    bind_click("kcvArchiveNext", next);
    let select = element("kcvArchiveFilter");
    let dataset = get(&select, "dataset");
    if get(&dataset, "kcvArchiveBound").as_string().as_deref() == Some("true") {
        return;
    }
    let closure = Closure::<dyn FnMut(JsValue)>::new(move |_| apply_filter());
    if let Ok(add) = get(&select, "addEventListener").dyn_into::<Function>()
        && add
            .call2(
                &select,
                &JsValue::from_str("change"),
                closure.as_ref().unchecked_ref(),
            )
            .is_ok()
    {
        put(&dataset, "kcvArchiveBound", &JsValue::from_str("true"));
        closure.forget();
    }
}
#[cfg(test)]
mod tests {
    use super::OUTPUT_PAGE;
    #[test]
    fn historical_output_page_is_bounded() {
        assert_eq!(OUTPUT_PAGE, 50);
    }
}
