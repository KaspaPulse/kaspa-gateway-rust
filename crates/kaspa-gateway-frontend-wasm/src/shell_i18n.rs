use js_sys::{Array, Date, Function, Object, Promise, Reflect, Set};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use wasm_bindgen::{JsCast, closure::Closure, prelude::*};
use wasm_bindgen_futures::{JsFuture, future_to_promise, spawn_local};

const STORAGE_KEY: &str = "kgw.shell.language.v73";
const LANGUAGES: [&str; 12] = [
    "en", "ar", "de", "es", "fr", "hi", "id", "ja", "ko", "ru", "tr", "zh-CN",
];
const TRANSLATABLE: &str = concat!(
    "button,a,label,span,strong,legend,th,td,option,h1,h2,h3,h4,p,small,div,",
    "[title],[placeholder],[aria-label],[data-i18n],[data-i18n-title],",
    "[data-i18n-placeholder],[data-i18n-aria-label]"
);
const ATTRIBUTES: [(&str, &str); 3] = [
    ("title", "i18nTitle"),
    ("placeholder", "i18nPlaceholder"),
    ("aria-label", "i18nAriaLabel"),
];

#[derive(Clone)]
struct PreparedLocale {
    lang: String,
    dict: JsValue,
    reverse: Rc<HashMap<String, String>>,
}

#[derive(Default)]
struct RuntimeState {
    previous: Option<PreparedLocale>,
    observer: Option<JsValue>,
    pending: Option<DirtyNodes>,
    dict: JsValue,
    lang: String,
    reverse: Rc<HashMap<String, String>>,
}

#[derive(Default)]
struct AuxOwnerState {
    last_language_applied_at: f64,
    recent_language_apply_count: u32,
    last_warning_at: f64,
}

thread_local! {
    static CACHE: RefCell<HashMap<String, JsValue>> = RefCell::new(HashMap::new());
    static RUNTIME: RefCell<RuntimeState> = RefCell::new(RuntimeState::default());
    static AUX_OWNER_STATE: RefCell<AuxOwnerState> = RefCell::new(AuxOwnerState::default());
}

fn global() -> JsValue {
    js_sys::global().into()
}
fn window() -> JsValue {
    property(&global(), "window")
}
fn document() -> JsValue {
    property(&global(), "document")
}
fn present(value: &JsValue) -> bool {
    !value.is_null() && !value.is_undefined()
}
fn property(target: &JsValue, name: &str) -> JsValue {
    if !present(target) {
        return JsValue::UNDEFINED;
    }
    Reflect::get(target, &JsValue::from_str(name)).unwrap_or(JsValue::UNDEFINED)
}
fn set(target: &JsValue, name: &str, value: &JsValue) {
    let _ = Reflect::set(target, &JsValue::from_str(name), value);
}
fn func(target: &JsValue, name: &str) -> Option<Function> {
    property(target, name).dyn_into::<Function>().ok()
}
fn call0(target: &JsValue, name: &str) -> JsValue {
    func(target, name)
        .and_then(|f| f.call0(target).ok())
        .unwrap_or(JsValue::UNDEFINED)
}
fn call1(target: &JsValue, name: &str, a: &JsValue) -> JsValue {
    func(target, name)
        .and_then(|f| f.call1(target, a).ok())
        .unwrap_or(JsValue::UNDEFINED)
}
fn call2(target: &JsValue, name: &str, a: &JsValue, b: &JsValue) -> JsValue {
    func(target, name)
        .and_then(|f| f.call2(target, a, b).ok())
        .unwrap_or(JsValue::UNDEFINED)
}
fn text(value: &JsValue) -> String {
    crate::js_string_owned(value)
}
fn truthy(value: &JsValue) -> bool {
    crate::js_boolean(value)
}
fn dataset(value: &JsValue) -> JsValue {
    property(value, "dataset")
}
fn by_id(id: &str) -> JsValue {
    call1(&document(), "getElementById", &JsValue::from_str(id))
}
fn query_all(root: &JsValue, selector: &str) -> Vec<JsValue> {
    let list = call1(root, "querySelectorAll", &JsValue::from_str(selector));
    let len = crate::js_number(&property(&list, "length"));
    if !len.is_finite() || len <= 0.0 {
        return Vec::new();
    }
    (0..len as u32)
        .filter_map(|i| Reflect::get(&list, &JsValue::from_f64(i as f64)).ok())
        .filter(present)
        .collect()
}
fn storage() -> JsValue {
    let local = property(&global(), "localStorage");
    if present(&local) {
        local
    } else {
        property(&window(), "localStorage")
    }
}
fn storage_set(key: &str, value: &str) {
    let _ = call2(
        &storage(),
        "setItem",
        &JsValue::from_str(key),
        &JsValue::from_str(value),
    );
}
fn normalize_language(lang: &str) -> String {
    if LANGUAGES.contains(&lang) {
        lang.to_owned()
    } else {
        "en".to_owned()
    }
}
fn normalized_text(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}
fn translation_candidate(value: &str, max_len: usize) -> bool {
    let normalized = normalized_text(value);
    !normalized.is_empty()
        && normalized.chars().count() <= max_len
        && normalized
            .chars()
            .any(|ch| ch.is_ascii_alphabetic() || ('\u{0600}'..='\u{06ff}').contains(&ch))
}
fn object_entries(value: &JsValue) -> Vec<(String, JsValue)> {
    if !value.is_object() || Array::is_array(value) {
        return Vec::new();
    }
    let entries = Object::entries(&Object::from(value.clone()));
    entries
        .iter()
        .filter_map(|entry| {
            let pair = Array::from(&entry);
            (pair.length() >= 2).then(|| (text(&pair.get(0)), pair.get(1)))
        })
        .collect()
}
fn flatten_strings(source: &JsValue, prefix: &str, out: &JsValue) {
    for (key, value) in object_entries(source) {
        let next = if prefix.is_empty() {
            key
        } else {
            format!("{prefix}.{key}")
        };
        if value.is_object() && !Array::is_array(&value) {
            flatten_strings(&value, &next, out);
        } else if value.as_string().is_some() {
            set(out, &next, &value);
        }
    }
}
fn flattened(source: &JsValue) -> JsValue {
    let out: JsValue = Object::new().into();
    flatten_strings(source, "", &out);
    out
}
fn merge_dicts(fallback: &JsValue, selected: &JsValue) -> JsValue {
    // Both inputs are already flattened string dictionaries. Avoid copying
    // every key across the WASM boundary again on a language change.
    let out: JsValue = Object::new().into();
    let object = property(&global(), "Object");
    let _ = call2(&object, "assign", &out, fallback);
    if fallback != selected {
        let _ = call2(&object, "assign", &out, selected);
    }
    out
}
async fn fetch_language(lang: &str) -> Result<JsValue, JsValue> {
    let fetch = property(&window(), "fetch")
        .dyn_into::<Function>()
        .map_err(|_| JsValue::from_str("fetch unavailable"))?;
    let options = Object::new();
    set(options.as_ref(), "cache", &JsValue::from_str("no-store"));
    let url = format!("./i18n/{lang}.json");
    let response = fetch.call2(&window(), &JsValue::from_str(&url), options.as_ref())?;
    let response = JsFuture::from(Promise::resolve(&response)).await?;
    if !truthy(&property(&response, "ok")) {
        return Err(JsValue::from_str(&format!(
            "HTTP {}",
            text(&property(&response, "status"))
        )));
    }
    let json = call0(&response, "json");
    let json = JsFuture::from(Promise::resolve(&json)).await?;
    Ok(flattened(&json))
}
async fn load_language(lang: &str) -> JsValue {
    let normalized = normalize_language(lang);
    if let Some(cached) = CACHE.with(|cache| cache.borrow().get(&normalized).cloned()) {
        return cached;
    }
    let loaded = match fetch_language(&normalized).await {
        Ok(value) => value,
        Err(error) => {
            let console = property(&global(), "console");
            if let Some(warn) = func(&console, "warn") {
                let _ = warn.call3(
                    &console,
                    &JsValue::from_str("[KGW i18n] Failed to load language"),
                    &JsValue::from_str(&normalized),
                    &error,
                );
            }
            if normalized == "en" {
                Object::new().into()
            } else {
                fetch_language("en")
                    .await
                    .unwrap_or_else(|_| Object::new().into())
            }
        }
    };
    CACHE.with(|cache| {
        cache.borrow_mut().insert(normalized, loaded.clone());
    });
    loaded
}
fn build_reverse(dicts: &[JsValue], max_len: usize) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for dict in dicts {
        for (key, value) in object_entries(dict) {
            let Some(raw) = value.as_string() else {
                continue;
            };
            if !translation_candidate(&raw, max_len) {
                continue;
            }
            out.entry(normalized_text(&raw)).or_insert(key);
        }
    }
    out
}
fn should_skip(element: &JsValue) -> bool {
    if !present(element) || func(element, "matches").is_none() {
        return true;
    }
    let excluded = call1(
        element,
        "closest",
        &JsValue::from_str("script,style,svg,canvas,[data-kgw-no-i18n='true']"),
    );
    if present(&excluded) {
        return true;
    }
    matches!(
        text(&property(element, "id")).as_str(),
        "kgwHeaderPrice" | "kgwHeaderHashrate" | "kgwHeaderDifficulty"
    )
}
fn has_attr(element: &JsValue, name: &str) -> bool {
    truthy(&call1(element, "hasAttribute", &JsValue::from_str(name)))
}
fn attr(element: &JsValue, name: &str) -> String {
    text(&call1(element, "getAttribute", &JsValue::from_str(name)))
}
// Explicit bindings are authoritative. Inferred keys must follow changing
// captions (e.g. Start -> Stop) without writing a stale state back to a control.
fn inferred_key<'a>(
    source: &str,
    previous: &str,
    translated: Option<&str>,
    reverse: &'a HashMap<String, String>,
) -> Option<&'a str> {
    if !previous.is_empty() && translated == Some(source) {
        return None;
    }
    reverse.get(&normalized_text(source)).map(String::as_str)
}

