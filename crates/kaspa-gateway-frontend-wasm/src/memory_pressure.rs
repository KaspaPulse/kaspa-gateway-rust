//! Read-only memory telemetry evidence and UI polling owner.
//! Native Windows admission remains authoritative; this module never starts,
//! stops, trims, or otherwise changes a runtime or host resource.
use js_sys::{Array, Date, Function, Promise, Reflect};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use wasm_bindgen::{JsCast, closure::Closure, prelude::*};
use wasm_bindgen_futures::{JsFuture, spawn_local};

const MAX_SAFE: f64 = 9_007_199_254_740_991.0;
const MAX_AGE_MS: u64 = 8_000;
const PERIOD_MS: f64 = 5_000.0;

fn property(v: &JsValue, key: &str) -> JsValue {
    Reflect::get(v, &JsValue::from_str(key)).unwrap_or(JsValue::UNDEFINED)
}
fn string(v: &JsValue, key: &str) -> Option<String> {
    property(v, key).as_string()
}
fn safe_uint(n: f64) -> Option<u64> {
    (n.is_finite() && n >= 0.0 && n <= MAX_SAFE && n.fract() == 0.0).then_some(n as u64)
}
fn uint(v: &JsValue, key: &str) -> Option<u64> {
    safe_uint(property(v, key).as_f64()?)
}

#[derive(Clone, Copy)]
struct Counters {
    total: u64,
    available: u64,
    charge: u64,
    limit: u64,
    headroom: u64,
    permille: u64,
    sample: u64,
}
impl Counters {
    fn valid(self, now: u64) -> bool {
        self.total > 0
            && self.available <= self.total
            && self.limit > 0
            && self.headroom == self.limit.saturating_sub(self.charge)
            && u128::from(self.permille) == u128::from(self.charge) * 1_000 / u128::from(self.limit)
            && self.sample > 0
            && self.sample <= now
            && now - self.sample <= MAX_AGE_MS
    }
}

fn admission_consistent(pressure: &str, heavy: bool, light: bool) -> bool {
    match pressure {
        "normal" => heavy && light,
        "warning" => !heavy && light,
        "critical" => !heavy && !light,
        _ => false,
    }
}

fn snapshot_valid(v: &JsValue, now: u64) -> Option<()> {
    if uint(v, "version")? != 1 || string(v, "source")?.as_str() != "windows_get_performance_info" {
        return None;
    }
    let counters = Counters {
        total: uint(v, "physical_total_bytes")?,
        available: uint(v, "physical_available_bytes")?,
        charge: uint(v, "commit_charge_bytes")?,
        limit: uint(v, "commit_limit_bytes")?,
        headroom: uint(v, "commit_headroom_bytes")?,
        permille: uint(v, "commit_used_permille")?,
        sample: uint(v, "sampled_ms")?,
    };
    (counters.valid(now)
        && admission_consistent(
            &string(v, "pressure")?,
            property(v, "heavy_start_allowed").as_bool()?,
            property(v, "light_start_allowed").as_bool()?,
        ))
    .then_some(())
}

#[wasm_bindgen(js_name = memoryPressureValidateSnapshot)]
pub fn validate_snapshot(v: &JsValue, now_ms: f64) -> bool {
    safe_uint(now_ms).is_some_and(|now| snapshot_valid(v, now).is_some())
}

fn owners_valid(v: &JsValue) -> Option<()> {
    if uint(v, "version")? != 1
        || string(v, "scope")?.as_str() != "desktop_and_registry_owned_workers"
    {
        return None;
    }
    let registry = string(v, "registry")?;
    let rows = property(v, "rows");
    if !Array::is_array(&rows) || !matches!(registry.as_str(), "available" | "busy" | "unavailable")
    {
        return None;
    }
    let rows: Array = rows.unchecked_into();
    if !(1..=9).contains(&rows.length()) || (registry != "available" && rows.length() != 1) {
        return None;
    }
    let mut identities = HashSet::new();
    let mut pids = HashSet::new();
    let mut desktop = false;
    for row in rows.iter() {
        let pid = uint(&row, "pid")?;
        let role = string(&row, "role")?;
        let network = string(&row, "network")?;
        if pid == 0 || pid > u64::from(u32::MAX) || !pids.insert(pid) {
            return None;
        }
        match role.as_str() {
            "desktop" if network.is_empty() => desktop = true,
            "node" | "bridge"
                if matches!(
                    network.as_str(),
                    "mainnet" | "testnet10" | "testnet13" | "testnet14"
                ) => {}
            _ => return None,
        }
        if !identities.insert((role, network)) {
            return None;
        }
        match string(&row, "status")?.as_str() {
            "available" => {
                let working = uint(&row, "working_set_bytes")?;
                uint(&row, "private_bytes")?;
                if working > uint(&row, "peak_working_set_bytes")? {
                    return None;
                }
            }
            "unavailable" => {
                if !matches!(
                    string(&row, "reason")?.as_str(),
                    "identity_unavailable"
                        | "identity_mismatch"
                        | "not_running"
                        | "counters_unavailable"
                        | "invalid_counters"
                ) {
                    return None;
                }
            }
            _ => return None,
        }
    }
    desktop.then_some(())
}

