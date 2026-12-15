//! Explicit, bounded KCV pagination. Never fetch in the background.
use super::{
    bind_click, display, element, get, invoke, put, read_value, readable, set_busy, ui_text,
};
use js_sys::{Array, Object};
use std::cell::RefCell;
use wasm_bindgen::JsValue;
use wasm_bindgen_futures::spawn_local;

const PAGE_SIZE: usize = 50;

struct Pager {
    id: String,
    event_pages: Vec<Vec<JsValue>>,
    output_pages: Vec<Vec<JsValue>>,
    event_index: usize,
    output_index: usize,
    event_total: u64,
    output_total: u64,
    events_more_at_source: bool,
    events_busy: bool,
    source_preview: bool,
    local_archive: bool,
    fallback: bool,
    output_busy: bool,
}

thread_local! { static PAGER: RefCell<Option<Pager>> = const { RefCell::new(None) }; }

fn enabled(id: &str, value: bool) {
    put(&element(id), "disabled", &JsValue::from_bool(!value));
}
fn visible(id: &str, value: bool) {
    put(&element(id), "hidden", &JsValue::from_bool(!value));
}
fn chunks(value: &JsValue) -> Vec<Vec<JsValue>> {
    if !Array::is_array(value) {
        return Vec::new();
    }
    Array::from(value)
        .iter()
        .collect::<Vec<_>>()
        .chunks(PAGE_SIZE)
        .map(|chunk| chunk.to_vec())
        .collect()
}
fn number(value: &JsValue, key: &str) -> u64 {
    get(value, key)
        .as_f64()
        .filter(|n| n.is_finite() && *n >= 0.0)
        .map(|n| n as u64)
        .unwrap_or(0)
}
fn last_seq(page: &[JsValue]) -> Option<u64> {
    page.last()
        .and_then(|event| get(event, "seq").as_f64())
        .filter(|value| value.is_finite() && *value >= 0.0)
        .map(|value| value as u64)
}
/// A compact source snapshot may contain genesis plus *latest* events.
/// Such a discontinuous sample must never be presented as historical page 1.
fn chronological_from_genesis(seqs: &[u64]) -> bool {
    seqs.iter().enumerate().all(|(i, seq)| *seq == i as u64)
}
fn snapshot_is_preview(value: &JsValue, truncated: bool) -> bool {
    if !truncated || !Array::is_array(value) {
        return false;
    }
    let events = Array::from(value);
    let mut seqs = Vec::new();
    for event in events.iter() {
        let Some(seq) = get(&event, "seq")
            .as_f64()
            .filter(|n| n.is_finite() && *n >= 0.0 && n.fract() == 0.0)
        else {
            return true;
        }; // Non-numeric sequence is never a canonical chronological page.
        seqs.push(seq as u64);
    }
    !chronological_from_genesis(&seqs)
}