fn bind_missing(
    element: &JsValue,
    data: &JsValue,
    dict: &JsValue,
    reverse: &HashMap<String, String>,
    field: &str,
    attribute: Option<&str>,
) {
    let key = property(data, field).as_string().unwrap_or_default();
    let marker = format!("kgwAuto{field}");
    if !key.is_empty() && property(data, &marker).as_string().as_deref() != Some(&key) {
        return;
    }
    let source = if let Some(name) = attribute {
        attr(element, name)
    } else {
        text(&property(element, "textContent"))
    };
    let translation = property(dict, &key).as_string();
    if let Some(found) = inferred_key(&source, &key, translation.as_deref(), reverse) {
        if found != key {
            set(data, &marker, &JsValue::from_str(found));
            set(data, field, &JsValue::from_str(found));
        }
    } else if !key.is_empty() && translation.as_deref() != Some(source.as_str()) {
        // A live counter, log or user value must not inherit an earlier caption.
        let object = Object::from(data.clone());
        let _ = Reflect::delete_property(&object, &JsValue::from_str(field));
        let _ = Reflect::delete_property(&object, &JsValue::from_str(&marker));
    }
}

fn set_text_safely(element: &JsValue, value: &str) {
    if !present(element) {
        return;
    }
    let tag = text(&property(element, "tagName")).to_lowercase();
    if matches!(tag.as_str(), "select" | "input" | "textarea") {
        return;
    }
    if tag == "option" {
        // The i18n observer can translate an option after the user has
        // selected it. Preserve the parent select's exact value across the
        // DOM text-node replacement so the submitted filter cannot silently
        // fall back to the first ("all") option.
        let select = property(element, "parentElement");
        let is_select = text(&property(&select, "tagName")).eq_ignore_ascii_case("select");
        let original_value = if is_select {
            property(&select, "value")
        } else {
            JsValue::UNDEFINED
        };
        if text(&property(element, "textContent")) != value {
            set(element, "textContent", &JsValue::from_str(value));
        }
        if is_select && present(&original_value) && property(&select, "value") != original_value {
            set(&select, "value", &original_value);
        }
        return;
    }
    // Most translated controls are leaves. Keep the more expensive mixed
    // child handling for labels that actually contain icons or controls.
    if !present(&property(element, "firstElementChild")) {
        if text(&property(element, "textContent")) != value {
            set(element, "textContent", &JsValue::from_str(value));
        }
        return;
    }
    let children = property(element, "childNodes");
    let len = crate::js_number(&property(&children, "length"));
    let mut text_node = None;
    let mut has_element = false;
    if len.is_finite() && len > 0.0 {
        for i in 0..len as u32 {
            let node =
                Reflect::get(&children, &JsValue::from_f64(i as f64)).unwrap_or(JsValue::UNDEFINED);
            let node_type = crate::js_number(&property(&node, "nodeType"));
            if node_type == 1.0 {
                has_element = true;
            } else if node_type == 3.0
                && !normalized_text(&text(&property(&node, "nodeValue"))).is_empty()
                && text_node.is_none()
            {
                text_node = Some(node);
            }
        }
    }
    if !has_element {
        if text(&property(element, "textContent")) != value {
            set(element, "textContent", &JsValue::from_str(value));
        }
        return;
    }
    if let Some(node) = text_node {
        let old = text(&property(&node, "nodeValue"));
        let prefix = old.chars().next().is_some_and(char::is_whitespace);
        let suffix = old.chars().last().is_some_and(char::is_whitespace);
        let mut output = String::new();
        if prefix {
            output.push(' ');
        }
        output.push_str(value);
        if suffix {
            output.push(' ');
        }
        if output != old {
            set(&node, "nodeValue", &JsValue::from_str(&output));
        }
    }
}
fn apply_element(
    element: &JsValue,
    dict: &JsValue,
    reverse: &HashMap<String, String>,
    infer: bool,
) {
    if should_skip(element) {
        return;
    }
    let data = dataset(element);
    if !present(&data) {
        return;
    }
    if text(&property(element, "id")) == "settingsAddressLastUpdated"
        && crate::settings_addresses::reapply_status_locale(dict)
    {
        return;
    }
    // On a real language switch retain inferred keys from the previous locale.
    // Only fresh DOM changes can invalidate those keys.
    if (infer || !has_attr(element, "data-i18n"))
        && truthy(&call1(
            element,
            "matches",
            &JsValue::from_str(
                "button,a,label,span,strong,legend,th,td,option,h1,h2,h3,h4,p,small,div",
            ),
        ))
    {
        bind_missing(element, &data, dict, reverse, "i18n", None);
    }
    if let Some(key) = property(&data, "i18n").as_string()
        && let Some(value) = property(dict, &key).as_string()
    {
        set_text_safely(element, &value);
    }
    for (attribute, field) in ATTRIBUTES {
        if has_attr(element, attribute) && (infer || !present(&property(&data, field))) {
            bind_missing(element, &data, dict, reverse, field, Some(attribute));
        }
        if let Some(key) = property(&data, field).as_string()
            && let Some(value) = property(dict, &key).as_string()
            && attr(element, attribute) != value
        {
            let _ = call2(
                element,
                "setAttribute",
                &JsValue::from_str(attribute),
                &JsValue::from_str(&value),
            );
        }
    }
}

