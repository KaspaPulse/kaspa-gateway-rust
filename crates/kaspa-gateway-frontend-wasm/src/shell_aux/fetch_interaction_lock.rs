//! Application-wide interaction overlay. Native disabled/aria/style state is
//! owned by the individual panels, not by this temporary overlay.
use super::{
    by_id, call0, call1, call2, closest, document, func, global, present, property, query_all,
    remove_attr, set, set_attr, text, window,
};
use js_sys::{Array, Map, Object, Reflect, Set};
use std::cell::{Cell, RefCell};
use wasm_bindgen::{JsCast, closure::Closure, prelude::*};

const ALLOWED: &str =
    ".kgw-tab-button[data-tab=\"log\"], .kgw-tab-button[data-tab=\"explorer\"], #explorerCancel";
const CANDIDATES: &str = "button,input,select,textarea,a[href],[role=\"button\"],[role=\"tab\"],[tabindex],[data-kgw-page-action],[data-kgw-day-list-action]";
const MARKER: &str = "data-kgw-fetch-lock-owned";
thread_local! {
    static ENGINE_BUSY: Cell<bool> = const { Cell::new(false) };
    static LOCKED: Cell<bool> = const { Cell::new(false) };
    static QUEUED: Cell<bool> = const { Cell::new(false) };
    static APPLYING: Cell<bool> = const { Cell::new(false) };
    static INSTALLED: Cell<bool> = const { Cell::new(false) };
    static OWNED: Map = Map::new();
    static OBSERVER: RefCell<Option<JsValue>> = const { RefCell::new(None) };
}

pub(super) fn engine_busy() -> bool {
    ENGINE_BUSY.with(Cell::get)
}

fn attr(node: &JsValue, name: &str) -> JsValue {
    call1(node, "getAttribute", &JsValue::from_str(name))
}

fn has_attr(node: &JsValue, name: &str) -> bool {
    call1(node, "hasAttribute", &JsValue::from_str(name)).as_bool() == Some(true)
}

fn permitted(node: &JsValue) -> bool {
    present(&closest(node, ALLOWED))
}

fn eligible(node: &JsValue) -> bool {
    present(node)
        && !permitted(node)
        && !present(&call1(node, "querySelector", &JsValue::from_str(ALLOWED)))
}

fn restore(node: &JsValue, saved: &JsValue) {
    // Do not change disabled, aria-disabled, tabindex, pointer events, or
    // cursor: a panel may have changed its own state during the operation.
    if property(saved, "hadInert").as_bool() == Some(false) {
        remove_attr(node, "inert");
    }
    if let Some(marker) = property(saved, "marker").as_string() {
        set_attr(node, MARKER, &marker);
    } else {
        remove_attr(node, MARKER);
    }
}

fn owned_map() -> Map {
    OWNED.with(Clone::clone)
}

fn map_keys(map: &Map) -> Array {
    Array::from(&call0(map.as_ref(), "keys"))
}

fn reconcile() {
    if !LOCKED.with(Cell::get) || APPLYING.with(|flag| flag.replace(true)) {
        return;
    }
    let map = owned_map();
    let current = Set::new(&JsValue::UNDEFINED);
    for node in query_all(CANDIDATES) {
        if !eligible(&node) {
            continue;
        }
        current.add(&node);
        if !map.has(&node) {
            let saved = Object::new();
            set(
                saved.as_ref(),
                "hadInert",
                &JsValue::from_bool(has_attr(&node, "inert")),
            );
            set(saved.as_ref(), "marker", &attr(&node, MARKER));
            map.set(&node, saved.as_ref());
        }
        if !has_attr(&node, "inert") {
            set_attr(&node, "inert", "");
        }
        if attr(&node, MARKER).as_string().as_deref() != Some("true") {
            set_attr(&node, MARKER, "true");
        }
    }
    // Restore nodes removed or repurposed during a render, then release our
    // strong reference. A detached node may be mounted again after unlock.
    for node in map_keys(&map).iter() {
        if !current.has(&node) {
            restore(&node, &map.get(&node));
            map.delete(&node);
        }
    }
    let focus = property(&document(), "activeElement");
    let body = property(&document(), "body");
    if present(&focus) && !Object::is(&focus, &body) && !permitted(&focus) {
        let _ = call0(&focus, "blur");
    }
    APPLYING.set(false);
}

fn queue_reconcile() {
    if !LOCKED.with(Cell::get) || QUEUED.with(|flag| flag.replace(true)) {
        return;
    }
    let callback = Closure::once_into_js(|| {
        QUEUED.set(false);
        reconcile();
    });
    if let Some(queue) = func(&window(), "queueMicrotask") {
        if queue.call1(&window(), &callback).is_ok() {
            return;
        }
    }
    QUEUED.set(false);
    reconcile();
}

