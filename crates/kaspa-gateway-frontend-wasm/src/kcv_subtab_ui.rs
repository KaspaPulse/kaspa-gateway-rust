//! Accessible owner-approved secondary KCV tabs. UI-only; no API calls or claim inference.
use js_sys::Function;
use wasm_bindgen::{JsCast, JsValue, closure::Closure};

use super::{bind_click, element, get, put};

const CATEGORIES: [&str; 4] = ["Outputs", "Covenants", "Verification", "Technical"];

fn set_hidden(id: &str, hidden: bool) {
    let node = element(id);
    if !node.is_null() {
        put(&node, "hidden", &JsValue::from_bool(hidden));
    }
}

fn attr(id: &str, key: &str, value: &str) {
    let target = element(id);
    if let Ok(f) = get(&target, "setAttribute").dyn_into::<Function>() {
        let _ = f.call2(&target, &JsValue::from_str(key), &JsValue::from_str(value));
    }
}

fn is_available(name: &str) -> bool {
    name == "Verification"
        || (CATEGORIES.contains(&name)
            && get(&element(&format!("kcvInnerTab{name}")), "hidden").as_bool() == Some(false))
}

pub(super) fn show(name: &str) {
    if !is_available(name) {
        return;
    }
    for candidate in CATEGORIES {
        let active = candidate == name;
        let tab = format!("kcvInnerTab{candidate}");
        let panel = format!("kcvInnerPanel{candidate}");
        set_hidden(&panel, !active);
        put(
            &element(&tab),
            "className",
            &JsValue::from_str(if active { "active" } else { "" }),
        );
        attr(&tab, "aria-selected", if active { "true" } else { "false" });
        attr(&tab, "tabindex", if active { "0" } else { "-1" });
    }
    put(
        &element("kcvRelatedViewport"),
        "scrollTop",
        &JsValue::from_f64(0.0),
    );
}

pub(super) fn reset() {
    set_hidden("kcvInnerTabOutputs", true);
    set_hidden("kcvInnerTabCovenants", true);
    set_hidden("kcvInnerTabTechnical", true);
    set_hidden("kcvInnerTabVerification", false);
    show("Verification");
}

pub(super) fn set_available(outputs: bool, covenants: bool, technical: bool) {
    set_hidden("kcvInnerTabOutputs", !outputs);
    set_hidden("kcvInnerTabCovenants", !covenants);
    set_hidden("kcvInnerTabTechnical", !technical);
    set_hidden("kcvInnerTabVerification", false);
    // Source data first; proof form remains available even with no data.
    if outputs {
        show("Outputs");
    } else if covenants {
        show("Covenants");
    } else {
        show("Verification");
    }
}

fn select_outputs() {
    show("Outputs");
}
fn select_covenants() {
    show("Covenants");
}
fn select_verification() {
    show("Verification");
}
fn select_technical() {
    show("Technical");
}

fn on_key(event: JsValue, current: &'static str) {
    let key = get(&event, "key").as_string().unwrap_or_default();
    let rtl = get(
        &get(&get(&js_sys::global(), "window"), "document"),
        "documentElement",
    );
    let arabic = get(&rtl, "lang").as_string().as_deref() == Some("ar");
    let direction = match key.as_str() {
        "ArrowRight" => {
            if arabic {
                -1
            } else {
                1
            }
        }
        "ArrowLeft" => {
            if arabic {
                1
            } else {
                -1
            }
        }
        "Home" => -100,
        "End" => 100,
        _ => return,
    };
    let visible: Vec<&str> = CATEGORIES
        .into_iter()
        .filter(|name| is_available(name))
        .collect();
    if visible.is_empty() {
        return;
    }
    let current_index = visible
        .iter()
        .position(|name| *name == current)
        .unwrap_or(0);
    let next = match direction {
        -100 => 0,
        100 => visible.len() - 1,
        -1 => (current_index + visible.len() - 1) % visible.len(),
        _ => (current_index + 1) % visible.len(),
    };
    let target = visible[next];
    if let Ok(f) = get(&event, "preventDefault").dyn_into::<Function>() {
        let _ = f.call0(&event);
    }
    show(target);
    let tab = element(&format!("kcvInnerTab{target}"));
    if let Ok(f) = get(&tab, "focus").dyn_into::<Function>() {
        let _ = f.call0(&tab);
    }
}

pub(super) fn bind() {
    for (name, handler) in [
        ("Outputs", select_outputs as fn()),
        ("Covenants", select_covenants as fn()),
        ("Verification", select_verification as fn()),
        ("Technical", select_technical as fn()),
    ] {
        let id = format!("kcvInnerTab{name}");
        bind_click(&id, handler);
        let tab = element(&id);
        let data = get(&tab, "dataset");
        if get(&data, "kcvKeysBound").as_string().as_deref() == Some("true") {
            continue;
        }
        let closure = Closure::<dyn FnMut(JsValue)>::new(move |event| on_key(event, name));
        if let Ok(f) = get(&tab, "addEventListener").dyn_into::<Function>()
            && f.call2(
                &tab,
                &JsValue::from_str("keydown"),
                closure.as_ref().unchecked_ref(),
            )
            .is_ok()
        {
            put(&data, "kcvKeysBound", &JsValue::from_str("true"));
            closure.forget();
        }
    }
    reset();
}

#[cfg(test)]
mod tests {
    use super::CATEGORIES;

    #[test]
    fn verification_remains_a_stable_always_available_category() {
        assert_eq!(CATEGORIES.len(), 4);
        assert!(CATEGORIES.contains(&"Verification"));
    }
}