// Boot discovers explicit and inferred keys. After that, MutationObserver
// binds new controls, including those inside hidden panels. A language switch
// only needs the bound controls; never retain DOM references between passes.
fn refresh_bindings(dict: &JsValue) {
    let doc = document();
    for element in query_all(&doc, "[data-i18n],#settingsAddressLastUpdated") {
        if should_skip(&element) {
            continue;
        }
        if property(&element, "id").as_string().as_deref() == Some("settingsAddressLastUpdated")
            && crate::settings_addresses::reapply_status_locale(dict)
        {
            continue;
        }
        if let Some(key) = property(&dataset(&element), "i18n").as_string()
            && let Some(value) = property(dict, &key).as_string()
        {
            set_text_safely(&element, &value);
        }
    }
    for (attribute, field) in ATTRIBUTES {
        for element in query_all(&doc, &format!("[data-i18n-{attribute}]")) {
            if should_skip(&element) {
                continue;
            }
            if let Some(key) = property(&dataset(&element), field).as_string()
                && let Some(value) = property(dict, &key).as_string()
                && attr(&element, attribute) != value
            {
                let _ = call2(
                    &element,
                    "setAttribute",
                    &JsValue::from_str(attribute),
                    &JsValue::from_str(&value),
                );
            }
        }
    }
}

fn apply_dictionary(dict: &JsValue, lang: &str, bound_only: bool) {
    let root = property(&document(), "documentElement");
    set(&root, "lang", &JsValue::from_str(lang));
    set(
        &root,
        "dir",
        &JsValue::from_str(if lang == "ar" { "rtl" } else { "ltr" }),
    );
    if bound_only {
        refresh_bindings(dict);
    } else {
        let reverse = RUNTIME.with(|state| Rc::clone(&state.borrow().reverse));
        for element in query_all(&document(), TRANSLATABLE) {
            apply_element(&element, dict, &reverse, false);
        }
    }
    set(
        &dataset(&root),
        "kgwI18nBoundR99",
        &JsValue::from_str("ready"),
    );
    set(
        &dataset(&root),
        "kgwLanguageApplied",
        &JsValue::from_str(lang),
    );
}

fn set_timeout(callback: JsValue, delay: f64) {
    if let Ok(timeout) = property(&window(), "setTimeout").dyn_into::<Function>() {
        let _ = timeout.call2(&window(), &callback, &JsValue::from_f64(delay));
    }
}
// JS sets deduplicate by DOM identity. A text/attribute mutation dirties
// exactly one element. Only an inserted element can require a subtree walk.
struct DirtyNodes {
    elements: Set,
    subtrees: Set,
}

impl DirtyNodes {
    fn new() -> Self {
        Self {
            elements: Set::new(&JsValue::UNDEFINED),
            subtrees: Set::new(&JsValue::UNDEFINED),
        }
    }