#[wasm_bindgen(js_name = memoryPressureValidateOwners)]
pub fn validate_owners(v: &JsValue) -> bool {
    owners_valid(v).is_some()
}

#[derive(Clone)]
struct View {
    prepare: Function,
    visible: Function,
    render: Function,
}
struct Timer {
    id: JsValue,
    _callback: Closure<dyn FnMut()>,
}
thread_local! {
    static VIEW: RefCell<Option<View>> = const { RefCell::new(None) };
    static CURRENT: RefCell<JsValue> = const { RefCell::new(JsValue::NULL) };
    static INTERVAL: RefCell<Option<Timer>> = const { RefCell::new(None) };
    static BUSY: Cell<bool> = const { Cell::new(false) };
    static GENERATION: Cell<u64> = const { Cell::new(0) };
}
fn window() -> JsValue {
    property(&js_sys::global(), "window")
}
fn document() -> JsValue {
    property(&js_sys::global(), "document")
}
fn function(v: &JsValue, name: &str) -> Result<Function, JsValue> {
    property(v, name)
        .dyn_into()
        .map_err(|_| JsValue::from_str("memory telemetry browser API unavailable"))
}
fn visible_document() -> bool {
    string(&document(), "visibilityState").as_deref() == Some("visible")
}
fn view() -> Option<View> {
    VIEW.with(|v| v.borrow().clone())
}
fn visible(view: &View) -> bool {
    visible_document()
        && view
            .visible
            .call0(&JsValue::UNDEFINED)
            .ok()
            .and_then(|v| v.as_bool())
            == Some(true)
}
fn render(value: &JsValue) {
    if let Some(view) = view()
        && visible(&view)
    {
        let _ = view.render.call1(&JsValue::UNDEFINED, value);
    }
}
fn clear_current() {
    CURRENT.with(|v| *v.borrow_mut() = JsValue::NULL);
    render(&JsValue::NULL);
}
fn current() -> JsValue {
    let value = CURRENT.with(|v| v.borrow().clone());
    if validate_snapshot(&value, Date::now()) {
        value
    } else {
        JsValue::NULL
    }
}
fn refresh_view() {
    if !visible_document() {
        return;
    }
    if let Some(view) = view() {
        let _ = view.prepare.call0(&JsValue::UNDEFINED);
        render(&current());
    }
}