pub(super) fn reset() {
    PAGER.with(|s| *s.borrow_mut() = None);
    visible("kcvEventPager", false);
    visible("kcvOutputPager", false);
    display("kcvEventPageStatus", "");
    display("kcvOutputPageStatus", "");
}
pub(super) fn after_lookup(result: &JsValue) {
    reset();
    let kind = get(result, "kind").as_string().unwrap_or_default();
    let status = get(result, "status").as_string().unwrap_or_default();
    if kind != "covenant"
        || !matches!(
            status.as_str(),
            "FOUND_EXTERNAL_INDEX_DATA" | "FOUND_LOCAL_ARCHIVE" | "FOUND_PARTIAL_FALLBACK"
        )
    {
        return;
    }
    let id = get(result, "query").as_string().unwrap_or_default();
    if id.len() != 64 {
        return;
    }
    let payload = get(result, "payload");
    let snapshot_events = get(&payload, "events");
    let mut event_pages = chunks(&snapshot_events);
    let output_pages = chunks(&get(&payload, "utxos"));
    let events_more = get(&payload, "events_truncated").as_bool() == Some(true);
    let fallback = status == "FOUND_PARTIAL_FALLBACK";
    // KaspaCom actions are not Kascov events and do not use sequence cursors.
    let source_preview = !fallback && snapshot_is_preview(&snapshot_events, events_more);
    let local_archive = status == "FOUND_LOCAL_ARCHIVE";
    let event_total =
        number(&payload, "event_count").max(event_pages.iter().map(|p| p.len() as u64).sum());
    let output_total =
        number(&payload, "utxo_count").max(output_pages.iter().map(|p| p.len() as u64).sum());
    if source_preview {
        // Display only the first 50 source-preview events. A separate explicit
        // click fetches chronological history starting with seq=0, not seq=2389.
        event_pages.truncate(1);
    }
    PAGER.with(|cell| {
        *cell.borrow_mut() = Some(Pager {
            id,
            event_pages,
            output_pages,
            event_index: 0,
            output_index: 0,
            event_total,
            output_total,
            events_more_at_source: events_more,
            events_busy: false,
            source_preview,
            local_archive,
            fallback,
            output_busy: false,
        })
    });
    refresh_event_page();
    refresh_output_page();
}
fn refresh_event_page() {
    PAGER.with(|cell| {
        let state = cell.borrow();
        let Some(p) = state.as_ref() else {
            return;
        };
        let current = p.event_pages.get(p.event_index);
        let loaded = p.event_pages.iter().map(Vec::len).sum::<usize>();
        visible(
            "kcvEventPager",
            p.event_total > PAGE_SIZE as u64 || p.event_pages.len() > 1,
        );
        if let Some(rows) = current {
            super::relation_ui::render_event_page(rows, "covenant");
        }
        if p.fallback {
            let start = p.event_index * PAGE_SIZE + 1;
            let end = start + current.map_or(0, Vec::len).saturating_sub(1);
            display(
                "kcvEventPageInfo",
                &format!(
                    "{} {start}–{end} / {} · {}",
                    ui_text("Indexed actions", "إجراءات مفهرسة"),
                    p.event_total,
                    ui_text("not full covenant history", "ليست تاريخ العهد الكامل")
                ),
            );
        } else if p.source_preview {
            display(
                "kcvEventPageInfo",
                ui_text(
                    "Source preview (genesis + recent events) · › opens chronological history from event 0",
                    "معاينة المصدر (الإنشاء + أحداث حديثة) · › يفتح التاريخ المتسلسل من الحدث 0"
                ),
            );
        } else {
            let start = p.event_index * PAGE_SIZE + 1;
            let end = start + current.map_or(0, Vec::len).saturating_sub(1);
            display(
                "kcvEventPageInfo",
                &format!(
                    "{} {start}–{end} / {} · {} {}",
                    ui_text("Events", "الأحداث"),
                    p.event_total,
                    loaded,
                    ui_text("cached", "محملة")
                ),
            );
        }
        enabled("kcvEventsPrev", p.event_index > 0 && !p.events_busy);
        enabled(
            "kcvEventsNext",
            !p.events_busy && (p.event_index + 1 < p.event_pages.len() || p.events_more_at_source),
        );
    });
}
fn refresh_output_page() {
    PAGER.with(|cell| {
        let state = cell.borrow();
        let Some(p) = state.as_ref() else {
            return;
        };
        let current = p.output_pages.get(p.output_index);
        visible("kcvOutputPager", p.output_total > PAGE_SIZE as u64);
        if let Some(rows) = current {
            super::relation_ui::render_output_page(rows);
        }
        if let Some(current) = current {
            let start = p.output_index * PAGE_SIZE + 1;
            let end = start + current.len().saturating_sub(1);
            let returned = p.output_pages.iter().map(Vec::len).sum::<usize>();
            if p.fallback {
                display(
                    "kcvOutputPageInfo",
                    &format!(
                        "{} {start}–{end} / {} · {}",
                        ui_text("Active indexed outputs", "المخرجات النشطة المفهرسة"),
                        p.output_total,
                        ui_text("not all historical outputs", "ليست جميع المخرجات التاريخية"),
                    ),
                );
            } else {
                display(
                    "kcvOutputPageInfo",
                    &format!(
                        "{} {start}–{end} / {returned} {} · {} {}",
                        ui_text("Outputs", "المخرجات"),
                        ui_text("returned", "أعادها المصدر"),
                        p.output_total,
                        ui_text(
                            "total reported; remaining records unavailable here",
                            "إجمالًا بحسب المصدر؛ بقية السجلات غير متاحة هنا"
                        )
                    ),
                );
            }
        }
        enabled("kcvOutputsPrev", p.output_index > 0 && !p.output_busy);
        enabled(
            "kcvOutputsNext",
            !p.output_busy
                && (p.output_index + 1 < p.output_pages.len()
                    || (p.fallback
                        && (p.output_pages.iter().map(Vec::len).sum::<usize>() as u64)
                            < p.output_total)),
        );
    });
}
fn event_previous() {
    PAGER.with(|cell| {
        let mut state = cell.borrow_mut();
        if let Some(p) = state.as_mut() {
            if p.event_index > 0 && !p.events_busy {
                p.event_index -= 1;
            }
        }
    });
    refresh_event_page();
}
fn event_next() {
    let mut fetch: Option<(String, Option<u64>)> = None;
    PAGER.with(|cell| {
        let mut state = cell.borrow_mut();
        let Some(p) = state.as_mut() else {
            return;
        };
        if p.events_busy {
            return;
        }
        if p.source_preview {
            p.events_busy = true;
            fetch = Some((p.id.clone(), None)); // Start with seq 0 via provider's public cursor endpoint.
        } else if p.event_index + 1 < p.event_pages.len() {
            p.event_index += 1;
        } else if p.fallback {
            let loaded = p.event_pages.iter().map(Vec::len).sum::<usize>() as u64;
            if loaded < p.event_total {
                p.events_busy = true;
                fetch = Some((p.id.clone(), None));
            }
        } else if p.events_more_at_source {
            if let Some(seq) = p.event_pages.last().and_then(|page| last_seq(page)) {
                p.events_busy = true;
                fetch = Some((p.id.clone(), Some(seq)));
            }
        }
    });
    refresh_event_page();
    let Some((id, after)) = fetch else {
        return;
    };
    let (local_archive, fallback, loaded, total) = PAGER.with(|cell| {
        let state = cell.borrow();
        let p = state
            .as_ref()
            .expect("active pager before bounded event fetch");
        (
            p.local_archive,
            p.fallback,
            p.event_pages.iter().map(Vec::len).sum::<usize>(),
            p.event_total,
        )
    });
    if !local_archive && get(&element("kcvUsePublicIndexer"), "checked").as_bool() != Some(true) {
        PAGER.with(|cell| {
            if let Some(p) = cell.borrow_mut().as_mut() {
                p.events_busy = false;
            }
        });
        display(
            "kcvEventPageStatus",
            ui_text(
                "Enable external search in ⚙ to load the next page.",
                "فعّل البحث الخارجي من ⚙ لجلب الصفحة التالية.",
            ),
        );
        refresh_event_page();
        return;
    }
    display(
        "kcvEventPageStatus",
        ui_text("Loading next events…", "جارٍ جلب الأحداث التالية…"),
    );
    set_busy("kcvEventsNext", true);
    if fallback {
        if loaded == 0 || loaded % PAGE_SIZE != 0 {
            PAGER.with(|cell| {
                if let Some(p) = cell.borrow_mut().as_mut() {
                    p.events_busy = false;
                }
            });
            display(
                "kcvEventPageStatus",
                ui_text(
                    "Index page boundary changed; search again. No data merged.",
                    "تغيّرت حدود صفحة المصدر؛ أعد البحث. لم تُدمج بيانات.",
                ),
            );
            refresh_event_page();
            return;
        }
        let args = Object::new();
        let req = Object::new();
        put(req.as_ref(), "covenant_id", &JsValue::from_str(&id));
        put(req.as_ref(), "category", &JsValue::from_str("actions"));
        put(req.as_ref(), "offset", &JsValue::from_f64(loaded as f64));
        put(
            req.as_ref(),
            "expected_total",
            &JsValue::from_f64(total as f64),
        );
        put(req.as_ref(), "use_public_indexer", &JsValue::TRUE);
        put(args.as_ref(), "request", req.as_ref());
        spawn_local(async move {
            let response = invoke("kgw_kcv_fallback_page_v1", args.as_ref()).await;
            let consent = get(&element("kcvUsePublicIndexer"), "checked").as_bool() == Some(true);
            let same_query = read_value("kcvLookupValue")
                .trim()
                .eq_ignore_ascii_case(&id);
            let mut accepted = false;
            if consent && same_query {
                if let Ok(page) = &response {
                    let source_ok = get(page, "provider_id").as_string().as_deref()
                        == Some("KaspaCom")
                        && get(page, "category").as_string().as_deref() == Some("actions")
                        && get(page, "covenant_id")
                            .as_string()
                            .is_some_and(|v| v == id)
                        && get(page, "offset").as_f64() == Some(loaded as f64)
                        && get(page, "total").as_f64() == Some(total as f64);
                    let entries = chunks(&get(page, "entries"))
                        .into_iter()
                        .flatten()
                        .collect::<Vec<_>>();
                    if source_ok && !entries.is_empty() && entries.len() <= PAGE_SIZE {
                        PAGER.with(|cell| {
                            let mut st = cell.borrow_mut();
                            if let Some(p) = st.as_mut() {
                                if p.fallback
                                    && p.id == id
                                    && p.events_busy
                                    && p.event_pages.iter().map(Vec::len).sum::<usize>() == loaded
                                {
                                    p.event_pages.push(entries);
                                    p.event_index += 1;
                                    p.events_more_at_source =
                                        (p.event_pages.iter().map(Vec::len).sum::<usize>() as u64)
                                            < p.event_total;
                                    accepted = true;
                                }
                            }
                        });
                    }
                }
            }
            PAGER.with(|cell| {
                if let Some(p) = cell.borrow_mut().as_mut() {
                    if p.id == id {
                        p.events_busy = false;
                    }
                }
            });
            display(
                "kcvEventPageStatus",
                if accepted {
                    ""
                } else {
                    ui_text(
                        "KaspaCom page unavailable or changed; no records merged.",
                        "تعذّر جلب صفحة KaspaCom أو تغيّرت؛ لم تُدمج سجلات.",
                    )
                },
            );
            refresh_event_page();
        });
        return;
    }
    let args = Object::new();
    let request = Object::new();
    put(request.as_ref(), "covenant_id", &JsValue::from_str(&id));
    put(
        request.as_ref(),
        "after_seq",
        &after.map_or(JsValue::NULL, |seq| JsValue::from_f64(seq as f64)),
    );
    put(
        request.as_ref(),
        "use_public_indexer",
        &JsValue::from_bool(!local_archive),
    );
    put(args.as_ref(), "request", request.as_ref());
    spawn_local(async move {
        let response = invoke("kgw_kcv_events_page_v1", args.as_ref()).await;
        // No stale response may change another search's table.
        if !read_value("kcvLookupValue")
            .trim()
            .eq_ignore_ascii_case(&id)
            || (!local_archive
                && get(&element("kcvUsePublicIndexer"), "checked").as_bool() != Some(true))
        {
            PAGER.with(|cell| {
                if let Some(p) = cell.borrow_mut().as_mut() {
                    if p.id == id {
                        p.events_busy = false;
                    }
                }
            });
            refresh_event_page();
            return;
        }
        match response {
            Ok(value) => {
                let response_id = get(&value, "covenant_id").as_string().unwrap_or_default();
                let rows = chunks(&get(&value, "events"));
                let new_events = rows.into_iter().flatten().collect::<Vec<_>>();
                let newer = new_events
                    .first()
                    .and_then(|item| get(item, "seq").as_f64())
                    .is_some_and(|n| n == after.map_or(0, |seq| seq.saturating_add(1)) as f64);
                let complete = get(&value, "next_after_seq").is_null()
                    || get(&value, "next_after_seq").is_undefined();
                let mut accepted = false;
                PAGER.with(|cell| {
                    let mut state = cell.borrow_mut();
                    if let Some(p) = state.as_mut() {
                        if p.id == id
                            && p.events_busy
                            && response_id == id
                            && newer
                            && !new_events.is_empty()
                            && new_events.len() <= PAGE_SIZE
                        {
                            if p.source_preview {
                                p.event_pages.clear(); // Discard the nonchronological snapshot.
                                p.event_pages.push(new_events);
                                p.event_index = 0;
                                p.source_preview = false;
                            } else {
                                p.event_pages.push(new_events);
                                p.event_index += 1;
                            }
                            p.events_more_at_source = !complete;
                            accepted = true;
                        }
                        p.events_busy = false;
                    }
                });
                display(
                    "kcvEventPageStatus",
                    if accepted {
                        ""
                    } else {
                        ui_text(
                            "Inconsistent event page rejected; no data was merged.",
                            "رُفضت الصفحة لعدم اتساقها؛ لم تُدمج بيانات.",
                        )
                    },
                );
            }
            Err(err) => {
                PAGER.with(|cell| {
                    if let Some(p) = cell.borrow_mut().as_mut() {
                        p.events_busy = false;
                    }
                });
                let message =
                    super::lookup_error_message(&readable(&err), "covenant", "covenant", true);
                display("kcvEventPageStatus", message);
            }
        }
        refresh_event_page();
    });
}
fn output_previous() {
    PAGER.with(|cell| {
        if let Some(p) = cell.borrow_mut().as_mut() {
            if p.output_index > 0 {
                p.output_index -= 1;
            }
        }
    });
    refresh_output_page();
}
fn output_next() {
    let mut fetch: Option<(String, usize, u64)> = None;
    PAGER.with(|cell| {
        let mut state = cell.borrow_mut();
        let Some(p) = state.as_mut() else { return };
        if p.output_busy {
            return;
        }
        if p.output_index + 1 < p.output_pages.len() {
            p.output_index += 1;
        } else if p.fallback {
            let loaded = p.output_pages.iter().map(Vec::len).sum::<usize>();
            if (loaded as u64) < p.output_total {
                p.output_busy = true;
                fetch = Some((p.id.clone(), loaded, p.output_total));
            }
        }
    });
    refresh_output_page();
    let Some((id, loaded, total)) = fetch else {
        return;
    };
    if get(&element("kcvUsePublicIndexer"), "checked").as_bool() != Some(true) {
        PAGER.with(|cell| {
            if let Some(p) = cell.borrow_mut().as_mut() {
                p.output_busy = false;
            }
        });
        display(
            "kcvOutputPageStatus",
            ui_text(
                "Enable external search in ⚙ to load the next KaspaCom page.",
                "فعّل البحث الخارجي من ⚙ لجلب صفحة KaspaCom التالية.",
            ),
        );
        refresh_output_page();
        return;
    }
    if loaded == 0 || loaded % PAGE_SIZE != 0 {
        PAGER.with(|cell| {
            if let Some(p) = cell.borrow_mut().as_mut() {
                p.output_busy = false;
            }
        });
        display(
            "kcvOutputPageStatus",
            ui_text(
                "Index page boundary changed; search again.",
                "تغيّرت حدود الصفحة؛ أعد البحث.",
            ),
        );
        refresh_output_page();
        return;
    }
    display(
        "kcvOutputPageStatus",
        ui_text(
            "Loading next indexed outputs…",
            "جارٍ جلب المخرجات المفهرسة التالية…",
        ),
    );
    let args = Object::new();
    let req = Object::new();
    put(req.as_ref(), "covenant_id", &JsValue::from_str(&id));
    put(req.as_ref(), "category", &JsValue::from_str("utxos"));
    put(req.as_ref(), "offset", &JsValue::from_f64(loaded as f64));
    put(
        req.as_ref(),
        "expected_total",
        &JsValue::from_f64(total as f64),
    );
    put(req.as_ref(), "use_public_indexer", &JsValue::TRUE);
    put(args.as_ref(), "request", req.as_ref());
    spawn_local(async move {
        let response = invoke("kgw_kcv_fallback_page_v1", args.as_ref()).await;
        let consent = get(&element("kcvUsePublicIndexer"), "checked").as_bool() == Some(true);
        let same_query = read_value("kcvLookupValue")
            .trim()
            .eq_ignore_ascii_case(&id);
        let mut accepted = false;
        if consent && same_query {
            if let Ok(page) = &response {
                let good = get(page, "provider_id").as_string().as_deref() == Some("KaspaCom")
                    && get(page, "category").as_string().as_deref() == Some("utxos")
                    && get(page, "covenant_id")
                        .as_string()
                        .is_some_and(|v| v == id)
                    && get(page, "offset").as_f64() == Some(loaded as f64)
                    && get(page, "total").as_f64() == Some(total as f64);
                let entries = chunks(&get(page, "entries"))
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>();
                if good && !entries.is_empty() && entries.len() <= PAGE_SIZE {
                    let existing: std::collections::HashSet<String> = PAGER.with(|cell| {
                        cell.borrow()
                            .as_ref()
                            .filter(|p| p.fallback && p.id == id)
                            .map(|p| {
                                p.output_pages
                                    .iter()
                                    .flatten()
                                    .filter_map(|row| get(row, "outpoint").as_string())
                                    .collect()
                            })
                            .unwrap_or_default()
                    });
                    let mut page_keys = std::collections::HashSet::new();
                    let unique = entries.iter().all(|row| {
                        get(row, "outpoint")
                            .as_string()
                            .is_some_and(|key| !existing.contains(&key) && page_keys.insert(key))
                    });
                    if unique {
                        PAGER.with(|cell| {
                            let mut st = cell.borrow_mut();
                            if let Some(p) = st.as_mut() {
                                if p.fallback
                                    && p.id == id
                                    && p.output_busy
                                    && p.output_pages.iter().map(Vec::len).sum::<usize>() == loaded
                                {
                                    p.output_pages.push(entries);
                                    p.output_index += 1;
                                    accepted = true;
                                }
                            }
                        });
                    }
                }
            }
        }
        PAGER.with(|cell| {
            if let Some(p) = cell.borrow_mut().as_mut() {
                if p.id == id {
                    p.output_busy = false;
                }
            }
        });
        display(
            "kcvOutputPageStatus",
            if accepted {
                ""
            } else {
                ui_text(
                    "KaspaCom page unavailable, duplicate or changed; no data merged.",
                    "تعذّرت صفحة KaspaCom أو تكررت أو تغيّرت؛ لم تُدمج بيانات.",
                )
            },
        );
        refresh_output_page();
    });
}
pub(super) fn bind() {
    bind_click("kcvEventsPrev", event_previous);
    bind_click("kcvEventsNext", event_next);
    bind_click("kcvOutputsPrev", output_previous);
    bind_click("kcvOutputsNext", output_next);
}
#[cfg(test)]
mod tests {
    use super::{PAGE_SIZE, chronological_from_genesis};
    #[test]
    fn pages_remain_bounded() {
        assert_eq!(PAGE_SIZE, 50);
    }
    #[test]
    fn genesis_plus_recent_events_is_not_chronological_history() {
        assert!(chronological_from_genesis(&[0, 1, 2, 3]));
        assert!(chronological_from_genesis(&[]));
        assert!(!chronological_from_genesis(&[0, 1891, 1892, 1893]));
        assert!(!chronological_from_genesis(&[2, 3, 4]));
        assert!(!chronological_from_genesis(&[0, 1, 1, 2]));
    }
}