fn observe() {
    let observer = OBSERVER.with(|slot| slot.borrow().clone());
    if let Some(observer) = observer {
        let options = Object::new();
        for key in ["childList", "subtree", "attributes"] {
            set(options.as_ref(), key, &JsValue::TRUE);
        }
        let attrs = Array::new();
        for name in [
            "inert",
            MARKER,
            "class",
            "id",
            "data-tab",
            "tabindex",
            "role",
            "href",
            "data-kgw-page-action",
            "data-kgw-day-list-action",
        ] {
            attrs.push(&JsValue::from_str(name));
        }
        set(options.as_ref(), "attributeFilter", attrs.as_ref());
        let _ = call2(
            &observer,
            "observe",
            &property(&document(), "documentElement"),
            options.as_ref(),
        );
    }
}

fn apply(next: bool) {
    if next {
        if !LOCKED.with(|flag| flag.replace(true)) {
            set_attr(
                &property(&document(), "documentElement"),
                "data-kgw-fetch-lock",
                "active",
            );
            observe();
        }
        reconcile();
    } else if !engine_busy() && LOCKED.with(|flag| flag.replace(false)) {
        if let Some(observer) = OBSERVER.with(|slot| slot.borrow().clone()) {
            let _ = call0(&observer, "disconnect");
        }
        let map = owned_map();
        for node in map_keys(&map).iter() {
            restore(&node, &map.get(&node));
        }
        map.clear();
        remove_attr(
            &property(&document(), "documentElement"),
            "data-kgw-fetch-lock",
        );
    }
}

pub(super) fn compatibility_busy(busy: bool) -> bool {
    let effective = busy || engine_busy();
    apply(effective);
    effective
}

fn actual_busy() -> bool {
    engine_busy()
        || LOCKED.with(Cell::get)
        || property(&window(), "__kgwExplorerTransactionEngineBusy").as_bool() == Some(true)
        || text(&property(
            &property(&by_id("explorer"), "dataset"),
            "kgwFetchBusy",
        )) == "true"
}

fn block(event: JsValue) {
    if !actual_busy() || permitted(&property(&event, "target")) {
        return;
    }
    // Tab retains its native focus traversal so Cancel stays reachable by
    // keyboard. All application listeners for the blocked event are stopped.
    if text(&property(&event, "key")) != "Tab" {
        let _ = call0(&event, "preventDefault");
    }
    let _ = call0(&event, "stopImmediatePropagation");
    let _ = call0(&event, "stopPropagation");
}

#[wasm_bindgen(js_name = fetchInteractionLockSetEngineBusy)]
pub fn set_engine_busy(busy: bool) {
    ENGINE_BUSY.set(busy);
    set(
        &window(),
        "__kgwExplorerTransactionEngineBusy",
        &JsValue::from_bool(busy),
    );
    apply(busy);
    if !busy {
        set(&window(), "__kgwExplorerFetchBusy", &JsValue::FALSE);
        super::set_progress_visible(false, "Ready");
        if let Ok(ctor) = property(&global(), "Event").dyn_into::<js_sys::Function>() {
            let args = Array::new();
            args.push(&JsValue::from_str("kgw:explorer-fetch-owner-settled"));
            if let Ok(event) = Reflect::construct(&ctor, &args) {
                let _ = call1(&window(), "dispatchEvent", &event);
            }
        }
    }
}

#[wasm_bindgen(js_name = fetchInteractionLockInstall)]
pub fn install() -> Result<(), JsValue> {
    if INSTALLED.with(Cell::get) {
        return Ok(());
    }
    let doc = document();
    let add = func(&doc, "addEventListener")
        .ok_or_else(|| JsValue::from_str("document event API unavailable"))?;
    let cb = Closure::<dyn FnMut(JsValue)>::new(block);
    let options = Object::new();
    set(options.as_ref(), "capture", &JsValue::TRUE);
    set(options.as_ref(), "passive", &JsValue::FALSE);
    for name in [
        "pointerdown",
        "mousedown",
        "click",
        "dblclick",
        "touchstart",
        "keydown",
        "keyup",
        "input",
        "change",
        "submit",
    ] {
        add.call3(
            &doc,
            &JsValue::from_str(name),
            cb.as_ref(),
            options.as_ref(),
        )?;
    }
    cb.forget();
    let legacy = Closure::<dyn FnMut(JsValue)>::new(|event| {
        if let Some(busy) = property(&property(&event, "detail"), "busy").as_bool() {
            compatibility_busy(busy);
        }
    });
    let win = window();
    let _ = call2(
        &win,
        "addEventListener",
        &JsValue::from_str("kgw:explorer-fetch-busy"),
        legacy.as_ref(),
    );
    legacy.forget();
    if let Ok(ctor) = property(&global(), "MutationObserver").dyn_into::<js_sys::Function>() {
        let cb = Closure::<dyn FnMut(JsValue, JsValue)>::new(|_, _| queue_reconcile());
        let args = Array::new();
        args.push(cb.as_ref());
        if let Ok(observer) = Reflect::construct(&ctor, &args) {
            OBSERVER.with(|slot| *slot.borrow_mut() = Some(observer));
            cb.forget();
        }
    }
    INSTALLED.set(true);
    if property(&win, "__kgwExplorerTransactionEngineBusy").as_bool() == Some(true) {
        set_engine_busy(true);
    } else if property(&win, "__kgwExplorerFetchBusy").as_bool() == Some(true) {
        apply(true);
    }
    Ok(())
}