struct Flight;
impl Drop for Flight {
    fn drop(&mut self) {
        BUSY.set(false);
    }
}
async fn read(generation: u64) {
    let _flight = Flight;
    let win = window();
    let callback = Closure::<dyn FnMut()>::new(move || {
        if GENERATION.get() == generation {
            clear_current();
            GENERATION.set(generation.wrapping_add(1));
        }
    });
    let timer = function(&win, "setTimeout").and_then(|f| {
        f.call2(
            &win,
            callback.as_ref(),
            &JsValue::from_f64(MAX_AGE_MS as f64),
        )
    });
    let Ok(timer) = timer else {
        clear_current();
        return;
    };
    let result = async {
        let core = property(&property(&win, "__TAURI__"), "core");
        let invoke = function(&core, "invoke")?;
        let value = invoke.call1(&core, &JsValue::from_str("kgw_memory_pressure_v1"))?;
        JsFuture::from(Promise::resolve(&value)).await
    }
    .await;
    let _ = function(&win, "clearTimeout").and_then(|f| f.call1(&win, &timer));
    if GENERATION.get() != generation || !view().is_some_and(|v| visible(&v)) {
        return;
    }
    match result {
        Ok(value) if validate_snapshot(&value, Date::now()) => {
            let old = current();
            // No delayed IPC may replace a more recent accepted sample.
            if uint(&old, "sampled_ms") > uint(&value, "sampled_ms") {
                render(&old);
                return;
            }
            CURRENT.with(|v| *v.borrow_mut() = value.clone());
            render(&value);
        }
        _ => clear_current(),
    }
}
fn tick() {
    if !visible_document() {
        return;
    }
    let Some(view) = view() else {
        return;
    };
    let _ = view.prepare.call0(&JsValue::UNDEFINED);
    if !visible(&view) {
        return;
    }
    if current().is_null() {
        clear_current();
    }
    if BUSY.replace(true) {
        return;
    }
    let generation = GENERATION.get();
    spawn_local(read(generation));
}
fn reconcile_visibility() {
    if !visible_document() {
        if let Some(timer) = INTERVAL.with(|s| s.borrow_mut().take()) {
            let win = window();
            let _ = function(&win, "clearInterval").and_then(|f| f.call1(&win, &timer.id));
            GENERATION.set(GENERATION.get().wrapping_add(1));
        }
        CURRENT.with(|v| *v.borrow_mut() = JsValue::NULL);
        return;
    }
    if INTERVAL.with(|s| s.borrow().is_some()) {
        return;
    }
    let win = window();
    let callback = Closure::<dyn FnMut()>::new(tick);
    if let Ok(id) = function(&win, "setInterval")
        .and_then(|f| f.call2(&win, callback.as_ref(), &JsValue::from_f64(PERIOD_MS)))
    {
        INTERVAL.with(|s| {
            *s.borrow_mut() = Some(Timer {
                id,
                _callback: callback,
            })
        });
        tick();
    }
}

#[wasm_bindgen(js_name = memoryPressureInstall)]
pub fn install(
    prepare: Function,
    is_visible: Function,
    render_view: Function,
) -> Result<(), JsValue> {
    if VIEW.with(|v| v.borrow().is_some()) {
        return Ok(());
    }
    let doc = document();
    let win = window();
    let visibility = Closure::<dyn FnMut()>::new(reconcile_visibility);
    let language = Closure::<dyn FnMut()>::new(refresh_view);
    function(&doc, "addEventListener")?.call2(
        &doc,
        &JsValue::from_str("visibilitychange"),
        visibility.as_ref(),
    )?;
    if let Err(error) = function(&win, "addEventListener").and_then(|f| {
        f.call2(
            &win,
            &JsValue::from_str("kgw:language-applied"),
            language.as_ref(),
        )
    }) {
        let _ = function(&doc, "removeEventListener").and_then(|f| {
            f.call2(
                &doc,
                &JsValue::from_str("visibilitychange"),
                visibility.as_ref(),
            )
        });
        return Err(error);
    }
    visibility.forget();
    language.forget();
    VIEW.with(|v| {
        *v.borrow_mut() = Some(View {
            prepare,
            visible: is_visible,
            render: render_view,
        })
    });
    reconcile_visibility();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn counters() -> Counters {
        Counters {
            total: 32,
            available: 12,
            charge: 20,
            limit: 60,
            headroom: 40,
            permille: 333,
            sample: 10_000,
        }
    }
    #[test]
    fn memory_counters_require_exact_arithmetic_and_time() {
        let c = counters();
        assert!(c.valid(18_000));
        assert!(!c.valid(18_001));
        assert!(!c.valid(9_999));
        assert!(!Counters { sample: 0, ..c }.valid(1));
        assert!(!Counters { permille: 334, ..c }.valid(10_000));
        assert!(!Counters { headroom: 39, ..c }.valid(10_000));
        assert!(!Counters { available: 33, ..c }.valid(10_000));
        assert!(!Counters { limit: 0, ..c }.valid(10_000));
        assert!(
            Counters {
                charge: 61,
                headroom: 0,
                permille: 1016,
                ..c
            }
            .valid(10_000)
        );
    }
    #[test]
    fn memory_numbers_are_lossless_and_admission_flags_agree() {
        assert_eq!(safe_uint(MAX_SAFE), Some(MAX_SAFE as u64));
        for v in [MAX_SAFE + 1.0, -1.0, 0.1, f64::INFINITY, f64::NAN] {
            assert_eq!(safe_uint(v), None);
        }
        for (p, expected) in [
            ("normal", (true, true)),
            ("warning", (false, true)),
            ("critical", (false, false)),
        ] {
            for h in [false, true] {
                for l in [false, true] {
                    assert_eq!(admission_consistent(p, h, l), (h, l) == expected);
                }
            }
        }
        assert!(!admission_consistent("unknown", false, false));
    }
}