    fn record(&self, mutation: &JsValue) {
        let target = property(mutation, "target");
        match text(&property(mutation, "type")).as_str() {
            "attributes" => {
                self.elements.add(&target);
            }
            "characterData" => {
                self.elements.add(&property(&target, "parentElement"));
            }
            "childList" => {
                for child in Array::from(&property(mutation, "addedNodes")).iter() {
                    match property(&child, "nodeType").as_f64() {
                        Some(1.0) => {
                            self.subtrees.add(&child);
                        }
                        Some(3.0) => {
                            self.elements.add(&target);
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    fn apply(&self, dict: &JsValue, reverse: &HashMap<String, String>) {
        for root in Array::from(self.subtrees.as_ref()).iter() {
            if !truthy(&property(&root, "isConnected")) || should_skip(&root) {
                continue;
            }
            let mut parent = property(&root, "parentElement");
            while present(&parent) && !self.subtrees.has(&parent) {
                parent = property(&parent, "parentElement");
            }
            if present(&parent) {
                continue;
            }
            self.elements.add(&root);
            if present(&property(&root, "firstElementChild")) {
                for element in query_all(&root, TRANSLATABLE) {
                    self.elements.add(&element);
                }
            }
        }
        for element in Array::from(self.elements.as_ref()).iter() {
            if truthy(&property(&element, "isConnected")) {
                apply_element(&element, dict, reverse, true);
            }
        }
    }
}

fn schedule_reapply(mutations: &JsValue) {
    if !Array::is_array(mutations) {
        return;
    }
    let schedule = RUNTIME.with(|state| {
        let mut state = state.borrow_mut();
        let first = state.pending.is_none();
        let batch = state.pending.get_or_insert_with(DirtyNodes::new);
        for record in Array::from(mutations).iter() {
            batch.record(&record);
        }
        if batch.elements.size() == 0 && batch.subtrees.size() == 0 {
            state.pending = None;
            return false;
        }
        first
    });
    if schedule {
        let callback = Closure::once_into_js(|| {
            let (pending, dict, reverse) = RUNTIME.with(|state| {
                let mut state = state.borrow_mut();
                (
                    state.pending.take(),
                    state.dict.clone(),
                    Rc::clone(&state.reverse),
                )
            });
            if let Some(batch) = pending {
                batch.apply(&dict, &reverse);
                set(
                    &dataset(&property(&document(), "documentElement")),
                    "kgwLastDynamicI18nReapplyR102",
                    &JsValue::from_str("mutation"),
                );
            }
        });
        set_timeout(callback, 32.0);
    }
}

fn install_observer() {
    let already = RUNTIME.with(|state| state.borrow().observer.is_some());
    if already {
        return;
    }
    let Ok(ctor) = property(&global(), "MutationObserver").dyn_into::<Function>() else {
        return;
    };
    let callback = Closure::wrap(Box::new(move |mutations: JsValue, _observer: JsValue| {
        schedule_reapply(&mutations);
    }) as Box<dyn FnMut(JsValue, JsValue)>);
    let args = Array::new();
    args.push(callback.as_ref().unchecked_ref());
    let Ok(observer) = Reflect::construct(&ctor, &args) else {
        return;
    };
    callback.forget();
    let options = Object::new();
    set(options.as_ref(), "childList", &JsValue::TRUE);
    set(options.as_ref(), "subtree", &JsValue::TRUE);
    set(options.as_ref(), "attributes", &JsValue::TRUE);
    let filters = Array::new();
    for name in [
        "title",
        "placeholder",
        "aria-label",
        "data-i18n",
        "data-i18n-title",
        "data-i18n-placeholder",
        "data-i18n-aria-label",
    ] {
        filters.push(&JsValue::from_str(name));
    }
    set(options.as_ref(), "attributeFilter", filters.as_ref());
    set(options.as_ref(), "characterData", &JsValue::TRUE);
    let Some(observe) = func(&observer, "observe") else {
        return;
    };
    if observe
        .call2(
            &observer,
            &property(&document(), "documentElement"),
            options.as_ref(),
        )
        .is_err()
    {
        return;
    }
    RUNTIME.with(|state| state.borrow_mut().observer = Some(observer));
    set(
        &dataset(&property(&document(), "documentElement")),
        "kgwDynamicI18nObserverR102",
        &JsValue::from_str("installed"),
    );
}
fn prepare_locale(lang: String, fallback: JsValue, selected: JsValue) -> PreparedLocale {
    if let Some(previous) = RUNTIME.with(|state| {
        let state = state.borrow();
        state
            .previous
            .as_ref()
            .filter(|cached| cached.lang == lang)
            .cloned()
    }) {
        return previous;
    }
    let dict = merge_dicts(&fallback, &selected);
    let mut reverse = if fallback == selected {
        build_reverse(&[fallback], 180)
    } else {
        build_reverse(&[fallback, selected], 180)
    };
    // Prefer the same explicit aliases as the original action/validation
    // binders, including their first-match precedence for duplicate sources.
    for &(source, key) in ACTION_PAIRS
        .iter()
        .chain(VALIDATION_PAIRS)
        .chain(BRIDGE_PAIRS)
        .rev()
    {
        if property(&dict, key).as_string().is_some() {
            reverse.insert(source.to_owned(), key.to_owned());
        }
    }
    PreparedLocale {
        lang,
        dict,
        reverse: Rc::new(reverse),
    }
}

// Resolve edits queued in the observer under their original language. A
// just-changed Start -> Stop or a live value must not inherit a stale key.
fn finish_pending_bindings(lang: &str) -> bool {
    let active = RUNTIME.with(|state| {
        let mut state = state.borrow_mut();
        if state.lang == lang || state.lang.is_empty() {
            return None;
        }
        let observer = state.observer.clone()?;
        Some((
            observer,
            state.pending.take(),
            state.dict.clone(),
            Rc::clone(&state.reverse),
        ))
    });
    let Some((observer, pending, dict, reverse)) = active else {
        return false;
    };
    let batch = pending.unwrap_or_else(DirtyNodes::new);
    let records = call0(&observer, "takeRecords");
    if !Array::is_array(&records) {
        return false;
    }
    for record in Array::from(&records).iter() {
        batch.record(&record);
    }
    batch.apply(&dict, &reverse);
    true
}

fn update_runtime(locale: PreparedLocale) {
    RUNTIME.with(|state| {
        let mut state = state.borrow_mut();
        if !state.lang.is_empty() && state.lang != locale.lang {
            // Cache one previous locale, not a growing set of reverse maps.
            state.previous = Some(PreparedLocale {
                dict: state.dict.clone(),
                lang: state.lang.clone(),
                reverse: Rc::clone(&state.reverse),
            });
        }
        state.dict = locale.dict;
        state.lang = locale.lang;
        state.reverse = locale.reverse;
    });
}
pub(crate) fn translate(key: &str, fallback: &str) -> String {
    let dict = property(&window(), "__kgwI18nDictR107");
    let value = property(&dict, key);
    if let Some(value) = value.as_string()
        && !value.is_empty()
    {
        return value;
    }
    if !fallback.is_empty() {
        fallback.to_owned()
    } else {
        key.to_owned()
    }
}
fn current_language() -> String {
    let select = by_id("shellLanguageSelect");
    let selected = text(&property(&select, "value"));
    normalize_language(&crate::shell_display::preferred_language(&selected))
}
fn dispatch_language_applied(lang: &str, reason: &str) {
    let Ok(ctor) = property(&global(), "CustomEvent").dyn_into::<Function>() else {
        return;
    };
    let detail = Object::new();
    set(detail.as_ref(), "language", &JsValue::from_str(lang));
    set(detail.as_ref(), "reason", &JsValue::from_str(reason));
    let opts = Object::new();
    set(opts.as_ref(), "detail", detail.as_ref());
    let args = Array::new();
    args.push(&JsValue::from_str("kgw:language-applied"));
    args.push(opts.as_ref());
    if let Ok(event) = Reflect::construct(&ctor, &args) {
        let _ = call1(&window(), "dispatchEvent", &event);
    }
}
fn can_reuse_language(active: &str, requested: &str, observing: bool, dispatch: bool) -> bool {
    observing && !dispatch && !active.is_empty() && active == requested
}

async fn set_language_internal(lang: String, reason: String, dispatch: bool) -> String {
    let normalized = normalize_language(&lang);
    // A deferred boot/reapply must not replace a later explicit choice.
    if normalized != current_language() {
        return current_language();
    }
    // Late mounts and binding changes are already delivered to the observer.
    // A manual refresh or an observer-less webview still performs a full pass.
    if RUNTIME.with(|state| {
        let state = state.borrow();
        can_reuse_language(&state.lang, &normalized, state.observer.is_some(), dispatch)
    }) {
        set(
            &dataset(&property(&document(), "documentElement")),
            "kgwLanguageSilentReapplyReason",
            &JsValue::from_str(&reason),
        );
        return normalized;
    }
    let selected = load_language(&normalized).await;
    let fallback = if normalized == "en" {
        selected.clone()
    } else {
        load_language("en").await
    };
    if normalized != current_language() {
        return current_language();
    }
    let bound_only = finish_pending_bindings(&normalized);
    let locale = prepare_locale(normalized.clone(), fallback, selected);
    let dict = locale.dict.clone();
    set(&window(), "__kgwI18nDictR107", &dict);
    set(
        &window(),
        "__kgwI18nLangR107",
        &JsValue::from_str(&normalized),
    );
    update_runtime(locale);
    storage_set(STORAGE_KEY, &normalized);
    apply_dictionary(&dict, &normalized, bound_only);
    install_observer();
    let select = by_id("shellLanguageSelect");
    if present(&select) && text(&property(&select, "value")) != normalized {
        set(&select, "value", &JsValue::from_str(&normalized));
    }
    if dispatch {
        dispatch_language_applied(&normalized, &reason);
    } else {
        set(
            &dataset(&property(&document(), "documentElement")),
            "kgwLanguageSilentReapplyReason",
            &JsValue::from_str(&reason),
        );
    }
    normalized
}
fn install_select_listener() {
    let select = by_id("shellLanguageSelect");
    if !present(&select) || text(&property(&dataset(&select), "kgwI18nR73")) == "1" {
        return;
    }
    set(&dataset(&select), "kgwI18nR73", &JsValue::from_str("1"));
    let select_for_change = select.clone();
    let callback = Closure::wrap(Box::new(move |_event: JsValue| {
        let requested = text(&property(&select_for_change, "value"));
        let lang = crate::shell_display::remember_language(&requested);
        spawn_local(async move {
            let _ = set_language_internal(lang, "dropdown".to_owned(), true).await;
        });
    }) as Box<dyn FnMut(JsValue)>);
    let _ = call2(
        &select,
        "addEventListener",
        &JsValue::from_str("change"),
        callback.as_ref().unchecked_ref(),
    );
    callback.forget();
}
fn publish_translation_api() {
    if !present(&property(&window(), "__kgwI18nDictR107")) {
        set(&window(), "__kgwI18nDictR107", Object::new().as_ref());
    }
    if text(&property(&window(), "__kgwI18nLangR107")).is_empty() {
        set(&window(), "__kgwI18nLangR107", &JsValue::from_str("en"));
    }
    let translate_fn = Closure::wrap(Box::new(move |key: JsValue, fallback: JsValue| -> JsValue {
        JsValue::from_str(&translate(&text(&key), &text(&fallback)))
    }) as Box<dyn FnMut(JsValue, JsValue) -> JsValue>);
    let function = translate_fn.as_ref().clone();
    set(&window(), "kgwT", &function);
    set(&window(), "kgwI18n", &function);
    translate_fn.forget();

    let set_language = Closure::wrap(Box::new(move |lang: JsValue, reason: JsValue| -> JsValue {
        let lang = crate::shell_display::remember_language(&text(&lang));
        let reason = {
            let value = text(&reason);
            if value.is_empty() {
                "manual".to_owned()
            } else {
                value
            }
        };
        future_to_promise(async move {
            Ok(JsValue::from_str(
                &set_language_internal(lang, reason, true).await,
            ))
        })
        .into()
    }) as Box<dyn FnMut(JsValue, JsValue) -> JsValue>);
    set(
        &window(),
        "kgwSetLanguageR73",
        set_language.as_ref().unchecked_ref(),
    );
    set_language.forget();

    let apply = Closure::wrap(Box::new(move || -> JsValue {
        future_to_promise(async move {
            let lang = current_language();
            Ok(JsValue::from_str(
                &set_language_internal(lang, "reapply".to_owned(), true).await,
            ))
        })
        .into()
    }) as Box<dyn FnMut() -> JsValue>);
    set(
        &window(),
        "kgwApplyLanguageR73",
        apply.as_ref().unchecked_ref(),
    );
    apply.forget();

    let silent = Closure::wrap(Box::new(move |reason: JsValue| -> JsValue {
        let reason = {
            let value = text(&reason);
            if value.is_empty() {
                "silent-reapply".to_owned()
            } else {
                value
            }
        };
        future_to_promise(async move {
            let lang = current_language();
            Ok(JsValue::from_str(
                &set_language_internal(lang, reason, false).await,
            ))
        })
        .into()
    }) as Box<dyn FnMut(JsValue) -> JsValue>);
    set(
        &window(),
        "kgwReapplyLanguageSilentlyR89",
        silent.as_ref().unchecked_ref(),
    );
    silent.forget();
}
fn install_runtime_events() {
    let display = Closure::wrap(Box::new(move |_event: JsValue| {
        let callback = Closure::once_into_js(|| {
            install_select_listener();
            let lang = current_language();
            spawn_local(async move {
                let _ = set_language_internal(lang, "display-preferences".to_owned(), true).await;
            });
        });
        set_timeout(callback, 0.0);
    }) as Box<dyn FnMut(JsValue)>);
    let _ = call2(
        &window(),
        "addEventListener",
        &JsValue::from_str("kgw:shell-display-preferences-changed"),
        display.as_ref().unchecked_ref(),
    );
    display.forget();

    // shell_runtime requests one silent refresh after a mount. Mutations cover
    // later rendering, including fragments inserted by a programmatic tab open.
}
fn call3_event(target: &JsValue, event: &str, callback: &JsValue, capture: bool) -> JsValue {
    func(target, "addEventListener")
        .and_then(|f| {
            f.call3(
                target,
                &JsValue::from_str(event),
                callback,
                &JsValue::from_bool(capture),
            )
            .ok()
        })
        .unwrap_or(JsValue::UNDEFINED)
}

fn remove_attr(target: &JsValue, name: &str) {
    let _ = call1(target, "removeAttribute", &JsValue::from_str(name));
}

fn closest(target: &JsValue, selector: &str) -> JsValue {
    call1(target, "closest", &JsValue::from_str(selector))
}

fn query_one(root: &JsValue, selector: &str) -> JsValue {
    call1(root, "querySelector", &JsValue::from_str(selector))
}

fn style_set(target: &JsValue, name: &str, value: &str) {
    set(&property(target, "style"), name, &JsValue::from_str(value));
}

fn remove_parent_i18n_ownership(control: &JsValue) {
    let mut parent = property(control, "parentElement");
    let mut depth = 0_u8;
    while present(&parent) && depth < 8 {
        if present(&dataset(&parent)) && present(&query_one(&parent, "select,input,textarea")) {
            for name in ["data-i18n", "data-i18n-title", "data-i18n-placeholder"] {
                remove_attr(&parent, name);
            }
        }
        style_set(&parent, "pointerEvents", "auto");
        parent = property(&parent, "parentElement");
        depth += 1;
    }
}

fn protect_shell_selects() {
    for id in ["shellLanguageSelect", "shellCurrencySelect"] {
        let select = by_id(id);
        if !present(&select) {
            continue;
        }
        set(&select, "disabled", &JsValue::FALSE);
        remove_attr(&select, "disabled");
        remove_attr(&select, "aria-disabled");
        style_set(&select, "pointerEvents", "auto");
        style_set(&select, "position", "relative");
        style_set(&select, "zIndex", "2147483647");
        style_set(&select, "direction", "ltr");
        style_set(&select, "unicodeBidi", "isolate");
        style_set(&select, "textAlign", "left");
        remove_parent_i18n_ownership(&select);
    }
    set(
        &dataset(&property(&document(), "documentElement")),
        "kgwR89ShellSelectGuard",
        &JsValue::from_str("ready"),
    );
}

fn protect_control(control: &JsValue) {
    if present(&closest(control, "#kaspa-node,#kaspa-bridge")) {
        return;
    }
    style_set(control, "pointerEvents", "auto");
    let id = text(&property(control, "id"));
    if matches!(id.as_str(), "shellLanguageSelect" | "shellCurrencySelect") {
        set(control, "disabled", &JsValue::FALSE);
        remove_attr(control, "disabled");
        style_set(control, "position", "relative");
        style_set(control, "zIndex", "2147483647");
        style_set(control, "direction", "ltr");
        style_set(control, "unicodeBidi", "isolate");
        style_set(control, "textAlign", "left");
    }
    remove_parent_i18n_ownership(control);
}

fn protect_interactive_controls() {
    for control in query_all(&document(), "select,input,textarea,button") {
        protect_control(&control);
    }
    set(
        &dataset(&property(&document(), "documentElement")),
        "kgwR87SelectFreezeFix",
        &JsValue::from_str("ready"),
    );
    set(
        &dataset(&property(&document(), "documentElement")),
        "kgwR88InteractiveGuard",
        &JsValue::from_str("ready"),
    );
}

fn bind_exact_pairs(
    scope: &JsValue,
    selector: &str,
    pairs: &[(&str, &str)],
    include_placeholder: bool,
) {
    for element in query_all(scope, selector) {
        let data = dataset(&element);
        if !present(&data) || should_skip(&element) {
            continue;
        }
        for (attr_name, field) in [
            (None, "i18n"),
            (Some("title"), "i18nTitle"),
            (Some("placeholder"), "i18nPlaceholder"),
        ] {
            if present(&property(&data, field))
                || (!include_placeholder && field == "i18nPlaceholder")
            {
                continue;
            }
            let body = if let Some(name) = attr_name {
                if !has_attr(&element, name) {
                    continue;
                }
                normalized_text(&attr(&element, name))
            } else {
                normalized_text(&text(&property(&element, "textContent")))
            };
            if let Some((_, key)) = pairs.iter().find(|(source, _)| *source == body) {
                set(&data, field, &JsValue::from_str(key));
            }
        }
    }
}

const ACTION_PAIRS: &[(&str, &str)] = &[
    ("Add", "actions.add"),
    ("Backup", "actions.backup"),
    ("Cancel", "actions.cancel"),
    ("Clear Caches", "actions.clear.caches"),
    ("Clear caches", "actions.clear.caches"),
    ("Copy", "actions.copy"),
    ("Delete", "actions.delete"),
    ("Fetch", "actions.fetch"),
    ("Filter", "actions.filter"),
    ("Refresh", "actions.refresh"),
    ("Reset", "actions.reset"),
    ("Restore", "actions.restore"),
    ("Save As", "actions.save.as"),
    ("Save as", "actions.save.as"),
    ("Search", "actions.search"),
    ("Update", "actions.update"),
];

fn apply_action_bindings() {
    bind_exact_pairs(
        &document(),
        "button,a,label,span,option",
        ACTION_PAIRS,
        false,
    );
}

const VALIDATION_PAIRS: &[(&str, &str)] = &[
    (
        "Missing advanced libraries (networkx, scikit-learn).",
        "validation.missing.advanced.libraries.networkx.scikit.learn",
    ),
    (
        "Please select at least one currency.",
        "validation.please.select.at.least.one.currency",
    ),
    (
        "Please select at least one language.",
        "validation.please.select.at.least.one.language",
    ),
    (
        "User aborted update due to missing hash file.",
        "validation.user.aborted.update.due.to.missing.hash.file",
    ),
];

fn apply_validation_bindings() {
    bind_exact_pairs(
        &document(),
        "label,span,p,small,option,button",
        VALIDATION_PAIRS,
        true,
    );
}

fn bridge_scope() -> JsValue {
    for selector in [
        "[data-tab-panel='kaspa-bridge']",
        "[data-tab='kaspa-bridge']",
    ] {
        let found = query_one(&document(), selector);
        if present(&found) {
            return found;
        }
    }
    document()
}

const BRIDGE_PAIRS: &[(&str, &str)] = &[
    ("Bridge 1", "bridge.bridge.1"),
    ("Bridge 2", "bridge.bridge.2"),
    (
        "Bridge files are already up to date.",
        "bridge.bridge.files.are.already.up.to.date",
    ),
    (
        "Bridge is already running.",
        "bridge.bridge.is.already.running",
    ),
    ("Bridge is not running.", "bridge.bridge.is.not.running"),
    ("Bridge update complete.", "bridge.bridge.update.complete"),
    ("Enable Bridge 2", "bridge.enable.bridge.2"),
    ("Kaspa Bridge", "bridge.kaspa.bridge"),
    ("Kaspa Bridge", "bridge.tabs.kaspabridge"),
    (
        "Please stop Bridge 2 before disabling it.",
        "bridge.please.stop.bridge.2.before.disabling.it",
    ),
    ("tabs.kaspaBridge", "bridge.tabs.kaspabridge"),
];

fn apply_bridge_bindings() {
    bind_exact_pairs(
        &bridge_scope(),
        "label,span,p,small,option,button,h1,h2,h3,h4",
        BRIDGE_PAIRS,
        true,
    );
}

fn schedule_owner_action(delay: f64, action: fn()) {
    let callback = Closure::once_into_js(action);
    set_timeout(callback, delay);
}

fn warn_repeated_language_apply() {
    let now = Date::now();
    let warning = AUX_OWNER_STATE.with(|state| {
        let mut state = state.borrow_mut();
        if now - state.last_language_applied_at < 600.0 {
            state.recent_language_apply_count += 1;
        } else {
            state.recent_language_apply_count = 1;
        }
        state.last_language_applied_at = now;
        if state.recent_language_apply_count > 4 && now - state.last_warning_at >= 3000.0 {
            state.last_warning_at = now;
            Some(state.recent_language_apply_count)
        } else {
            None
        }
    });
    if let Some(count) = warning {
        let console = property(&global(), "console");
        if let Some(warn) = func(&console, "warn") {
            let details = Object::new();
            set(
                details.as_ref(),
                "recentLanguageApplyCount",
                &JsValue::from_f64(count as f64),
            );
            let _ = warn.call3(
                &console,
                &JsValue::from_str("[KGW i18n][R98 owner sentinel]"),
                &JsValue::from_str("possible repeated language-apply cycle detected"),
                details.as_ref(),
            );
        }
    }
}

fn publish_aux_compatibility_api() {
    let actions = Closure::wrap(Box::new(move |_root: JsValue| {
        apply_action_bindings();
    }) as Box<dyn FnMut(JsValue)>);
    set(
        &window(),
        "kgwApplyActionsI18nR85B",
        actions.as_ref().unchecked_ref(),
    );
    actions.forget();

    let protect87 = Closure::wrap(Box::new(move || {
        protect_interactive_controls();
    }) as Box<dyn FnMut()>);
    set(
        &window(),
        "kgwProtectControlsR87",
        protect87.as_ref().unchecked_ref(),
    );
    protect87.forget();

    let protect88 = Closure::wrap(Box::new(move || {
        protect_interactive_controls();
    }) as Box<dyn FnMut()>);
    set(
        &window(),
        "kgwProtectInteractiveControlsR88",
        protect88.as_ref().unchecked_ref(),
    );
    protect88.forget();

    let protect89 = Closure::wrap(Box::new(move || {
        protect_shell_selects();
    }) as Box<dyn FnMut()>);
    set(
        &window(),
        "kgwProtectShellSelectsR89",
        protect89.as_ref().unchecked_ref(),
    );
    protect89.forget();

    let validation = Closure::wrap(Box::new(move |_root: JsValue| {
        apply_validation_bindings();
    }) as Box<dyn FnMut(JsValue)>);
    set(
        &window(),
        "kgwApplyValidationI18nR90",
        validation.as_ref().unchecked_ref(),
    );
    validation.forget();

    let bridge = Closure::wrap(Box::new(move |_root: JsValue| {
        apply_bridge_bindings();
    }) as Box<dyn FnMut(JsValue)>);
    set(
        &window(),
        "kgwApplyBridgeI18nR92",
        bridge.as_ref().unchecked_ref(),
    );
    bridge.forget();

    let sentinel = Object::new();
    let protect = Closure::wrap(Box::new(move || {
        protect_shell_selects();
    }) as Box<dyn FnMut()>);
    set(
        sentinel.as_ref(),
        "protectShellSelects",
        protect.as_ref().unchecked_ref(),
    );
    protect.forget();

    let get_state = Closure::wrap(Box::new(move || -> JsValue {
        AUX_OWNER_STATE.with(|state| {
            let state = state.borrow();
            let output = Object::new();
            set(
                output.as_ref(),
                "lastLanguageAppliedAt",
                &JsValue::from_f64(state.last_language_applied_at),
            );
            set(
                output.as_ref(),
                "recentLanguageApplyCount",
                &JsValue::from_f64(state.recent_language_apply_count as f64),
            );
            set(
                output.as_ref(),
                "lastWarningAt",
                &JsValue::from_f64(state.last_warning_at),
            );
            output.into()
        })
    }) as Box<dyn FnMut() -> JsValue>);
    set(
        sentinel.as_ref(),
        "getState",
        get_state.as_ref().unchecked_ref(),
    );
    get_state.forget();
    set(&window(), "kgwFinalI18nOwnerSentinelR98", sentinel.as_ref());
}

fn install_aux_owner_events() {
    let language = Closure::wrap(Box::new(move |_event: JsValue| {
        warn_repeated_language_apply();
        protect_shell_selects();
    }) as Box<dyn FnMut(JsValue)>);
    let _ = call2(
        &window(),
        "addEventListener",
        &JsValue::from_str("kgw:language-applied"),
        language.as_ref().unchecked_ref(),
    );
    language.forget();

    let display = Closure::wrap(Box::new(move |_event: JsValue| {
        schedule_owner_action(0.0, protect_shell_selects);
    }) as Box<dyn FnMut(JsValue)>);
    let _ = call2(
        &window(),
        "addEventListener",
        &JsValue::from_str("kgw:shell-display-preferences-changed"),
        display.as_ref().unchecked_ref(),
    );
    display.forget();

    let pointer = Closure::wrap(Box::new(move |event: JsValue| {
        let target = property(&event, "target");
        let control = closest(&target, "select,input,textarea,button");
        if present(&control) {
            protect_control(&control);
        }
    }) as Box<dyn FnMut(JsValue)>);
    let _ = call3_event(
        &document(),
        "pointerdown",
        pointer.as_ref().unchecked_ref(),
        true,
    );
    pointer.forget();

    let change = Closure::wrap(Box::new(move |event: JsValue| {
        let target = property(&event, "target");
        let id = text(&property(&target, "id"));
        if id == "shellLanguageSelect" {
            AUX_OWNER_STATE.with(|state| state.borrow_mut().last_language_applied_at = Date::now());
        }
        if matches!(id.as_str(), "shellLanguageSelect" | "shellCurrencySelect") {
            schedule_owner_action(0.0, protect_shell_selects);
        }
    }) as Box<dyn FnMut(JsValue)>);
    let _ = call3_event(&document(), "change", change.as_ref().unchecked_ref(), true);
    change.forget();
}

fn boot_aux_owners() {
    protect_interactive_controls();
    protect_shell_selects();
}

fn install_aux_owners() {
    if truthy(&property(&window(), "kgwShellI18nAuxOwnersRust")) {
        return;
    }
    set(&window(), "kgwShellI18nAuxOwnersRust", &JsValue::TRUE);
    publish_aux_compatibility_api();
    install_aux_owner_events();
    let ready = text(&property(&document(), "readyState"));
    if ready == "loading" {
        let callback = Closure::once_into_js(boot_aux_owners);
        let _ = call2(
            &document(),
            "addEventListener",
            &JsValue::from_str("DOMContentLoaded"),
            &callback,
        );
    } else {
        schedule_owner_action(0.0, boot_aux_owners);
    }
}

fn boot() {
    install_select_listener();
    let lang = current_language();
    spawn_local(async move {
        let _ = set_language_internal(lang, "boot".to_owned(), true).await;
    });
}

#[wasm_bindgen(js_name = shellI18nInstall)]
pub fn install() {
    if truthy(&property(&window(), "kgwShellI18nLanguageSwitchOwnerR73")) {
        return;
    }
    set(
        &window(),
        "kgwShellI18nLanguageSwitchOwnerR73",
        &JsValue::TRUE,
    );
    publish_translation_api();
    install_runtime_events();
    install_aux_owners();
    let ready = text(&property(&document(), "readyState"));
    if ready == "loading" {
        let callback = Closure::once_into_js(boot);
        let _ = call2(
            &document(),
            "addEventListener",
            &JsValue::from_str("DOMContentLoaded"),
            &callback,
        );
    } else {
        let callback = Closure::once_into_js(boot);
        set_timeout(callback, 0.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silent_mount_reuses_only_a_live_matching_locale() {
        assert!(can_reuse_language("ar", "ar", true, false));
        assert!(can_reuse_language("en", "en", true, false));
        assert!(!can_reuse_language("ar", "en", true, false));
        assert!(!can_reuse_language("", "", true, false));
        assert!(!can_reuse_language("en", "en", false, false));
        assert!(!can_reuse_language("ar", "ar", true, true));
    }

    #[test]
    fn dynamic_labels_rebind_without_replacing_live_values() {
        let start = "\u{062a}\u{0634}\u{063a}\u{064a}\u{0644}";
        let stop = "\u{0625}\u{064a}\u{0642}\u{0627}\u{0641}";
        let reverse = HashMap::from([
            ("Start".to_owned(), "start".to_owned()),
            ("Stop".to_owned(), "stop".to_owned()),
            (stop.to_owned(), "stop".to_owned()),
        ]);
        assert_eq!(inferred_key(start, "start", Some(start), &reverse), None);
        assert_eq!(
            inferred_key(" Stop ", "start", Some(start), &reverse),
            Some("stop")
        );
        assert_eq!(
            inferred_key(stop, "start", Some("Start"), &reverse),
            Some("stop")
        );
        assert_eq!(
            inferred_key("32 MH/s", "start", Some(start), &reverse),
            None
        );
    }

    #[test]
    fn supported_language_contract_is_stable() {
        assert_eq!(LANGUAGES.len(), 12);
        assert_eq!(normalize_language("ar"), "ar");
        assert_eq!(normalize_language("zh-CN"), "zh-CN");
        assert_eq!(normalize_language("xx"), "en");
        assert_eq!(STORAGE_KEY, "kgw.shell.language.v73");
    }

    #[test]
    fn text_normalization_matches_runtime_contract() {
        assert_eq!(normalized_text("  Hello \n world  "), "Hello world");
        assert!(translation_candidate("الإعدادات", 160));
        assert!(translation_candidate("Settings", 160));
        assert!(!translation_candidate("12345", 160));
    }
}
